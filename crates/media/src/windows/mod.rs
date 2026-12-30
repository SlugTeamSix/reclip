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
        Editing::{MediaClip, MediaComposition, MediaTrimmingPreference, VideoFramePrecision},
        MediaProperties::{AudioEncodingProperties, MediaEncodingProfile, VideoEncodingQuality},
        Transcoding::TranscodeFailureReason,
    },
    Storage::StorageFile,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, h},
};
use windows_collections::IIterable;
use windows_future::{AsyncOperationProgressHandler, AsyncOperationWithProgressCompletedHandler};

use super::{
    Frame, Info,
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

fn clip(path: &Path) -> Result<MediaClip> {
    MediaClip::CreateFromFileAsync(&file(path)?)?
        .join()
        .context("Can't load the MP4")
}

pub(super) struct Source {
    clip: MediaClip,
    // Drop the clip before closing this worker's apartment.
    _apartment: Apartment,
}

pub(super) fn open(path: &Path, expected: Option<Codec>) -> Result<(Info, Source)> {
    let _apartment = Apartment::enter()?;
    let source = clip(path)?;
    let properties = source.GetVideoEncodingProperties()?;
    if let Some(codec) = expected {
        codec.verify(&properties.Subtype()?.to_string_lossy())?;
    }
    let rate = properties.FrameRate()?;
    Ok((
        Info {
            duration_ms: millis(source.OriginalDuration()?),
            width: properties.Width()?,
            height: properties.Height()?,
            fps: f64::from(rate.Numerator()?) / f64::from(rate.Denominator()?),
            bytes: 0,
            audio_tracks: source.EmbeddedAudioTracks()?.Size()?,
        },
        Source {
            clip: source,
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

pub(super) fn thumbnails(
    source: &Source,
    times: &[u64],
    (width, height): (u32, u32),
    _info: &Info,
    keyframe: bool,
) -> Result<Vec<Frame>> {
    let composition = MediaComposition::new()?;
    composition.Clips()?.Append(&source.clip)?;

    if let [ms] = times {
        let precision = if keyframe {
            VideoFramePrecision::NearestKeyFrame
        } else {
            VideoFramePrecision::NearestFrame
        };
        let image = composition
            .GetThumbnailAsync(timespan(*ms), width as i32, height as i32, precision)?
            .join()?;
        return Ok(vec![decode_image(&image)?]);
    }

    // Request the entire filmstrip from a single decoder session.
    let offsets: IIterable<TimeSpan> = times
        .iter()
        .copied()
        .map(timespan)
        .collect::<Vec<_>>()
        .into();
    let streams = composition
        .GetThumbnailsAsync(
            &offsets,
            width as i32,
            height as i32,
            VideoFramePrecision::NearestFrame,
        )?
        .join()?;
    (0..streams.Size()?)
        .map(|i| decode_image(&streams.GetAt(i)?))
        .collect()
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

pub(super) fn render(
    source: &Source,
    output: &Path,
    range: Range<u64>,
    settings: &Encoding,
    control: &super::ExportControl,
    mut progress: impl FnMut(u8),
) -> Result<()> {
    let source = &source.clip;
    let duration = source.OriginalDuration()?;
    source.SetTrimTimeFromStart(timespan(range.start))?;
    if range.end < millis(duration) {
        source.SetTrimTimeFromEnd(TimeSpan {
            Duration: duration.Duration - timespan(range.end).Duration,
        })?;
    }
    let audio_tracks = source.EmbeddedAudioTracks()?.Size()?;
    if settings.audio_bps == 0 && audio_tracks > 0 {
        // Defense in depth for an explicit silent export. The profile also
        // omits audio and we reject any sound track in the staged result.
        source.SetVolume(0.0)?;
    } else if audio_tracks > 1 {
        // Match the export notice and the FFmpeg backend, even when an
        // imported file marks a different track as the player's default.
        source.SetSelectedEmbeddedAudioTrackIndex(0)?;
    }
    let composition = MediaComposition::new()?;
    composition.Clips()?.Append(source)?;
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
pub(super) use preview::play;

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
