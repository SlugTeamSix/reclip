//! Local MP4 preview, thumbnails and trim/export. The Windows build relies on
//! system media codecs. All blocking methods are intended for background threads.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Context, Result, ensure};

#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(not(windows), path = "ffmpeg.rs")]
mod backend;

mod export;
mod player;
mod split;
mod waveform;

pub use export::{
    Estimate, ExportControl, ExportOptions, ExportProgress, OptionalEncoders, Quality, export,
    optional_encoders, trim_replay,
};
pub use player::{Player, Snapshot};
pub use waveform::{WAVEFORM_BINS, waveform};

/// Balance of the two isolated tracks, as percentages of their recorded level.
/// At unity, use the recorder's pre-mixed track including its peak limiter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackMix {
    pub game: u8,
    pub mic: u8,
}

impl Default for TrackMix {
    fn default() -> Self {
        Self {
            game: 100,
            mic: 100,
        }
    }
}

impl TrackMix {
    pub fn silent(self) -> bool {
        self.game == 0 && self.mic == 0
    }
}

#[derive(Clone, Debug)]
pub struct Info {
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bytes: u64,
    /// Tracks reported by the source, including inactive audio.
    pub audio_tracks: u32,
    /// A Reclip recording with an identified mix, game and microphone layout.
    pub split_audio: bool,
}

impl Info {
    pub fn has_audio(&self) -> bool {
        self.audio_tracks != 0
    }

    /// Never fall back to playing or copying an unverified track when the
    /// user expected to remove a voice or change the balance.
    fn checked_mix(&self, mix: Option<TrackMix>) -> Result<Option<TrackMix>> {
        if let Some(balance) = mix {
            ensure!(
                self.split_audio && self.audio_tracks == 3,
                "This clip doesn't have separate Reclip audio tracks. Refresh the library."
            );
            ensure!(
                balance.game <= 100 && balance.mic <= 100,
                "Track levels must be between 0 and 100 percent"
            );
        }
        Ok(mix.filter(|m| *m != TrackMix::default()))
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

// Ordinary imported videos can have any number and order of audio streams.
// Recognize Reclip's explicit final MP4 free box, then validate all three
// stream formats with the native reader before enabling any track controls.
fn marked_split(path: &Path, bytes: u64) -> Result<bool> {
    const MARKER: &[u8; 16] = b"\0\0\0\x10freeRCL7MIX1";
    if bytes < MARKER.len() as u64 {
        return Ok(false);
    }
    let mut file = File::open(path).context("Can't read the clip's audio layout")?;
    let mut footer = [0; MARKER.len()];
    file.seek(SeekFrom::End(-(MARKER.len() as i64)))?;
    file.read_exact(&mut footer)?;
    if &footer != MARKER {
        return Ok(false);
    }
    split::verify_roles(&mut file, bytes - MARKER.len() as u64).context(
        "Can't verify the Reclip mix, game and microphone tracks. Use the original recording",
    )?;
    Ok(true)
}

fn open_expected(path: &Path, codec: Option<export::Codec>) -> Result<(Info, backend::Source)> {
    let metadata = path.metadata().context("Can't read the clip")?;
    ensure!(
        metadata.is_file() && metadata.len() > 0,
        "Empty or missing clip"
    );
    let split_audio = marked_split(path, metadata.len())?;
    let (mut info, source) =
        backend::open(path, codec, split_audio).context("Can't read video properties")?;
    ensure!(info.width > 0 && info.height > 0, "No video stream");
    ensure!(info.duration_ms > 0, "Clip has no duration");
    if !(0.01..=1000.0).contains(&info.fps) {
        info.fps = 30.0;
    }
    info.bytes = metadata.len();
    Ok((info, source))
}

/// Reuse one open clip while decoding independent timeline cells. Keep this
/// reader on the worker thread and drop it when the editor switches clips.
pub struct ThumbnailReader {
    decoder: backend::ThumbnailSource,
    info: Info,
    size: (u32, u32),
}

impl ThumbnailReader {
    pub fn open(path: &Path, max_width: u32) -> Result<Self> {
        let (info, source) = open(path)?;
        let size = info.preview_size(max_width);
        Ok(Self {
            decoder: backend::ThumbnailSource::new(source)?,
            info,
            size,
        })
    }

    /// Decode the nearest video frame, even between keyframes.
    pub fn frame(&self, ms: u64) -> Result<Frame> {
        self.decoder.read(
            ms.min(self.info.duration_ms - 1),
            self.size,
            &self.info,
            false,
        )
    }
}

/// Read metadata and one inexpensive preview image for a gallery card.
pub fn card(path: &Path, max_width: u32) -> Result<(Info, Frame)> {
    let reader = ThumbnailReader::open(path, max_width)?;
    let frame =
        reader
            .decoder
            .read(reader.info.duration_ms / 4, reader.size, &reader.info, true)?;
    Ok((reader.info, frame))
}

/// Decode timeline previews in the order requested. Out-of-range positions are
/// clamped to the final millisecond. Call this from a background thread.
pub fn thumbnails(path: &Path, times_ms: &[u64], max_width: u32) -> Result<Vec<Frame>> {
    if times_ms.is_empty() {
        return Ok(Vec::new());
    }
    let reader = ThumbnailReader::open(path, max_width)?;
    times_ms.iter().map(|&ms| reader.frame(ms)).collect()
}
