use std::{
    fs,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU8, Ordering},
};

use anyhow::{Context, Result, ensure};
use tempfile::{Builder, TempPath};

use super::{Info, TrackMix, backend, open, open_expected};

const MIN_VIDEO_BPS: u64 = 350_000;
const HD_VIDEO_BPS: u64 = 1_600_000;
const SHARE_AUDIO_BPS: u64 = 96_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Keep source dimensions. A full clip with no audio edits or separate
    /// Reclip tracks can be copied without re-encoding.
    Source,
    /// Cap resolution, frame rate and bitrate for smaller uploads.
    Compact,
    /// Keep the finished MP4 at or below 10,000,000 bytes.
    Fit10,
    /// Keep the finished MP4 at or below 20,000,000 bytes.
    Fit20,
    /// Optional HEVC copy for recipients with a compatible player.
    Hevc,
    /// Optional AV1 copy for recipients with a compatible player.
    Av1,
}

/// Local encoder and decoder registrations. A driver can still reject the
/// requested dimensions or profile when rendering a particular selection.
#[derive(Clone, Debug)]
pub struct OptionalEncoders {
    pub hevc: Result<(), String>,
    pub av1: Result<(), String>,
}

/// Check both optional sharing formats on demand from a background thread.
/// Normal exports, playback and gallery startup never perform this query.
pub fn optional_encoders() -> OptionalEncoders {
    let check = |codec: Codec| {
        backend::available(codec)
            .map_err(|err| format!("{} unavailable. Try Compact. {err:#}", codec.name()))
    };
    OptionalEncoders {
        hevc: check(Codec::Hevc),
        av1: check(Codec::Av1),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Codec {
    Hevc,
    Av1,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }

    // FFprobe reports a codec name. WinRT can report a subtype name, FOURCC
    // or the string representation of the Media Foundation subtype GUID.
    pub fn verify(self, actual: &str) -> Result<()> {
        let subtype = actual.trim_matches(['{', '}']).to_ascii_lowercase();
        let matches = match self {
            Self::Hevc => matches!(
                subtype.as_str(),
                "hevc" | "h265" | "hvc1" | "hev1" | "43564548-0000-0010-8000-00aa00389b71"
            ),
            Self::Av1 => matches!(
                subtype.as_str(),
                "av1" | "av01" | "31305641-0000-0010-8000-00aa00389b71"
            ),
        };
        ensure!(matches, "Expected {} video, got {actual}", self.name());
        Ok(())
    }
}

impl Quality {
    fn codec(self) -> Option<Codec> {
        match self {
            Self::Hevc => Some(Codec::Hevc),
            Self::Av1 => Some(Codec::Av1),
            _ => None,
        }
    }

    fn limit(self) -> Option<u64> {
        match self {
            Self::Source | Self::Compact | Self::Hevc | Self::Av1 => None,
            Self::Fit10 => Some(10_000_000),
            Self::Fit20 => Some(20_000_000),
        }
    }

    pub fn estimate_bytes(self, info: &Info, start_ms: u64, end_ms: u64) -> u64 {
        ExportOptions::from(self)
            .estimate(info, start_ms, end_ms)
            .map_or(0, |o| o.bytes)
    }
}

/// A preview's volume never determines which sound is exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub quality: Quality,
    pub remove_audio: bool,
    /// Applied only to a recognized Reclip split recording. A share never
    /// includes its isolated microphone or game tracks.
    pub mix: Option<TrackMix>,
    /// For a size limit that can sustain either 720p60 or 1080p30, spend
    /// the budget on larger frames. Other tiers and direct copies are unchanged.
    pub prefer_detail: bool,
}

