//! WinRT's MediaPlayer owns the audio clock, hardware video decode and A/V
//! synchronization. Its callbacks only wake this worker. We scale into a small
//! GPU surface, read back the latest frame, and sleep indefinitely when paused.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
        mpsc::SyncSender,
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        DirectX::DirectXPixelFormat,
        Imaging::{BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat},
    },
    Media::{
        Core::MediaSource,
        Editing::{MediaClip, MediaComposition},
        Playback::{
            IMediaPlaybackSource, MediaPlaybackItem, MediaPlayer, MediaPlayerFailedEventArgs,
        },
        VideoFrame,
    },
    Storage::StorageFile,
    Win32::System::WinRT::IMemoryBufferByteAccess,
    core::{IInspectable, Interface, RuntimeType},
};

use super::{Source, millis, timespan};
use crate::{
    Frame, Info, TrackMix,
    player::{HOVER_MS, HOVER_PERIOD, Playback, Worker},
};

const FRAME_PERIOD: Duration = Duration::from_nanos(1_000_000_000 / 30);
const SEEK_TIMEOUT: Duration = Duration::from_millis(400);
const OPENED: u8 = 1;
const FRAME: u8 = 2;
const ENDED: u8 = 4;
const SOUGHT: u8 = 8;

#[derive(Default)]
struct Events {
    flags: AtomicU8,
    failure: Mutex<Option<String>>,
}

impl Events {
    fn handler<T: RuntimeType + 'static>(
        self: &Arc<Self>,
        flag: u8,
        worker: &Worker,
    ) -> TypedEventHandler<T, IInspectable> {
        // Hover samples the latest available surface ten times a second.
        // High-refresh source frames only need to mark that surface dirty.
        let wake = (!worker.hover || flag != FRAME).then(|| worker.wake.clone());
        let events = self.clone();
        TypedEventHandler::new(move |_, _| {
            events.flags.fetch_or(flag, Ordering::Release);
            if let Some(wake) = &wake {
                let _ = wake.try_send(());
            }
            Ok(())
        })
    }

    fn failure_handler(
        self: &Arc<Self>,
        wake: SyncSender<()>,
    ) -> TypedEventHandler<MediaPlayer, MediaPlayerFailedEventArgs> {
        let events = self.clone();
        TypedEventHandler::<MediaPlayer, MediaPlayerFailedEventArgs>::new(move |_, args| {
            let message = args
                .as_ref()
                .and_then(|a| a.ErrorMessage().ok())
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Windows could not play this clip".to_owned());
            *events.failure.lock().unwrap() = Some(message);
            let _ = wake.try_send(());
            Ok(())
        })
    }

    fn take(&self) -> Result<u8> {
        if let Some(message) = self.failure.lock().unwrap().take() {
            bail!("{message}");
        }
        Ok(self.flags.swap(0, Ordering::Acquire))
    }
}

struct Preview {
    player: MediaPlayer,
    source: MediaSource,
}

impl Drop for Preview {
    fn drop(&mut self) {
        // Event handlers hold no reference to the player. Close tears down
        // decoding and releases the MP4, including on early exit or failure.
        let _ = self.player.Close();
        let _ = self.source.Close();
    }
}

/// Play the mix of a Reclip recording. Left alone, Windows can start with any
/// of the tracks, and it lists them here in an order of its own.
fn recorded_mix(source: &MediaSource, count: usize) -> Result<MediaPlaybackItem> {
    let item = MediaPlaybackItem::Create(source)?;
    source.OpenAsync()?.join()?;
    let tracks = item.AudioTracks()?;
    let mut formats = Vec::with_capacity(count);
    for index in 0..tracks.Size()? {
        let format = tracks.GetAt(index)?.GetEncodingProperties()?;
        formats.push((format.ChannelCount()?, format.Bitrate()?));
    }
    let mix = crate::track_order(&formats, count)?[0];
    tracks.SetSelectedIndex(mix as i32)?;
    Ok(item)
}

/// Reuse both surfaces until the display size changes. Full-resolution textures
/// and the Windows media clock stay entirely inside MediaPlayer.
struct Surfaces {
    gpu: VideoFrame,
    cpu: VideoFrame,
    width: u32,
    height: u32,
}

