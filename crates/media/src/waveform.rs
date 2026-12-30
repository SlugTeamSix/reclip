//! Bounded, timeline-aligned peak extraction. Each active track owns one
//! small PCM block. The result contains no PCM and never touches disk.
use std::{
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};

use super::{Info, TrackMix, backend::AudioReader, marked_split};

/// One byte per interval, evenly spread over the *video* duration.
pub const WAVEFORM_BINS: usize = 4096;

/// Decode peaks over the whole clip at the selected Reclip balance. Other
/// multi-track files use the first audio stream, matching rendered exports.
/// Preview volume, mute and trim handles do not affect the stored peaks.
///
/// Run on a worker. No track, cancellation and timeouts return None. Decoded
/// silence produces zeros. Clips over an hour are outside the analysis budget.
pub fn waveform(
    path: &Path,
    info: &Info,
    mix: TrackMix,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Vec<u8>>> {
    if cancelled() || !info.has_audio() {
        return Ok(None);
    }
    // Bound work even if a damaged file never reports end-of-stream. A
    // waveform failure must not interfere with editing or playing the clip.
    ensure!(
        (1..=3_600_000).contains(&info.duration_ms),
        "Unsupported waveform duration"
    );
    // Let a long local clip keep making progress on a slow decoder. A
    // stalled packet loop gets no extra time as the video gets longer.
    let deadline = Instant::now() + Duration::from_millis(info.duration_ms.clamp(30_000, 120_000));
    let meta = path.metadata()?;
    ensure!(
        meta.is_file() && meta.len() == info.bytes,
        "The clip changed"
    );
    let balance = info.checked_mix((mix != TrackMix::default()).then_some(mix))?;
    if balance.is_some() {
        ensure!(
            marked_split(path, meta.len())?,
            "The separate tracks changed"
        );
    }
    let mut peaks = vec![0; WAVEFORM_BINS];
    // The recorded mix includes the limiter. Never infer it by adding two
    // envelopes, or substitute it when the user has removed their mic.
    let (index, gain) = match balance {
        None => (0, 100),
        Some(m) if m.silent() => return Ok(Some(peaks)),
        Some(m) if m.game == 0 => (2, m.mic),
        Some(m) => (1, m.game),
    };
    if cancelled() {
        return Ok(None);
    }
    let mut primary = Track::open(path, index, gain, info.duration_ms)?;
    if cancelled() || Instant::now() >= deadline {
        return Ok(None);
    }
    let mut mic = if index == 1 && mix.mic > 0 {
        Some(Track::open(path, 2, mix.mic, info.duration_ms)?)
    } else {
        None
    };
    let rate = primary.reader.rate;
    ensure!(
        mic.as_ref().is_none_or(|m| m.reader.rate == rate),
        "Mismatched stem rates"
    );
    let frames = (info.duration_ms * u64::from(rate)).div_ceil(1000) as i64;
    let mut cursor = 0;
    while cursor < frames {
        let until = deadline.min(Instant::now() + Duration::from_secs(30));
        let stop = || cancelled() || Instant::now() >= until;
        if stop() {
            return Ok(None);
        }
        primary.refill(cursor, &stop)?;
        if let Some(mic) = &mut mic {
            mic.refill(cursor, &stop)?;
        }
        if stop() {
            return Ok(None);
        }
        cursor = accumulate(
            &mut peaks,
            cursor,
            frames,
            (&primary.block, primary.gain),
            mic.as_ref().map(|m| (&m.block, m.gain)),
        );
    }
    Ok((!cancelled()).then_some(peaks))
}

// Accumulate only the overlap for which both decoders have responded.
// Advance over gaps without compressing time. An ended track (start = MAX)
// contributes silence until its partner finishes. Gain and channel mixing
// happen before peak detection, preserving both clipping and cancellation.
fn accumulate(
    peaks: &mut [u8],
    cursor: i64,
    frames: i64,
    (first, gain): (&Block, i32),
    mic: Option<(&Block, i32)>,
) -> i64 {
    let start = cursor.max(first.start.min(mic.map_or(i64::MAX, |(b, _)| b.start)));
    let end = frames
        .min(first.end())
        .min(mic.map_or(i64::MAX, |(b, _)| b.end()));
    for pos in start..end {
        let [left, right] = first.get(pos);
        let voice = mic.map_or(0, |(b, level)| i32::from(b.get(pos)[0]) * level);
        let magnitude = |s| (i32::from(s) * gain + voice).unsigned_abs();
        let peak = magnitude(left).max(magnitude(right));
        let bin = (pos * peaks.len() as i64 / frames) as usize;
        const FULL: u32 = 32768 * 100;
        let scaled = ((peak * 255 + FULL / 2) / FULL).min(255) as u8;
        peaks[bin] = peaks[bin].max(scaled);
    }
    end
}

struct Track {
    reader: AudioReader,
    block: Block,
    gain: i32,
}

impl Track {
    fn open(path: &Path, index: u32, gain: u8, duration_ms: u64) -> Result<Self> {
        Ok(Self {
            reader: AudioReader::open(path, index, duration_ms)?,
            block: Block::default(),
            gain: i32::from(gain),
        })
    }

    fn refill(&mut self, cursor: i64, stop: &dyn Fn() -> bool) -> Result<()> {
        while self.block.end() <= cursor {
            if stop() || !self.reader.read(&mut self.block, stop)? {
                self.block.start = i64::MAX;
                self.block.pcm.clear();
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Block {
    start: i64,
    pcm: Vec<[i16; 2]>,
}

impl Block {
    fn end(&self) -> i64 {
        self.start + self.pcm.len() as i64
    }

    fn get(&self, pos: i64) -> [i16; 2] {
        self.pcm
            .get((pos - self.start) as usize)
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn set(&mut self, start: i64, channels: usize, data: &[u8]) -> Result<()> {
        ensure!(
            (1..=8).contains(&channels)
                && !data.is_empty()
                && data.len() <= 1024 * 1024
                && data.len().is_multiple_of(2 * channels),
            "Invalid waveform PCM block"
        );
        self.start = start;
        self.pcm.clear();
        self.pcm
            .extend(data.chunks_exact(2 * channels).map(|frame| {
                let (samples, _) = frame.as_chunks::<2>();
                match samples {
                    [mono] => [i16::from_le_bytes(*mono); 2],
                    [left, right] => [i16::from_le_bytes(*left), i16::from_le_bytes(*right)],
                    _ => {
                        // Surround imports have no separate stems. Preserve
                        // their loudest channel without phase cancellation.
                        let loudest = samples
                            .iter()
                            .copied()
                            .map(i16::from_le_bytes)
                            .max_by_key(|s| s.unsigned_abs())
                            .unwrap();
                        [loudest; 2]
                    }
                }
            }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_windows_clip_preroll_and_pad_gaps_on_the_video_clock() {
        let mut peaks = [0; 8];
        // A frame before zero and one beyond the video end must be discarded.
        let a = Block {
            start: -1,
            pcm: vec![[32767; 2], [0, i16::MIN], [4096, -4096]],
        };
        let b = Block {
            start: 5,
            pcm: vec![[8192; 2], [0; 2], [16384; 2], [32767; 2]],
        };
        let pos = accumulate(&mut peaks, 0, 8, (&a, 100), None);
        assert_eq!(pos, 2);
        assert_eq!(accumulate(&mut peaks, pos, 8, (&b, 100), None), 8);
        assert_eq!(peaks, [255, 32, 0, 0, 0, 64, 0, 128]);
    }

    #[test]
    fn mix_samples_before_measuring_peaks_even_with_different_packet_edges() {
        let game = Block {
            start: 0,
            pcm: vec![[16384; 2]; 4],
        };
        let mic = Block {
            start: 1,
            pcm: vec![[-8192; 2], [32767; 2]],
        };
        let ended = Block {
            start: i64::MAX,
            ..Block::default()
        };
        let mut peaks = [0; 4];
        let pos = accumulate(&mut peaks, 0, 4, (&game, 50), Some((&mic, 100)));
        assert_eq!(pos, 3);
        assert_eq!(
            accumulate(&mut peaks, pos, 4, (&game, 50), Some((&ended, 100))),
            4
        );
        assert_eq!(peaks, [64, 0, 255, 64]);
    }

    #[test]
    fn pcm_blocks_require_whole_frames_and_preserve_the_loudest_channel() {
        let mut block = Block::default();
        assert!(block.set(0, 0, &[0, 0]).is_err());
        assert!(block.set(0, 2, &[0, 0, 0]).is_err());
        block.set(1, 1, &[64, 0]).unwrap();
        assert_eq!(block.get(1), [64; 2]);
        block.set(4, 3, &[1, 0, 0, 0, 0, 128]).unwrap();
        assert_eq!(block.get(4), [i16::MIN; 2]);
    }
}