impl From<Quality> for ExportOptions {
    fn from(quality: Quality) -> Self {
        Self {
            quality,
            remove_audio: false,
            mix: None,
            prefer_detail: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Estimate {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bytes: u64,
    /// A full copy preserves the source bytes, including the original codec.
    pub direct_copy: bool,
}

impl ExportOptions {
    fn silent(self) -> bool {
        self.remove_audio || self.mix.is_some_and(TrackMix::silent)
    }

    /// Estimate the same plan used at export. A selection that cannot fit
    /// the chosen budget has no valid estimate.
    pub fn estimate(self, info: &Info, start_ms: u64, end_ms: u64) -> Option<Estimate> {
        let duration = end_ms.min(info.duration_ms).saturating_sub(start_ms);
        Some(match self.plan(info, duration).ok()? {
            Plan::Copy => Estimate {
                width: info.width,
                height: info.height,
                fps: info.fps,
                bytes: info.bytes,
                direct_copy: true,
            },
            Plan::Render(settings) => Estimate {
                width: settings.width,
                height: settings.height,
                fps: settings.fps,
                bytes: u64::from(settings.video_bps + settings.audio_bps).saturating_mul(duration)
                    / 8_000,
                direct_copy: false,
            },
        })
    }

    /// Expose a second choice only when spending the same file budget
    /// would trade frame rate for higher resolution on this selection.
    pub fn detail_variant(self, info: &Info, start_ms: u64, end_ms: u64) -> Option<Self> {
        self.quality.limit()?;
        let normal = Self {
            prefer_detail: false,
            ..self
        };
        let detail = Self {
            prefer_detail: true,
            ..self
        };
        let a = normal.estimate(info, start_ms, end_ms)?;
        let b = detail.estimate(info, start_ms, end_ms)?;
        (b.fps < a.fps && (b.width > a.width || b.height > a.height)).then_some(detail)
    }

    /// Whole seconds and actual dimensions for the 720p tier. Offer a
    /// shorter cut only when the source could supply a larger picture.
    pub fn hd_trim_limit(self, info: &Info, current: Estimate) -> Option<(u64, u32, u32)> {
        let limit = self.quality.limit()?;
        let (width, height) = info.fit(1280, 720);
        if current.direct_copy || (current.width >= width && current.height >= height) {
            return None;
        }
        let audio = if info.has_audio() && !self.silent() {
            SHARE_AUDIO_BPS
        } else {
            0
        };
        let seconds = payload(limit) * 8 / (HD_VIDEO_BPS + audio);
        Some((seconds, width, height))
    }

    fn plan(self, info: &Info, duration: u64) -> Result<Plan> {
        ensure!(duration > 0, "Select part of the clip before exporting");
        let mix = info.checked_mix(self.mix)?;
        let limit = self.quality.limit();
        if !self.silent()
            && !info.split_audio
            && duration == info.duration_ms
            && (self.quality == Quality::Source || limit.is_some_and(|cap| info.bytes <= cap))
        {
            return Ok(Plan::Copy);
        }
        ensure!(
            info.width >= 2 && info.height >= 2,
            "Video is too small to encode"
        );
        let codec = self.quality.codec();
        let source_audio = if !info.has_audio() {
            0
        } else if limit.is_some() || codec.is_some() {
            SHARE_AUDIO_BPS
        } else {
            128_000
        };
        let audio_bps = if self.silent() { 0 } else { source_audio };
        let source_bps = info.bytes.saturating_mul(8_000) / info.duration_ms;
        let mut video_bps = source_bps
            .saturating_sub(source_audio)
            .clamp(MIN_VIDEO_BPS, 60_000_000);
        let (size, fps) = if let Some(cap) = limit {
            let available = (payload(cap) * 8_000 / duration).saturating_sub(audio_bps);
            ensure!(
                available >= MIN_VIDEO_BPS,
                "Selection too long for {} MB. Shorten it or choose another export size.",
                cap / 1_000_000
            );
            video_bps = video_bps.min(available);
            // Prefer motion for gameplay when the budget can sustain 60 fps.
            // For a 30 fps source, spend the same budget on detail instead.
            let (width, height, fps) = match available {
                8_000_000.. => (1920, 1080, 60.0),
                4_000_000..
                    if info.fps <= 30.0
                        || (self.prefer_detail && info.fit(1920, 1080) != info.fit(1280, 720)) =>
                {
                    (1920, 1080, 30.0)
                }
                4_000_000.. => (1280, 720, 60.0),
                HD_VIDEO_BPS.. => (1280, 720, 30.0),
                500_000.. => (960, 540, 30.0),
                _ => (640, 360, 30.0),
            };
            (info.fit(width, height), info.fps.min(fps))
        } else if self.quality == Quality::Compact || codec.is_some() {
            video_bps = video_bps.min(match codec {
                None => 3_000_000,
                Some(Codec::Hevc) => 1_800_000,
                Some(Codec::Av1) => 1_600_000,
            });
            (info.fit(1280, 720), info.fps.min(30.0))
        } else {
            ((info.width, info.height), info.fps)
        };
        Ok(Plan::Render(Encoding {
            codec,
            width: size.0 & !1,
            height: size.1 & !1,
            fps,
            video_bps: video_bps as u32,
            audio_bps: audio_bps as u32,
            mix: mix.filter(|_| audio_bps > 0),
        }))
    }
}

// Reserve 6% for the MP4 container and variation in encoder rate control.
// Only the size on disk can establish whether the finished file fits.
fn payload(limit: u64) -> u64 {
    limit * 94 / 100
}

enum Plan {
    Copy,
    Render(Encoding),
}

#[derive(Clone, Copy)]
pub(super) struct Encoding {
    pub codec: Option<Codec>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_bps: u32,
    pub audio_bps: u32,
    pub mix: Option<TrackMix>,
}

/// Make the recorder's exceptional long-GOP cut in a private staging folder.
/// A variable-rate replay can average two frames per second but contain a
/// 16 ms final picture. Using the average to resample it can drop that picture.
/// The capture clock sets the output cadence for this cut only.
pub fn trim_replay(path: &Path, stage: &Path, start_ms: u64, capture_fps: u32) -> Result<TempPath> {
    let (mut info, source) = open(path)?;
    let duration = info.duration_ms.saturating_sub(start_ms);
    ensure!(
        (1..=120).contains(&capture_fps),
        "Invalid capture frame rate"
    );
    info.fps = f64::from(capture_fps);
    let Plan::Render(settings) = ExportOptions::from(Quality::Source).plan(&info, duration)? else {
        anyhow::bail!("The replay has no decoder lead to remove");
    };
    let output = staged_mp4(stage)?;
    backend::render(
        &source,
        &output,
        start_ms..info.duration_ms,
        &settings,
        &ExportControl::default(),
        |_| {},
    )?;
    let (rendered, _) = open(&output)?;
    check_render(&settings, &rendered, duration)?;
    Ok(output)
}

/// Export a new MP4 into `output_folder`. The original is opened read-only.
/// `progress` is invoked synchronously on the calling thread, in 0..=100. Only
/// the last update means the finished file is visible in the gallery.
pub fn export(
    path: &Path,
    output_folder: &Path,
    start_ms: u64,
    end_ms: u64,
    options: impl Into<ExportOptions>,
    progress: impl FnMut(u8),
) -> Result<PathBuf> {
    ExportControl::default().export(path, output_folder, start_ms, end_ms, options, progress)
}

/// A snapshot, so a busy UI can safely discard older updates. Encoder
/// percentages describe the current attempt. Some drivers never report one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportProgress {
    Preparing,
    Copying(u8),
    Encoding { percent: u8, retry: bool },
    Checking,
    Publishing,
    Complete,
}

/// Preserve the original strictly increasing callback for clients which
/// don't display stages. Reserve some progress for a possible size retry.
fn overall_progress(limited: bool, mut report: impl FnMut(u8)) -> impl FnMut(ExportProgress) {
    let mut last = None;
    move |step| {
        let pct = match step {
            ExportProgress::Preparing => 0,
            ExportProgress::Copying(pct) => pct.min(99),
            ExportProgress::Encoding { percent, retry } => {
                let (start, end) = if retry {
                    (85, 99)
                } else if limited {
                    (0, 85)
                } else {
                    (0, 99)
                };
                start + ((end - start) as u16 * u16::from(percent) / 100) as u8
            }
            ExportProgress::Checking | ExportProgress::Publishing => 99,
            ExportProgress::Complete => 100,
        };
        if last.is_none_or(|old| pct > old) {
            last = Some(pct);
            report(pct);
        }
    }
}

const READY: u8 = 0;
const RUNNING: u8 = 1;
const CANCELLED: u8 = 2;
const PUBLISHING: u8 = 3;

/// Shared by the gallery and one export worker. Cancellation and publication
/// compete for the same transition, never two independent flags. Once the UI
/// accepts a cancellation, even an encoder that ignores it cannot publish.
#[derive(Default)]
pub struct ExportControl(AtomicU8);

impl ExportControl {
    pub fn cancel(&self) -> bool {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                matches!(state, READY | RUNNING).then_some(CANCELLED)
            })
            .is_ok()
    }

