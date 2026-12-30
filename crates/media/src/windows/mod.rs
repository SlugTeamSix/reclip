//! Windows SDK codecs and GPU-assisted playback. All WinRT objects are created
//! and released by a background thread in an explicit multithreaded apartment.

use std::{
    ops::Range,
    path::Path,
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
};

use anyhow::{Context, Result, bail, ensure};
use windows::{
    Foundation::{Metadata::ApiInformation, TimeSpan},
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode, ImageStream,
    },
    Media::{
        Core::{CodecCategory, CodecKind, CodecQuery},
        Editing::{
            BackgroundAudioTrack, MediaClip, MediaComposition, MediaTrimmingPreference,
            VideoFramePrecision,
        },
        MediaProperties::{AudioEncodingProperties, MediaEncodingProfile, VideoEncodingQuality},
        Transcoding::TranscodeFailureReason,
    },
    Storage::StorageFile,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, h},
};
use windows_future::{AsyncOperationProgressHandler, AsyncOperationWithProgressCompletedHandler};

use super::{
    Frame, Info, TrackMix,
    export::{Codec, Encoding},
};

struct Apartment(std::marker::PhantomData<std::rc::Rc<()>>);

impl Apartment {
    fn enter() -> Result<Self> {
        // SAFETY: All media operations run off the UI thread. Each successful
        // initialization is balanced by a matching uninitialize on that thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }?;
        Ok(Self(std::marker::PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Created only after RoInitialize succeeded on this worker.
        unsafe { RoUninitialize() };
    }
}

fn timespan(ms: u64) -> TimeSpan {
    TimeSpan {
        Duration: ms.saturating_mul(10_000).min(i64::MAX as u64) as i64,
    }
}

fn millis(t: TimeSpan) -> u64 {
    (t.Duration.max(0) as u64 + 5_000) / 10_000
}

fn file(path: &Path) -> Result<StorageFile> {
    let path = std::path::absolute(path)?;
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_path()))?
        .join()
        .with_context(|| format!("Can't open {}", path.display()))
}

pub(super) struct Source {
    clip: MediaClip,
    file: StorageFile,
    /// Where Windows put the mix, game, microphone and app tracks. Empty for
    /// any other video.
    order: Vec<u32>,
    // Drop both WinRT objects before closing this worker's apartment.
    _apartment: Apartment,
}

fn check_split(source: &MediaClip, count: usize) -> Result<Vec<u32>> {
    let tracks = source.EmbeddedAudioTracks()?;
    ensure!(
        tracks.Size()? as usize == count,
        "Windows did not expose all the Reclip audio tracks"
    );
    let mut formats = Vec::with_capacity(count);
    for index in 0..count as u32 {
        let format = tracks.GetAt(index)?.GetAudioEncodingProperties()?;
        // WinRT can return the AAC subtype name or the equivalent Media
        // Foundation GUID (MFAudioFormat_AAC or MEDIASUBTYPE_RAW_AAC1).
        let subtype = format.Subtype()?.to_string_lossy().to_ascii_lowercase();
        let aac = matches!(
            subtype.trim_matches(['{', '}']),
            "aac" | "00001610-0000-0010-8000-00aa00389b71" | "000000ff-0000-0010-8000-00aa00389b71"
        );
        ensure!(
            aac && format.SampleRate()? == 48_000,
            "Unexpected Reclip audio layout. Can't identify the microphone track."
        );
        formats.push((format.ChannelCount()?, format.Bitrate()?));
    }
    super::track_order(&formats, count)
}

