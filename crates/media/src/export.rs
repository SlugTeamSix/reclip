use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use tempfile::{Builder, TempPath};

use super::{Info, backend, open, probe};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Keep source dimensions. An untrimmed clip is copied without re-encoding.
    Source,
    /// Cap resolution, frame rate and bitrate for smaller uploads.
    Compact,
}

impl Quality {
    pub fn estimate_bytes(&self, info: &Info, start_ms: u64, end_ms: u64) -> u64 {
        let duration = end_ms.min(info.duration_ms).saturating_sub(start_ms);
        if *self == Self::Source && duration == info.duration_ms {
            return info.bytes;
        }
        let settings = Encoding::new(info, *self);
        let bits_per_sec = u64::from(settings.video_bps + settings.audio_bps);
        bits_per_sec.saturating_mul(duration) / 8_000
    }
}

/// Share the same bitrate and dimensions between the estimate and the encoder.
pub(super) struct Encoding {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_bps: u32,
    pub audio_bps: u32,
}

impl Encoding {
    fn new(info: &Info, quality: Quality) -> Self {
        let audio_bps = if info.has_audio { 128_000 } else { 0 };
        let source_bps = info.bytes.saturating_mul(8_000) / info.duration_ms.max(1);
        let video_bps = source_bps
            .saturating_sub(audio_bps)
            .clamp(350_000, 60_000_000) as u32;
        let (size, fps, bitrate) = match quality {
            Quality::Source => ((info.width, info.height), info.fps, video_bps),
            Quality::Compact => (
                info.fit(1280, 720),
                info.fps.min(30.0),
                video_bps.min(3_000_000),
            ),
        };
        Self {
            width: size.0.max(2) & !1,
            height: size.1.max(2) & !1,
            fps,
            video_bps: bitrate,
            audio_bps: audio_bps as u32,
        }
    }
}

/// Export a new MP4 into `output_folder`. The original is opened read-only.
/// `progress` is invoked synchronously on the calling thread, in 0..=100. Only
/// the last update means the finished file is visible in the gallery.
pub fn export(
    path: &Path,
    output_folder: &Path,
    start_ms: u64,
    end_ms: u64,
    quality: Quality,
    mut progress: impl FnMut(u8),
) -> Result<PathBuf> {
    let (info, source) = open(path)?;
    let end_ms = end_ms.min(info.duration_ms);
    ensure!(
        start_ms < end_ms,
        "Select part of the clip before exporting"
    );
    fs::create_dir_all(output_folder).context("Can't create the export folder")?;

    // Hide partial files from the gallery and keep the final rename on a single
    // volume. WinRT identifies the destination container from the .mp4 suffix.
    let stage = Builder::new()
        .prefix(".reclip-")
        .tempdir_in(output_folder)?;
    let output = Builder::new()
        .suffix(".mp4")
        .tempfile_in(stage.path())?
        .into_temp_path();
    let entire = start_ms == 0 && end_ms == info.duration_ms;
    progress(0);
    if entire && quality == Quality::Source {
        let copied = fs::copy(path, &output).context("Can't copy the original clip")?;
        ensure!(
            copied == info.bytes,
            "The original clip changed during export"
        );
    } else {
        let mut last = 0;
        backend::render(
            &source,
            &output,
            start_ms..end_ms,
            &Encoding::new(&info, quality),
            |value| {
                let value = value.min(99);
                if value > last {
                    progress(value);
                    last = value;
                }
            },
        )
        .context("Can't encode the selected range")?;

        // Verify that the MP4 was finalized and retained the original's audio
        // before exposing it to the gallery or marking the export complete.
        let rendered = probe(&output).context("The encoded MP4 could not be opened")?;
        ensure!(
            !info.has_audio || rendered.has_audio,
            "The encoder dropped the audio track"
        );
    }
    let file = publish(path, output_folder, output, entire)?;
    progress(100);
    Ok(file)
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

    fn info() -> Info {
        Info {
            width: 1920,
            height: 1080,
            fps: 60.0,
            duration_ms: 30_000,
            bytes: 36_000_000,
            has_audio: true,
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
            has_audio: false,
            ..src
        };
        assert_eq!(
            Quality::Compact.estimate_bytes(&silent, 29_000, u64::MAX),
            375_000
        );
    }

    #[test]
    fn profiles_fit_even_dimensions_without_stretching() {
        let src = info();
        let encode = Encoding::new(&src, Quality::Compact);
        assert_eq!((encode.width, encode.height, encode.fps), (1280, 720, 30.0));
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