    pub fn cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire) == CANCELLED
    }

    /// Publication has claimed the result. The final progress event can be
    /// coalesced with completion, so the UI must not infer this from a percent.
    pub fn publishing(&self) -> bool {
        self.0.load(Ordering::Acquire) == PUBLISHING
    }

    pub(super) fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Export cancelled");
        Ok(())
    }

    fn begin_publish(&self) -> Result<()> {
        ensure!(
            self.0
                .compare_exchange(RUNNING, PUBLISHING, Ordering::AcqRel, Ordering::Acquire)
                .is_ok(),
            "Export cancelled"
        );
        Ok(())
    }

    /// Use a fresh control per export. A cancel request can arrive before
    /// this thread starts, during rendering, or during validation.
    pub fn export(
        &self,
        path: &Path,
        output_folder: &Path,
        start_ms: u64,
        end_ms: u64,
        options: impl Into<ExportOptions>,
        progress: impl FnMut(u8),
    ) -> Result<PathBuf> {
        let options = options.into();
        self.export_with_progress(
            path,
            output_folder,
            start_ms,
            end_ms,
            options,
            overall_progress(options.quality.limit().is_some(), progress),
        )
    }

    pub fn export_with_progress(
        &self,
        path: &Path,
        output_folder: &Path,
        start_ms: u64,
        end_ms: u64,
        options: ExportOptions,
        mut progress: impl FnMut(ExportProgress),
    ) -> Result<PathBuf> {
        if self
            .0
            .compare_exchange(READY, RUNNING, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.check()?;
            anyhow::bail!("Export control already used");
        }
        progress(ExportProgress::Preparing);
        self.check()?;
        let (info, source) = open(path)?;
        self.check()?;
        let end_ms = end_ms.min(info.duration_ms);
        let duration = end_ms.saturating_sub(start_ms);
        let plan = options.plan(&info, duration)?;
        fs::create_dir_all(output_folder).context("Can't create the export folder")?;

        // Hide partial files from the gallery and keep the final rename on a single
        // volume. WinRT identifies the destination container from the .mp4 suffix.
        let stage = Builder::new()
            .prefix(".reclip-")
            .tempdir_in(output_folder)?;
        self.check()?;
        let output = match plan {
            Plan::Copy => {
                let output = staged_mp4(stage.path())?;
                self.copy_original(path, &output, info.bytes, &mut progress)
                    .context("Can't copy the original clip")?;
                output
            }
            Plan::Render(settings) => {
                let codec = settings.codec;
                // The Windows renderer trims and attaches its MediaClip to a
                // composition. A second attempt needs a fresh clip and destination.
                let mut first = Some(source);
                let output = render_staged(
                    stage.path(),
                    settings,
                    options.quality.limit(),
                    duration,
                    &mut progress,
                    |dest, settings, report| {
                        self.check()?;
                        let source = match first.take() {
                            Some(source) => source,
                            None => {
                                let (current, source) = open(path)?;
                                ensure!(
                                    current.bytes == info.bytes
                                        && current.duration_ms == info.duration_ms
                                        && current.split_audio == info.split_audio
                                        && current.audio_tracks == info.audio_tracks,
                                    "The original clip changed during export"
                                );
                                source
                            }
                        };
                        backend::render(&source, dest, start_ms..end_ms, settings, self, report)
                            .context("Can't encode the selected range")
                    },
                )
                .and_then(|output| {
                    progress(ExportProgress::Checking);
                    self.check()?;
                    let (rendered, source) = open_expected(&output, codec)
                        .context("The encoded MP4 could not be opened")?;
                    self.check()?;
                    check_render(&settings, &rendered, duration)?;
                    if codec.is_some() {
                        // A registered decoder can still reject this encoder's profile.
                        // Use the same MediaClip as the metadata check on Windows.
                        backend::thumbnails(
                            &source,
                            &[0],
                            rendered.preview_size(96),
                            &rendered,
                            true,
                        )
                        .context("Can't decode the exported video")?;
                    }
                    Ok(output)
                });
                match codec {
                    Some(codec) => output
                        .with_context(|| format!("{} export failed. Try Compact.", codec.name()))?,
                    None => output?,
                }
            }
        };
        self.begin_publish()?;
        progress(ExportProgress::Publishing);
        let file = publish(path, output_folder, output, duration == info.duration_ms)?;
        progress(ExportProgress::Complete);
        Ok(file)
    }

    // Use bounded chunks so even a large original on a slow drive shows
    // byte progress and can be cancelled before the whole file is copied.
    fn copy_original(
        &self,
        path: &Path,
        output: &Path,
        size: u64,
        mut progress: impl FnMut(ExportProgress),
    ) -> Result<()> {
        progress(ExportProgress::Copying(0));
        self.check()?;
        let mut reader = fs::File::open(path)?;
        let mut writer = fs::OpenOptions::new().write(true).open(output)?;
        let mut buffer = vec![0; 1024 * 1024];
        let mut copied = 0_u64;
        let mut last = 0;
        loop {
            self.check()?;
            let count = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => return Err(err.into()),
            };
            copied += count as u64;
            ensure!(copied <= size, "The original clip changed during export");
            self.check()?;
            writer.write_all(&buffer[..count])?;
            let pct = (copied.saturating_mul(100) / size).min(99) as u8;
            if pct > last {
                progress(ExportProgress::Copying(pct));
                last = pct;
            }
        }
        ensure!(copied == size, "The original clip changed during export");
        // A same-size replacement between probing and opening the file
        // must never turn an ordinary copy into a share of private stems.
        drop(writer);
        ensure!(
            !super::marked_split(output, copied)?,
            "Separate audio tracks detected during copy. Refresh the library."
        );
        Ok(())
    }
}