impl Drop for Surfaces {
    fn drop(&mut self) {
        // No CopyToAsync is pending. Release the WinRT frame resources now,
        // including when the viewport shrinks or another clip replaces it.
        let _ = self.cpu.Close();
        let _ = self.gpu.Close();
    }
}

impl Surfaces {
    fn new((width, height): (u32, u32)) -> Result<Self> {
        let (w, h) = (width as i32, height as i32);
        let gpu = VideoFrame::CreateAsDirect3D11SurfaceBacked(
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            w,
            h,
        )?;
        let cpu =
            VideoFrame::CreateWithAlpha(BitmapPixelFormat::Bgra8, w, h, BitmapAlphaMode::Ignore)?;
        Ok(Self {
            gpu,
            cpu,
            width,
            height,
        })
    }

    fn capture(&self, player: &MediaPlayer) -> Result<Frame> {
        player.CopyFrameToVideoSurface(&self.gpu.Direct3DSurface()?)?;
        self.gpu.CopyToAsync(&self.cpu)?.join()?;

        let bitmap = self.cpu.SoftwareBitmap()?;
        let locked = bitmap.LockBuffer(BitmapBufferAccessMode::Read)?;
        let layout = locked.GetPlaneDescription(0)?;
        let memory = locked.CreateReference()?;
        let raw: IMemoryBufferByteAccess = memory.cast()?;
        let mut base = std::ptr::null_mut();
        let mut capacity = 0;
        // SAFETY: The reference and bitmap lock outlive the copy. No other
        // thread can submit another CopyToAsync on these worker-owned frames.
        unsafe { raw.GetBuffer(&mut base, &mut capacity)? };
        let width = self.width;
        let height = self.height;
        let stride = i64::from(layout.Stride);
        let bytes = width as usize * 4;
        ensure!(
            !base.is_null()
                && layout.Width == width as i32
                && layout.Height == height as i32
                && stride.unsigned_abs() >= bytes as u64,
            "Unexpected video surface layout"
        );
        let mut bgra = Vec::with_capacity(bytes * height as usize);
        for y in 0..height {
            let index = i64::from(layout.StartIndex) + i64::from(y) * stride;
            ensure!(
                index >= 0 && index + bytes as i64 <= i64::from(capacity),
                "Truncated video surface"
            );
            // SAFETY: Bounds were checked for this exact row, including
            // possible negative stride. Skip uninitialized inter-row padding.
            let row = unsafe { std::slice::from_raw_parts(base.add(index as usize), bytes) };
            bgra.extend_from_slice(row);
        }
        drop(raw);
        memory.Close()?;
        locked.Close()?;

        // H.264 has no alpha channel. Some drivers return XRGB with zero alpha.
        if bgra[3] != u8::MAX {
            for a in bgra[3..].iter_mut().step_by(4) {
                *a = u8::MAX;
            }
        }
        Ok(Frame {
            width,
            height,
            bgra,
        })
    }
}

fn poster(
    file: &StorageFile,
    composition: Option<&MediaComposition>,
    position: u64,
    size: (u32, u32),
) -> Result<Frame> {
    if let Some(composition) = composition {
        return super::thumbnail(composition, position, size, false);
    }
    // Ordinary file playback needs a separate composition only when the
    // paused frame server fails to provide a poster.
    let composition = MediaComposition::new()?;
    let clip = MediaClip::CreateFromFileAsync(file)?.join()?;
    composition.Clips()?.Append(&clip)?;
    super::thumbnail(&composition, position, size, false)
}

fn hover(
    player: &MediaPlayer,
    events: &Events,
    mut flags: u8,
    info: &Info,
    size: (u32, u32),
    worker: &Worker,
) -> Result<()> {
    if worker.closed() {
        return Ok(());
    }
    ensure!(
        player.IsMuted()? && player.Volume()? == 0.0,
        "Windows could not silence the hover preview"
    );
    player.Play()?;
    let start = Instant::now();
    let deadline = start + Duration::from_millis(info.duration_ms.min(HOVER_MS));
    let mut next = start + HOVER_PERIOD;
    let mut surfaces: Option<Surfaces> = None;
    while !worker.closed() {
        let now = Instant::now();
        let ended = flags & ENDED != 0 || now >= deadline;
        if now >= next || (ended && surfaces.is_none()) {
            if flags & FRAME != 0 && !worker.frame_pending() {
                let surface = match &surfaces {
                    Some(existing) => existing,
                    None => surfaces.insert(Surfaces::new(size)?),
                };
                let frame = surface.capture(player)?;
                let position = now.duration_since(start).as_millis() as u64;
                worker.publish_at(position, true, Some(frame));
            }
            flags &= !FRAME;
            next = now + HOVER_PERIOD;
        }
        if ended {
            break;
        }
        worker.wait(Some(
            next.min(deadline).saturating_duration_since(Instant::now()),
        ));
        flags |= events.take()?;
    }
    Ok(())
}