pub(super) fn open(
    path: &Path,
    expected: Option<Codec>,
    split: Option<usize>,
) -> Result<(Info, Source)> {
    let _apartment = Apartment::enter()?;
    let file = file(path)?;
    let source = MediaClip::CreateFromFileAsync(&file)?
        .join()
        .context("Can't load the MP4")?;
    let properties = source.GetVideoEncodingProperties()?;
    if let Some(codec) = expected {
        codec.verify(&properties.Subtype()?.to_string_lossy())?;
    }
    let order = match split {
        Some(tracks) => check_split(&source, tracks)?,
        None => Vec::new(),
    };
    let rate = properties.FrameRate()?;
    Ok((
        Info {
            duration_ms: millis(source.OriginalDuration()?),
            width: properties.Width()?,
            height: properties.Height()?,
            fps: f64::from(rate.Numerator()?) / f64::from(rate.Denominator()?),
            bytes: 0,
            audio_tracks: source.EmbeddedAudioTracks()?.Size()?,
            split_audio: split.is_some(),
        },
        Source {
            clip: source,
            file,
            order,
            _apartment,
        },
    ))
}

fn decode_image(stream: &ImageStream) -> Result<Frame> {
    let decoder = BitmapDecoder::CreateAsync(stream)?.join()?;
    let width = decoder.PixelWidth()?;
    let height = decoder.PixelHeight()?;
    let buffer = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &BitmapTransform::new()?,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?
        .DetachPixelData()?;
    ensure!(
        buffer.len() == width as usize * height as usize * 4,
        "Invalid thumbnail"
    );
    Ok(Frame {
        width,
        height,
        bgra: buffer.to_vec(),
    })
}

fn thumbnail(
    composition: &MediaComposition,
    ms: u64,
    (width, height): (u32, u32),
    keyframe: bool,
) -> Result<Frame> {
    let precision = if keyframe {
        VideoFramePrecision::NearestKeyFrame
    } else {
        VideoFramePrecision::NearestFrame
    };
    let image = composition
        .GetThumbnailAsync(timespan(ms), width as i32, height as i32, precision)?
        .join()?;
    decode_image(&image)
}

// GetThumbnailsAsync can repeat a single frame across the rest of an
// otherwise valid strip (microsoft/WindowsAppSDK#5049). Keep one composition,
// but request and decode each precise timestamp independently.
pub(super) struct ThumbnailSource {
    composition: MediaComposition,
    // The composition must be released before this source's WinRT apartment.
    _source: Source,
}

impl ThumbnailSource {
    pub(super) fn new(source: Source) -> Result<Self> {
        let composition = MediaComposition::new()?;
        composition.Clips()?.Append(&source.clip)?;
        Ok(Self {
            composition,
            _source: source,
        })
    }

    pub(super) fn read(
        &self,
        ms: u64,
        size: (u32, u32),
        _info: &Info,
        keyframe: bool,
    ) -> Result<Frame> {
        thumbnail(&self.composition, ms, size, keyframe)
    }
}

pub(super) fn available(codec: Codec) -> Result<()> {
    let _apartment = Apartment::enter()?;
    mp4_profile(Some(codec))?;
    Ok(())
}

fn mp4_profile(codec: Option<Codec>) -> Result<MediaEncodingProfile> {
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
    let Some(codec) = codec else {
        return Ok(profile);
    };

    // The AV1 factory is newer than some Windows 11 installations. Check that
    // the OS exposes the factory and has both transforms for its FOURCC.
    let (method, subtype) = match codec {
        Codec::Hevc => (h!("CreateHevc"), h!("HEVC")),
        Codec::Av1 => (h!("CreateAv1"), h!("AV01")),
    };
    ensure!(
        ApiInformation::IsMethodPresent(
            h!("Windows.Media.MediaProperties.MediaEncodingProfile"),
            method,
        )?,
        "This version of Windows lacks the {} export profile",
        codec.name()
    );
    let query = CodecQuery::new()?;
    for (category, kind) in [
        (CodecCategory::Encoder, "encoder"),
        (CodecCategory::Decoder, "decoder"),
    ] {
        let codecs = query
            .FindAllAsync(CodecKind::Video, category, subtype)?
            .join()?;
        ensure!(
            codecs.Size()? > 0,
            "No {} {kind} registered in Windows",
            codec.name()
        );
    }

    // Only take the requested video track from the optional preset. Keep the
    // MPEG-4 container and set AAC separately after applying the video settings.
    let preset = match codec {
        Codec::Hevc => MediaEncodingProfile::CreateHevc(VideoEncodingQuality::HD720p)?,
        Codec::Av1 => MediaEncodingProfile::CreateAv1(VideoEncodingQuality::HD720p)?,
    };
    profile.SetVideo(&preset.Video()?)?;
    codec.verify(&profile.Video()?.Subtype()?.to_string_lossy())?;
    let container = profile.Container()?.Subtype()?.to_string_lossy();
    ensure!(
        container.eq_ignore_ascii_case("MPEG4")
            || container
                .trim_matches(['{', '}'])
                .eq_ignore_ascii_case("dc6cd05d-b9d0-40ef-bd35-fa622c1ab28a"),
        "Windows could not prepare an MP4 container"
    );
    Ok(profile)
}