fn check_render(settings: &Encoding, rendered: &Info, duration: u64) -> Result<()> {
    if settings.audio_bps == 0 {
        ensure!(
            !rendered.has_audio(),
            "The encoder left an audio track in the silent export"
        );
    } else {
        ensure!(rendered.has_audio(), "The encoder dropped the audio track");
        ensure!(
            rendered.audio_tracks == 1,
            "The encoder left extra audio tracks in the export"
        );
    }
    ensure!(
        rendered.width == settings.width && rendered.height == settings.height,
        "The video dimensions do not match the selected export preset"
    );
    // A truncated stream can open successfully and meet the byte limit.
    // Allow for frame rounding and AAC padding at the cut boundaries.
    // An output with bogus frame-rate metadata must not expand this window.
    // Sparse footage may have seconds between frames. Never accept a
    // renderer ignoring an entire multi-second trim on such an input.
    let tolerance = ((2_000.0 / settings.fps).ceil() as u64).clamp(80, 1_000);
    ensure!(
        rendered.duration_ms.abs_diff(duration) <= tolerance,
        "The encoded clip duration does not match the selection"
    );
    Ok(())
}

fn staged_mp4(stage: &Path) -> Result<TempPath> {
    Ok(Builder::new()
        .suffix(".mp4")
        .tempfile_in(stage)?
        .into_temp_path())
}

fn render_staged(
    stage: &Path,
    mut settings: Encoding,
    limit: Option<u64>,
    duration: u64,
    mut progress: impl FnMut(ExportProgress),
    mut render: impl FnMut(&Path, &Encoding, &mut dyn FnMut(u8)) -> Result<()>,
) -> Result<TempPath> {
    let mut retried = false;
    loop {
        let output = staged_mp4(stage)?;
        let mut last = 0;
        let mut report = |percent| {
            progress(ExportProgress::Encoding {
                percent,
                retry: retried,
            })
        };
        report(0);
        render(&output, &settings, &mut |pct| {
            let pct = pct.min(99);
            if pct > last {
                report(pct);
                last = pct;
            }
        })?;
        let Some(cap) = limit else { return Ok(output) };
        let bytes = fs::metadata(&output)?.len();
        if bytes <= cap {
            return Ok(output);
        }

        // Adjust only the video budget using the measured overshoot. The AAC
        // rate stays fixed. Stop after one retry even if a driver ignores it.
        let audio = u64::from(settings.audio_bps) * duration / 8_000;
        let next = u64::from(settings.video_bps) * (payload(cap) - audio) / (bytes - audio);
        ensure!(
            !retried && next >= MIN_VIDEO_BPS,
            "The encoded clip exceeds {} MB. Shorten the selection or choose another export size.",
            cap / 1_000_000
        );
        settings.video_bps = next as u32;
        retried = true;
    }
}