pub(crate) fn play(
    source: Source,
    info: &Info,
    size: (u32, u32),
    mix: Option<TrackMix>,
    worker: &Worker,
) -> Result<()> {
    // Reuse the validated clip and its apartment. The composition owns the
    // clip for custom mixes. Ordinary previews can release the clip now.
    let composition = mix
        .map(|levels| super::compose(&source, 0..info.duration_ms, Some(levels), levels.silent()))
        .transpose()
        .context("Can't prepare audio preview")?;
    drop(source.clip);
    let player = MediaPlayer::new()?;
    player.SetAutoPlay(false)?;
    if worker.hover {
        // Suppress sound before even creating the playback source. The
        // hover path never processes volume, mute or transport requests.
        player.SetVolume(0.0)?;
        player.SetIsMuted(true)?;
    }
    let preview = Preview {
        player,
        source: match &composition {
            Some(composition) => {
                // Bound compositor output too, before D3D readback. A custom
                // audio mix does not need a second full-resolution video.
                let stream =
                    composition.GeneratePreviewMediaStreamSource(size.0 as i32, size.1 as i32)?;
                MediaSource::CreateFromMediaStreamSource(&stream)?
            }
            None => MediaSource::CreateFromStorageFile(&source.file)?,
        },
    };
    let player = &preview.player;
    player.SetIsVideoFrameServerEnabled(true)?;
    // The preview should never take over global media keys.
    if let Ok(manager) = player.CommandManager() {
        let _ = manager.SetIsEnabled(false);
    }
    let session = player.PlaybackSession()?;
    let events = Arc::new(Events::default());
    player.MediaFailed(&events.failure_handler(worker.wake.clone()))?;
    player.MediaOpened(&events.handler(OPENED, worker))?;
    player.VideoFrameAvailable(&events.handler(FRAME, worker))?;
    player.MediaEnded(&events.handler(ENDED, worker))?;
    if !worker.hover {
        session.SeekCompleted(&events.handler(SOUGHT, worker))?;
    }
    let playing: IMediaPlaybackSource =
        if composition.is_none() && !source.order.is_empty() && !worker.hover {
            recorded_mix(&preview.source, source.order.len())?.cast()?
        } else {
            preview.source.cast()?
        };
    player.SetSource(&playing)?;

    let deadline = Instant::now() + Duration::from_secs(if worker.hover { 5 } else { 15 });
    let mut flags = events.take()?;
    while flags & OPENED == 0 {
        if worker.closed() {
            return Ok(());
        }
        let wait = deadline.saturating_duration_since(Instant::now());
        ensure!(!wait.is_zero(), "Windows timed out opening the video");
        worker.wait(Some(wait));
        flags |= events.take()?;
    }
    if worker.hover {
        return hover(player, &events, flags, info, size, worker);
    }

    // A paused poster may be the only frame this clip ever needs. Allocate
    // readback surfaces lazily on the first frame from the video server.
    let mut size = size;
    let mut surfaces: Option<Surfaces> = None;
    let mut cursor = Playback::new(info.duration_ms);
    let mut frame_available = false;
    let mut next_frame = Instant::now();
    let mut seeking: Option<Instant> = None;
    let mut queued_seek = false;
    // Desired playback can change while a Windows seek is in flight.
    // Keep the audio clock paused until the final seek settles.
    let mut running = false;
    let mut poster_at = Some(next_frame + Duration::from_millis(180));
    let mut last_published = next_frame;

    loop {
        let command = worker.take();
        if command.closed {
            return Ok(());
        }
        let now = Instant::now();
        let old = cursor;
        let resize = command.preview_width.map(|width| info.preview_size(width));
        let seek = cursor.apply(command);
        if let Some(next) = resize
            && next != size
        {
            if !cursor.playing && next.0 > size.0 {
                // Redraw an enlarged paused image once. A smaller viewport
                // can reuse the sharper still already held by the gallery.
                poster_at = Some(now);
            }
            size = next;
            surfaces = None;
        }
        if old.volume != cursor.volume {
            player.SetVolume(f64::from(cursor.volume))?;
        }
        if old.muted != cursor.muted {
            player.SetIsMuted(cursor.muted)?;
        }
        if running && (!cursor.playing || seek) {
            player.Pause()?;
            running = false;
        }
        if flags & SOUGHT != 0 || seeking.is_some_and(|until| now >= until) {
            seeking = None;
        }
        // Only one asynchronous seek at a time. During a drag the latest
        // cursor position replaces older requests while the decoder is busy.
        queued_seek |= seek;
        if queued_seek && seeking.is_none() {
            queued_seek = false;
            // Seeking to the exact duration can report end-of-stream in place
            // of a picture. Keep the UI at the requested trim boundary.
            let target = cursor.position.min(info.duration_ms.saturating_sub(1));
            session.SetPosition(timespan(target))?;
            flags = 0; // ignore notifications from before this seek
            frame_available = false;
            seeking = Some(now + SEEK_TIMEOUT);
            poster_at = seeking;
        }
        frame_available |= flags & FRAME != 0;
        if running {
            let ended = flags & ENDED != 0 && flags & SOUGHT == 0;
            if cursor.advance(millis(session.Position()?), ended) {
                player.Pause()?;
                running = false;
                frame_available = false;
                if cursor.playing {
                    // Loop from In. Starting now could play sound beyond Out.
                    session.SetPosition(timespan(cursor.position))?;
                    seeking = Some(now + SEEK_TIMEOUT);
                    poster_at = seeking;
                }
            }
        } else if cursor.playing && seeking.is_none() {
            player.Play()?;
            running = true;
            next_frame = now;
        }

        let mut frame = None;
        if seeking.is_none() && frame_available && (!cursor.playing || now >= next_frame) {
            // Don't pay for a GPU readback we would immediately overwrite
            // if the UI is still busy. Never skip a seek or a paused poster.
            if !cursor.playing || !old.playing || flags & SOUGHT != 0 || !worker.frame_pending() {
                let surfaces = match &surfaces {
                    Some(existing) => existing,
                    None => surfaces
                        .insert(Surfaces::new(size).context("Can't create a Direct3D preview")?),
                };
                match surfaces.capture(player) {
                    Ok(image) => {
                        frame = Some(image);
                        poster_at = None;
                    }
                    Err(_) if !cursor.playing => poster_at = Some(now),
                    Err(error) => return Err(error).context("Can't read the decoded video frame"),
                }
            }
            next_frame = (next_frame + FRAME_PERIOD).max(now + FRAME_PERIOD / 2);
            frame_available = false;
        }
        if !cursor.playing && seeking.is_none() && poster_at.is_some_and(|until| now >= until) {
            // A paused player may never emit VideoFrameAvailable after a seek.
            // Ask for that exact still image and then go back to sleep.
            // Still extraction is best-effort. Some containers have no
            // thumbnail for the final sample even though playback works.
            // Retain the current image and keep accepting play and seek.
            frame = poster(
                &source.file,
                composition.as_ref(),
                cursor.position.min(info.duration_ms - 1),
                size,
            )
            .ok();
            poster_at = None;
        }
        if frame.is_some()
            || !cursor.playing
            || !old.playing
            || seek
            || now.duration_since(last_published) >= Duration::from_millis(100)
        {
            worker.publish(&cursor, frame);
            last_published = now;
        }

        let wake_at = if let Some(deadline) = seeking {
            Some(deadline)
        } else if cursor.playing {
            let until_end =
                Duration::from_millis(cursor.end.saturating_sub(cursor.position).max(1));
            let tick = now + FRAME_PERIOD.min(until_end);
            Some(if frame_available {
                tick.min(next_frame)
            } else {
                tick
            })
        } else {
            poster_at
        };
        worker.wait(wake_at.map(|t| t.saturating_duration_since(Instant::now())));
        flags = events.take()?;
    }
}
