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
    Foundation::TimeSpan,
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode, ImageStream,
    },
    Media::{
        Editing::{MediaClip, MediaComposition, MediaTrimmingPreference, VideoFramePrecision},
        MediaProperties::{AudioEncodingProperties, MediaEncodingProfile, VideoEncodingQuality},
        Transcoding::TranscodeFailureReason,
    },
    Storage::StorageFile,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::HSTRING,
};
use windows_collections::IIterable;
use windows_future::{AsyncOperationProgressHandler, AsyncOperationWithProgressCompletedHandler};

use super::{Frame, Info, export::Encoding};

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

pub(super) fn open(path: &Path) -> Result<(Info, Source)> {
    let _apartment = Apartment::enter()?;
    let source = clip(path)?;
    let properties = source.GetVideoEncodingProperties()?;
    let rate = properties.FrameRate()?;
    Ok((
        Info {
            duration_ms: millis(source.OriginalDuration()?),
            width: properties.Width()?,
            height: properties.Height()?,
            fps: f64::from(rate.Numerator()?) / f64::from(rate.Denominator()?),
            bytes: 0,
            has_audio: source.EmbeddedAudioTracks()?.Size()? > 0,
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

fn profile(settings: &Encoding) -> Result<MediaEncodingProfile> {
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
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
    let composition = MediaComposition::new()?;
    composition.Clips()?.Append(source)?;
    // Precise re-encodes cut boundaries between keyframes and trims embedded audio.
    let operation = composition.RenderToFileWithProfileAsync(
        &file(output)?,
        MediaTrimmingPreference::Precise,
        &profile(settings)?,
    )?;

    // WinRT may call back from an arbitrary thread. Keep caller's progress
    // callback on this worker, and never block a media thread on the gallery.
    let (send, updates) = mpsc::channel();
    let done = send.clone();
    // Cap this queue at 99 distinct percentages plus one completion signal.
    let last = AtomicU8::new(0);
    operation.SetProgress(
        &AsyncOperationProgressHandler::<TranscodeFailureReason, f64>::new(move |_, pct| {
            let pct = (*pct as u8).min(99);
            if last.fetch_max(pct, Ordering::Relaxed) < pct {
                let _ = send.send(Some(pct));
            }
            Ok(())
        }),
    )?;
    operation.SetCompleted(&AsyncOperationWithProgressCompletedHandler::<
        TranscodeFailureReason,
        f64,
    >::new(move |_, _| {
        let _ = done.send(None);
        Ok(())
    }))?;
    while let Some(pct) = updates.recv()? {
        progress(pct);
    }
    match operation.GetResults()? {
        TranscodeFailureReason::None => Ok(()),
        TranscodeFailureReason::CodecNotFound => {
            bail!("Windows could not find the H.264 or AAC codec")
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