fn publish(source: &Path, folder: &Path, mut output: TempPath, entire: bool) -> Result<PathBuf> {
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let stem: String = stem.chars().take(96).collect();
    let label = if entire { "Export" } else { "Trim" };
    // Never rely on an existence check: concurrent exports may finish together.
    for i in 1u64.. {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!(" ({i})")
        };
        let dest = folder.join(format!("{stem} - {label}{suffix}.mp4"));
        match output.persist_noclobber(&dest) {
            Ok(()) => return Ok(dest),
            Err(err) if err.error.kind() == ErrorKind::AlreadyExists => output = err.path,
            Err(err) => return Err(err.error).context("Can't publish the exported file"),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimensions(quality: Quality, info: &Info, start: u64, end: u64) -> Option<(u32, u32, f64)> {
        ExportOptions::from(quality)
            .estimate(info, start, end)
            .map(|output| (output.width, output.height, output.fps))
    }

    fn info() -> Info {
        Info {
            width: 1920,
            height: 1080,
            fps: 60.0,
            duration_ms: 30_000,
            bytes: 36_000_000,
            audio_tracks: 1,
            split_audio: false,
        }
    }

    #[test]
    fn a_staged_copy_cannot_publish_an_unexpected_split_recording() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("clip.mp4");
        let output = staged_mp4(dir.path())?;
        let plain = b"\0\0\0\x10free12345678";
        fs::write(&path, plain)?;
        let result =
            ExportControl::default().copy_original(&path, &output, plain.len() as u64, |step| {
                if step == ExportProgress::Copying(0) {
                    fs::write(&path, b"\0\0\0\x10freeRCL7MIX1").unwrap();
                }
            });
        assert!(result.unwrap_err().to_string().contains("Reclip"));
        Ok(())
    }

    #[test]
    fn split_sources_never_copy_the_original_and_reject_invalid_balances() -> Result<()> {
        let mut src = Info {
            bytes: 5_000_000,
            audio_tracks: 3,
            split_audio: true,
            ..info()
        };
        for quality in [
            Quality::Source,
            Quality::Fit10,
            Quality::Fit20,
            Quality::Compact,
            Quality::Hevc,
            Quality::Av1,
        ] {
            for mix in [
                None,
                Some(TrackMix::default()),
                Some(TrackMix { game: 75, mic: 30 }),
                Some(TrackMix { game: 100, mic: 0 }),
                Some(TrackMix { game: 0, mic: 0 }),
            ] {
                let mut options = ExportOptions {
                    mix,
                    ..quality.into()
                };
                let Plan::Render(profile) = options.plan(&src, src.duration_ms)? else {
                    panic!("a share must not include the isolated tracks");
                };
                assert_eq!(profile.audio_bps == 0, mix.is_some_and(TrackMix::silent));
                assert_eq!(
                    profile.mix,
                    mix.filter(|m| *m != TrackMix::default() && !m.silent())
                );
                options.remove_audio = true;
                let Plan::Render(silent) = options.plan(&src, src.duration_ms)? else {
                    panic!("a silent share must not copy the original");
                };
                assert_eq!(silent.audio_bps, 0);
                assert_eq!(silent.mix, None);
            }
        }
        let mut request = ExportOptions {
            mix: Some(TrackMix { game: 101, mic: 0 }),
            ..Quality::Source.into()
        };
        assert!(request.plan(&src, src.duration_ms).is_err());
        request.mix = Some(TrackMix { game: 100, mic: 0 });
        src.split_audio = false;
        assert!(request.plan(&src, src.duration_ms).is_err());
        request.mix = None;
        assert!(matches!(request.plan(&src, src.duration_ms)?, Plan::Copy));
        Ok(())
    }

    #[test]
    fn copying_a_large_original_can_stop_before_the_second_chunk() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("clip.mp4");
        let mut file = fs::File::create(&input)?;
        file.write_all(&vec![7; 4 * 1024 * 1024])?;
        drop(file);
        let size = input.metadata()?.len();
        let output = staged_mp4(dir.path())?;
        let control = ExportControl(AtomicU8::new(RUNNING));
        let mut updates = vec![];
        let copy = control.copy_original(&input, &output, size, |stage| {
            updates.push(stage);
            if stage == ExportProgress::Copying(25) {
                assert!(control.cancel());
            }
        });
        assert!(copy.is_err() && control.cancelled());
        assert_eq!(
            updates,
            [ExportProgress::Copying(0), ExportProgress::Copying(25)]
        );
        assert_eq!(fs::metadata(&output)?.len(), size / 4);
        assert_eq!(input.metadata()?.len(), size);
        assert!(control.begin_publish().is_err());
        drop(output);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn a_cancel_request_and_publication_can_never_both_succeed() {
        let control = ExportControl::default();
        assert!(!control.publishing());
        assert!(control.cancel());
        assert!(!control.publishing());
        assert!(control.check().is_err());
        assert!(!control.cancel());

        for _ in 0..32 {
            let control = ExportControl(AtomicU8::new(RUNNING));
            std::thread::scope(|scope| {
                let publish = scope.spawn(|| control.begin_publish().is_ok());
                let cancelled = control.cancel();
                assert_ne!(cancelled, publish.join().unwrap());
                assert_eq!(control.cancelled(), cancelled);
                assert_eq!(control.publishing(), !cancelled);
                assert!(!control.cancel());
                assert!(control.begin_publish().is_err());
            });
        }
    }

    #[test]
    fn estimate_tracks_trim_length_and_profile() {
        let src = info();
        assert_eq!(Quality::Source.estimate_bytes(&src, 0, 30_000), src.bytes);
        assert_eq!(
            Quality::Source.estimate_bytes(&src, 2_000, 12_000),
            src.bytes / 3
        );
        assert_eq!(
            Quality::Compact.estimate_bytes(&src, 2_000, 12_000),
            3_910_000
        );
        assert_eq!(Quality::Compact.estimate_bytes(&src, 8_000, 1_000), 0);
        let silent = Info {
            audio_tracks: 0,
            ..src
        };
        assert_eq!(
            Quality::Compact.estimate_bytes(&silent, 29_000, u64::MAX),
            375_000
        );
    }

    #[test]
    fn optional_profiles_are_explicit_and_budget_stereo_audio() -> Result<()> {
        let src = info();
        for (quality, codec, bps) in [
            (Quality::Hevc, Codec::Hevc, 1_800_000),
            (Quality::Av1, Codec::Av1, 1_600_000),
        ] {
            let Plan::Render(settings) =
                ExportOptions::from(quality).plan(&src, src.duration_ms)?
            else {
                panic!("an explicitly selected codec cannot copy the H.264 source")
            };
            assert_eq!(settings.codec, Some(codec));
            assert_eq!(settings.video_bps, bps);
            assert_eq!(settings.audio_bps, 96_000);
            assert_eq!(
                dimensions(quality, &src, 0, u64::MAX),
                Some((1280, 720, 30.0))
            );
            assert_eq!(
                quality.estimate_bytes(&src, 0, 8_000),
                u64::from(bps + 96_000)
            );
            let mut silent = info();
            silent.audio_tracks = 0;
            assert_eq!(quality.estimate_bytes(&silent, 0, 8_000), u64::from(bps));
        }
        for mode in [
            Quality::Source,
            Quality::Compact,
            Quality::Fit10,
            Quality::Fit20,
        ] {
            assert_eq!(mode.codec(), None);
        }
        Ok(())
    }

    #[test]
    fn optional_codec_verification_rejects_fallbacks_and_missing_subtypes() {
        for name in [
            "hevc",
            "HEVC",
            "hvc1",
            "{43564548-0000-0010-8000-00AA00389B71}",
        ] {
            assert!(Codec::Hevc.verify(name).is_ok());
            assert!(Codec::Av1.verify(name).is_err());
        }
        for name in ["av1", "AV01", "31305641-0000-0010-8000-00aa00389b71"] {
            assert!(Codec::Av1.verify(name).is_ok());
            assert!(Codec::Hevc.verify(name).is_err());
        }
        for name in ["", "H264", "avc1", "NV12", "AV01-extra"] {
            assert!(Codec::Av1.verify(name).is_err());
            assert!(Codec::Hevc.verify(name).is_err());
        }
    }

    #[test]
    fn profiles_fit_even_dimensions_without_stretching() {
        let src = info();
        assert_eq!(
            dimensions(Quality::Compact, &src, 0, 30_000),
            Some((1280, 720, 30.0))
        );
        assert_eq!(src.preview_size(960), (960, 540));
        let src = Info {
            width: 3440,
            height: 1440,
            ..src
        };
        assert_eq!(src.fit(1280, 720), (1280, 536));
        let src = Info {
            width: 640,
            height: 480,
            ..src
        };
        assert_eq!(src.fit(1280, 720), (640, 480));
    }

    #[test]
    fn fit_uses_the_selection_and_budgets_audio_before_video() {
        let mut src = Info {
            duration_ms: 240_000,
            bytes: 360_000_000,
            ..info()
        };
        for (ms, output) in [
            (8_000, (1920, 1080, 60.0)),
            (15_000, (1280, 720, 60.0)),
            (30_000, (1280, 720, 30.0)),
            (60_000, (960, 540, 30.0)),
            (120_000, (960, 540, 30.0)),
            (150_000, (640, 360, 30.0)),
        ] {
            assert_eq!(
                dimensions(Quality::Fit10, &src, 900, 900 + ms),
                Some(output)
            );
            assert!(Quality::Fit10.estimate_bytes(&src, 900, 900 + ms) <= 9_400_000);
        }
        assert_eq!(
            dimensions(Quality::Fit20, &src, 0, 30_000),
            Some((1280, 720, 60.0))
        );
        assert_eq!(dimensions(Quality::Fit10, &src, 0, 180_000), None);
        assert_eq!(Quality::Fit10.estimate_bytes(&src, 0, 180_000), 0);
        assert_eq!(dimensions(Quality::Fit10, &src, 1_000, 999), None);
        assert_eq!(dimensions(Quality::Fit10, &src, u64::MAX, u64::MAX), None);
        src.audio_tracks = 0;
        assert_eq!(
            dimensions(Quality::Fit10, &src, 0, 180_000),
            Some((640, 360, 30.0))
        );
        src.fps = 29.97;
        assert_eq!(
            dimensions(Quality::Fit10, &src, 0, 15_000),
            Some((1920, 1080, 29.97))
        );
        src.width = 641;
        src.height = 481;
        assert_eq!(
            dimensions(Quality::Fit20, &src, 0, 8_000),
            Some((640, 480, 29.97))
        );
    }

    #[test]
    fn hd_cut_suggestions_match_the_planner_with_and_without_audio() {
        let mut src = Info {
            duration_ms: 120_000,
            bytes: 180_000_000,
            ..info()
        };
        for (quality, remove_audio, seconds) in [
            (Quality::Fit10, false, 44),
            (Quality::Fit10, true, 47),
            (Quality::Fit20, false, 88),
            (Quality::Fit20, true, 94),
        ] {
            let options = ExportOptions {
                remove_audio,
                ..quality.into()
            };
            let estimate = |ms| options.estimate(&src, 0, ms).unwrap();
            let full = estimate(src.duration_ms);
            assert_eq!(
                options.hd_trim_limit(&src, full),
                Some((seconds, 1280, 720))
            );
            let shorter = estimate(seconds * 1000);
            assert_eq!((shorter.width, shorter.height), (1280, 720));
            assert_eq!(options.hd_trim_limit(&src, shorter), None);
            assert!(estimate((seconds + 1) * 1000).height < 720);
        }
        let options = ExportOptions::from(Quality::Fit10);
        let suggestion = |info: &Info| {
            options.hd_trim_limit(info, options.estimate(info, 0, info.duration_ms).unwrap())
        };
        src.audio_tracks = 0;
        src.height = 800;
        let fitted = options.estimate(&src, 0, 47_000).unwrap();
        assert_eq!(suggestion(&src), Some((47, fitted.width, fitted.height)));
        assert_eq!((fitted.width, fitted.height), (1280, 532));
        src.width = 640;
        src.height = 360;
        assert_eq!(suggestion(&src), None);
    }

    #[test]
    fn optional_detail_preserves_the_same_limit_and_leaves_other_tiers_alone() {
        let mut source = info();
        let compare = |src: &Info, quality: Quality, ms| {
            let options = ExportOptions::from(quality);
            let detail = ExportOptions {
                prefer_detail: true,
                ..options
            };
            let a = options.estimate(src, 0, ms).unwrap();
            let b = detail.estimate(src, 0, ms).unwrap();
            assert_eq!((a.bytes, a.direct_copy), (b.bytes, b.direct_copy));
            let expected = (a.fps != b.fps).then_some(detail);
            assert_eq!(options.detail_variant(src, 0, ms), expected);
            assert_eq!(detail.detail_variant(src, 0, ms), expected);
            ((a.width, a.height, a.fps), (b.width, b.height, b.fps))
        };
        for (quality, ms) in [(Quality::Fit10, 15_000), (Quality::Fit20, 30_000)] {
            assert_eq!(
                compare(&source, quality, ms),
                ((1280, 720, 60.0), (1920, 1080, 30.0))
            );
        }
        for (quality, ms) in [
            (Quality::Fit10, 30_000),
            (Quality::Fit20, 8_000),
            (Quality::Compact, 15_000),
            (Quality::Source, 30_000),
        ] {
            let (a, b) = compare(&source, quality, ms);
            assert_eq!(a, b);
        }
        source.width = 1280;
        source.height = 720;
        let (a, b) = compare(&source, Quality::Fit20, 30_000);
        assert_eq!(a, b);
        assert_eq!(b.2, 60.0);

        // A previous selection can leave prefer_detail true when opening
        // an odd-sized import. Both even-rounded outputs have the same size.
        source.width = 961;
        source.height = 721;
        let (a, b) = compare(&source, Quality::Fit20, 30_000);
        assert_eq!(a, (960, 720, 60.0));
        assert_eq!(b, a);
    }

    #[test]
    fn fit_copies_only_the_entire_file_up_to_the_exact_limit() {
        for quality in [Quality::Fit10, Quality::Fit20] {
            let cap = quality.limit().unwrap();
            let src = Info {
                width: 3840,
                height: 2160,
                bytes: cap,
                duration_ms: 600_000,
                ..info()
            };
            // A direct copy needs no minimum bitrate or duration restriction.
            assert_eq!(
                dimensions(quality, &src, 0, u64::MAX),
                Some((3840, 2160, 60.0))
            );
            assert_eq!(quality.estimate_bytes(&src, 0, u64::MAX), cap);
            assert_eq!(dimensions(quality, &src, 1, u64::MAX), None);
            assert_eq!(
                dimensions(quality, &src, 0, 2_000),
                Some((1920, 1080, 60.0))
            );
            let over = Info {
                bytes: cap + 1,
                ..src
            };
            assert_eq!(dimensions(quality, &over, 0, u64::MAX), None);
        }
    }

    #[test]
    fn explicit_silence_always_omits_the_track_even_if_the_source_fits() -> Result<()> {
        let mut source = Info {
            bytes: 9_000_000,
            ..info()
        };
        for quality in [
            Quality::Source,
            Quality::Compact,
            Quality::Fit10,
            Quality::Fit20,
            Quality::Hevc,
            Quality::Av1,
        ] {
            let options = ExportOptions {
                remove_audio: true,
                ..quality.into()
            };
            let Plan::Render(settings) = options.plan(&source, source.duration_ms)? else {
                panic!("a silent export must never copy the original file");
            };
            assert_eq!(settings.audio_bps, 0);
            let estimate = options.estimate(&source, 0, u64::MAX).unwrap();
            assert!(!estimate.direct_copy);
            assert_eq!(
                estimate.bytes,
                u64::from(settings.video_bps) * source.duration_ms / 8000
            );
        }
        let options = ExportOptions {
            remove_audio: true,
            ..Quality::Source.into()
        };
        let Plan::Render(settings) = options.plan(&source, source.duration_ms)? else {
            panic!("a silent export must render");
        };
        assert!(check_render(&settings, &source, source.duration_ms).is_err());
        source.audio_tracks = 0;
        assert!(check_render(&settings, &source, source.duration_ms).is_ok());
        Ok(())
    }

    #[test]
    fn small_files_still_need_a_complete_video_and_audio_track() {
        let Plan::Render(settings) = ExportOptions::from(Quality::Compact)
            .plan(&info(), 10_000)
            .unwrap()
        else {
            panic!("expected a render");
        };
        let mut output = Info {
            width: 1280,
            height: 720,
            duration_ms: 10_034,
            bytes: 3_000_000,
            fps: 30.0,
            ..info()
        };
        assert!(check_render(&settings, &output, 10_000).is_ok());
        assert!(check_render(&settings, &output, 30_000).is_err());
        assert!(check_render(&settings, &output, 8_000).is_err());
        output.audio_tracks = 0;
        assert!(check_render(&settings, &output, 10_000).is_err());
        output.audio_tracks = 2;
        assert!(check_render(&settings, &output, 10_000).is_err());
        output.audio_tracks = 1;
        output.fps = 1.0;
        assert!(check_render(&settings, &output, 11_000).is_err());
        output.fps = 30.0;
        output.width += 2;
        assert!(check_render(&settings, &output, 10_000).is_err());
    }

    #[test]
    fn overshoot_retries_once_with_less_video_and_discards_failed_attempts() -> Result<()> {
        let quality = Quality::Fit10;
        let cap = quality.limit().unwrap();
        let src = info();
        for final_bytes in [cap, cap + 1] {
            let stage = tempfile::tempdir()?;
            let Plan::Render(settings) =
                ExportOptions::from(quality).plan(&src, src.duration_ms)?
            else {
                panic!("expected a render")
            };
            let mut attempts = vec![];
            let mut progress = vec![];
            let result = render_staged(
                stage.path(),
                settings,
                Some(cap),
                src.duration_ms,
                |step| progress.push(step),
                |dest, settings, report| {
                    assert_eq!(settings.audio_bps, 96_000);
                    attempts.push((dest.to_owned(), settings.video_bps));
                    for pct in [0, 50, 20, 100, 100, 255] {
                        report(pct);
                    }
                    fs::OpenOptions::new().write(true).open(dest)?.set_len(
                        if attempts.len() == 1 {
                            11_000_000
                        } else {
                            final_bytes
                        },
                    )?;
                    Ok(())
                },
            );
            assert_eq!(attempts.len(), 2);
            assert_ne!(attempts[0].0, attempts[1].0);
            assert!(attempts[0].1 > attempts[1].1);
            assert!(!attempts[0].0.exists());
            let expected: Vec<_> = [false, true]
                .into_iter()
                .flat_map(|retry| {
                    [0, 50, 99].map(|percent| ExportProgress::Encoding { percent, retry })
                })
                .collect();
            assert_eq!(progress, expected);
            let mut overall = Vec::new();
            progress
                .into_iter()
                .chain([
                    ExportProgress::Checking,
                    ExportProgress::Publishing,
                    ExportProgress::Complete,
                ])
                .for_each(overall_progress(true, |pct| overall.push(pct)));
            assert!(overall.windows(2).all(|w| w[0] < w[1]));
            assert_eq!(overall.last(), Some(&100));
            if final_bytes <= cap {
                assert_eq!(fs::metadata(result?)?.len(), cap);
            } else {
                assert!(result.unwrap_err().to_string().contains("exceeds 10 MB"));
            }
            assert_eq!(fs::read_dir(stage.path())?.count(), 0);
        }
        Ok(())
    }

    #[test]
    fn publishing_does_not_clobber_other_exports() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("another game.mp4");
        fs::write(&source, b"original").unwrap();
        for i in 0..3 {
            let output = tempfile::NamedTempFile::new_in(folder.path())
                .unwrap()
                .into_temp_path();
            fs::write(&output, [i]).unwrap();
            let destination = publish(&source, folder.path(), output, false).unwrap();
            assert_eq!(fs::read(&destination).unwrap(), [i]);
        }
        assert_eq!(fs::read(&source).unwrap(), b"original");
        assert_eq!(
            fs::read(folder.path().join("another game - Trim.mp4")).unwrap(),
            [0]
        );
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 4);
    }
}