fn profile(settings: &Encoding) -> Result<MediaEncodingProfile> {
    let profile = mp4_profile(settings.codec)?;
    let video = profile.Video()?;
    video.SetWidth(settings.width)?;
    video.SetHeight(settings.height)?;
    video.SetBitrate(settings.video_bps)?;
    let rate = video.FrameRate()?;
    rate.SetNumerator((settings.fps * 1_000.0).round() as u32)?;
    rate.SetDenominator(1_000)?;
    if settings.audio_bps == 0 {
        profile.SetAudio(None::<&AudioEncodingProperties>)?;
    } else {
        let audio = AudioEncodingProperties::CreateAac(48_000, 2, settings.audio_bps)?;
        profile.SetAudio(&audio)?;
    }
    Ok(profile)
}

// Use the same track selection, volume and sample boundaries for playback and
// export. Never attach the original mix to a custom balance.
fn compose(
    Source {
        clip: source,
        order,
        ..
    }: &Source,
    range: Range<u64>,
    mix: Option<TrackMix>,
    silent: bool,
) -> Result<MediaComposition> {
    let composition = MediaComposition::new()?;
    let audio_tracks = source.EmbeddedAudioTracks()?.Size()?;
    if silent && audio_tracks > 0 {
        // Defense in depth for an explicit silent export. The profile also
        // omits audio and we reject any sound track in the staged result.
        source.SetVolume(0.0)?;
    } else if let Some(mix) = mix {
        // A solo stem needs no background decoder. Otherwise the video plays
        // the first one and an independent track adds each of the others.
        let mut stems = mix.stems();
        let position = |stem: u32| {
            let index = order.get(stem as usize).copied();
            index.context("This clip has different audio tracks")
        };
        let (stem, level) = stems.next().context("No audio track selected")?;
        let index = position(stem)?;
        source.SetSelectedEmbeddedAudioTrackIndex(index)?;
        ensure!(
            source.SelectedEmbeddedAudioTrackIndex()? == index,
            "Windows could not select the requested audio track"
        );
        source.SetVolume(f64::from(level) / 100.0)?;
        for (stem, level) in stems {
            // Extract before setting either trim so the absolute range is
            // applied once, even if the AAC and video ends differ slightly.
            let track = BackgroundAudioTrack::CreateFromEmbeddedAudioTrack(
                &source.EmbeddedAudioTracks()?.GetAt(position(stem)?)?,
            )?;
            let duration = track.OriginalDuration()?;
            track.SetTrimTimeFromStart(timespan(range.start))?;
            if range.end < millis(duration) {
                track.SetTrimTimeFromEnd(TimeSpan {
                    Duration: duration.Duration - timespan(range.end).Duration,
                })?;
            }
            track.SetVolume(f64::from(level) / 100.0)?;
            composition.BackgroundAudioTracks()?.Append(&track)?;
        }
    } else if audio_tracks > 1 {
        // Match the export notice and the FFmpeg backend, even when an
        // imported file marks a different track as the player's default.
        source.SetSelectedEmbeddedAudioTrackIndex(order.first().copied().unwrap_or(0))?;
    }
    let duration = source.OriginalDuration()?;
    source.SetTrimTimeFromStart(timespan(range.start))?;
    if range.end < millis(duration) {
        source.SetTrimTimeFromEnd(TimeSpan {
            Duration: duration.Duration - timespan(range.end).Duration,
        })?;
    }
    composition.Clips()?.Append(source)?;
    Ok(composition)
}

