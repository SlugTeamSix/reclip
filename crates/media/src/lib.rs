//! Local MP4 preview, thumbnails and trim/export. The Windows build relies on
//! system media codecs. All blocking methods are intended for background threads.

use std::path::Path;

use anyhow::{Context, Result, ensure};

#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(not(windows), path = "ffmpeg.rs")]
mod backend;

mod export;
mod player;

pub use export::{
    Estimate, ExportControl, ExportOptions, ExportProgress, OptionalEncoders, Quality, export,
    optional_encoders, trim_replay,
};
pub use player::{Player, Snapshot};

#[derive(Clone, Debug)]
pub struct Info {
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bytes: u64,
    /// Tracks reported by the source, including inactive audio.
    pub audio_tracks: u32,
}

impl Info {
    pub fn has_audio(&self) -> bool {
        self.audio_tracks != 0
    }

    /// Preserve aspect ratio, avoid upscaling and keep the size of an individual
    /// preview bounded even for tall recordings or invalid input dimensions.
    fn fit(&self, max_width: u32, max_height: u32) -> (u32, u32) {
        let scale = (max_width as f64 / self.width as f64)
            .min(max_height as f64 / self.height as f64)
            .min(1.0);
        let even = |n: u32| ((n as f64 * scale).round() as u32).max(2) & !1;
        (even(self.width), even(self.height))
    }

    fn preview_size(&self, max_width: u32) -> (u32, u32) {
        self.fit(max_width.clamp(2, 1920), 1080)
    }
}

/// Tightly packed top-down BGRA8 pixels, ready to move into a gallery image.
#[derive(Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Read a local file's duration, dimensions, audio availability and file size.
pub fn probe(path: &Path) -> Result<Info> {
    Ok(open(path)?.0)
}

// Keep the platform source alive across metadata, thumbnails or rendering so
// opening a card or exporting a selection only instantiates the reader once.
fn open(path: &Path) -> Result<(Info, backend::Source)> {
    open_expected(path, None)
}

fn open_expected(path: &Path, codec: Option<export::Codec>) -> Result<(Info, backend::Source)> {
    let metadata = path.metadata().context("Can't read the clip")?;
    ensure!(
        metadata.is_file() && metadata.len() > 0,
        "Empty or missing clip"
    );
    let (mut info, source) = backend::open(path, codec).context("Can't read video properties")?;
    ensure!(info.width > 0 && info.height > 0, "No video stream");
    ensure!(info.duration_ms > 0, "Clip has no duration");
    if !(0.01..=1000.0).contains(&info.fps) {
        info.fps = 30.0;
    }
    info.bytes = metadata.len();
    Ok((info, source))
}

/// Read metadata and one inexpensive preview image for a gallery card.
pub fn card(path: &Path, max_width: u32) -> Result<(Info, Frame)> {
    let (info, source) = open(path)?;
    let size = info.preview_size(max_width);
    let frame = backend::thumbnails(&source, &[info.duration_ms / 4], size, &info, true)?
        .pop()
        .context("Can't decode the preview image")?;
    Ok((info, frame))
}

/// Decode timeline previews in the order requested. Out-of-range positions are
/// clamped to the final millisecond. Call this from a background thread.
pub fn thumbnails(path: &Path, times_ms: &[u64], max_width: u32) -> Result<Vec<Frame>> {
    if times_ms.is_empty() {
        return Ok(Vec::new());
    }
    let (info, source) = open(path)?;
    let size = info.preview_size(max_width);
    let times = times_ms
        .iter()
        .map(|&t| t.min(info.duration_ms - 1))
        .collect::<Vec<_>>();
    let frames = backend::thumbnails(&source, &times, size, &info, false)?;
    ensure!(
        frames.len() == times.len(),
        "Some thumbnails could not be decoded"
    );
    Ok(frames)
}