pub(super) fn render(
    source: &Source,
    output: &Path,
    range: Range<u64>,
    settings: &Encoding,
    control: &super::ExportControl,
    mut progress: impl FnMut(u8),
) -> Result<()> {
    let composition = compose(source, range, settings.mix, settings.audio_bps == 0)?;
    // Precise re-encodes cut boundaries between keyframes and trims embedded audio.
    control.check()?;
    let operation = composition.RenderToFileWithProfileAsync(
        &file(output)?,
        MediaTrimmingPreference::Precise,
        &profile(settings)?,
    )?;

    // WinRT may call back from an arbitrary thread. Keep caller's progress
    // callback on this worker, and never block a media thread on the gallery.
    let (send, updates) = mpsc::channel();
    // Retain a sender even if Windows rejects both callbacks. In that
    // case the same timed wait below can still observe completion.
    let _keep_alive = send.clone();
    let done = send.clone();
    // Cap this queue at 99 distinct percentages plus one completion signal.
    let last = AtomicU8::new(0);
    // The operation is already running. A driver that cannot install a
    // progress handler can still finish, and the UI has an elapsed clock.
    let _ = operation.SetProgress(
        &AsyncOperationProgressHandler::<TranscodeFailureReason, f64>::new(move |_, pct| {
            let pct = (*pct as u8).min(99);
            if last.fetch_max(pct, Ordering::Relaxed) < pct {
                let _ = send.send(Some(pct));
            }
            Ok(())
        }),
    );
    let _ = operation.SetCompleted(&AsyncOperationWithProgressCompletedHandler::<
        TranscodeFailureReason,
        f64,
    >::new(move |_, _| {
        let _ = done.send(None);
        Ok(())
    }));
    // Some encoders post no progress during a long stage. Observe a cancel
    // even then, and wait for Windows to release the staged file before cleanup.
    let mut stopping = false;
    loop {
        if !stopping && control.cancelled() {
            stopping = true;
            let _ = operation.Cancel();
        }
        match updates.recv_timeout(std::time::Duration::from_millis(250)) {
            Ok(Some(pct)) if !stopping => progress(pct),
            Ok(None) => break,
            Err(mpsc::RecvTimeoutError::Timeout)
                if operation.Status()? != windows_future::AsyncStatus::Started =>
            {
                break;
            }
            Ok(Some(_)) | Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Windows stopped exporting"),
        }
    }
    control.check()?;
    match operation.GetResults()? {
        TranscodeFailureReason::None => Ok(()),
        TranscodeFailureReason::CodecNotFound => {
            let name = settings.codec.map_or("H.264", Codec::name);
            bail!("Windows could not find the {name} or AAC codec")
        }
        TranscodeFailureReason::InvalidProfile => {
            bail!("Unsupported video format. Try Compact quality.")
        }
        _ => bail!("Windows could not render the clip"),
    }
}

mod preview;
mod waveform;
pub(super) use preview::play;
pub(super) use waveform::AudioReader;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_mp4_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invalid.mp4");
        std::fs::write(&path, b"truncated").unwrap();
        assert!(crate::probe(&path).is_err());
        assert!(
            crate::export(&path, dir.path(), 0, 1_000, crate::Quality::Source, |_| {}).is_err()
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn time_conversion_rounds_once_and_clamps_negative_positions() {
        assert_eq!(millis(timespan(120_000)), 120_000);
        assert_eq!(millis(TimeSpan { Duration: 4_999 }), 0);
        assert_eq!(millis(TimeSpan { Duration: 5_000 }), 1);
        assert_eq!(millis(TimeSpan { Duration: -1_000 }), 0);
    }
}
