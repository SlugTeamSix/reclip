//! Package compressed video directly when the encoder honors the keyframe
//! interval. AAC encoding and any exceptional long-GOP trim run only on save.
use std::{
    fs,
    io::{BufWriter, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Local};
use mp4::{AacConfig, AvcConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig};
use reclip_video::nal_units;
use ruaac::{AacEncoder, EncoderOptions};

use crate::replay::{
    AUDIO_JITTER_FRAMES, Clip, MIC_FRAME, PCM_FRAME, Picture, SAMPLE_RATE, SECOND, Sound,
};

const AUDIO_BITRATE: u32 = 160_000;
const BLOCK: usize = 1024;

pub fn save(clip: Clip, folder: &Path, game: &str, when: DateTime<Local>) -> Result<PathBuf> {
    fs::create_dir_all(folder).context("Cannot create the clips folder")?;
    // A long GOP needs a decoder input with extra footage. Keep it in
    // system temp, even if the user's clips folder syncs to a cloud drive.
    // Stage the trimmed output on the final volume for atomic publication.
    let scratch = (clip.trim_lead_ms > 0)
        .then(|| {
            tempfile::Builder::new()
                .prefix(".reclip-")
                .tempdir_in(folder)
        })
        .transpose()?;
    let mut file = tempfile::Builder::new();
    file.prefix(".reclip-");
    let mut output = if scratch.is_some() {
        file.suffix(".mp4")
            .tempfile()
            .context("Cannot stage the decoder input")?
    } else {
        file.suffix(".part")
            .tempfile_in(folder)
            .context("Cannot write to the clips folder")?
    };
    {
        let mut stream = BufWriter::with_capacity(256 * 1024, output.as_file_mut());
        mux(&clip, &mut stream)?;
        stream.flush()?;
    }
    // The temporary MP4 now owns all the data the renderer needs. Let
    // the replay evict its old packets even during a slow precise trim.
    let trim_lead_ms = clip.trim_lead_ms;
    let last_duration = clip.pictures.last().context("Empty replay")?.duration;
    drop(clip);
    let mut output = if let Some(scratch) = &scratch {
        // Close the muxer file handle before asking Windows to open it.
        let original = output.into_temp_path();
        let period = last_duration.clamp(1, SECOND);
        let fps = ((SECOND + period / 2) / period).clamp(1, 120) as u32;
        let trimmed = reclip_media::trim_replay(&original, scratch.path(), trim_lead_ms, fps)
            .context("Could not trim the replay from its preceding keyframe")?;
        fs::File::options()
            .write(true)
            .open(&trimmed)?
            .sync_all()
            .context("Could not flush the trimmed replay to disk")?;
        trimmed
    } else {
        output
            .as_file()
            .sync_all()
            .context("Could not flush the video to disk")?;
        output.into_temp_path()
    };

    // Prefixing with a date also avoids reserved DOS names (CON, AUX, etc).
    let title: String = game
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .take(64)
        .collect();
    let base = format!(
        "{} {}",
        when.format("%Y-%m-%d %H-%M-%S"),
        title.trim_matches([' ', '.'])
    );
    for index in 0..1000 {
        let path = folder.join(if index == 0 {
            format!("{}.mp4", base.trim_end())
        } else {
            format!("{} ({index}).mp4", base.trim_end())
        });
        match output.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => output = e.path,
            Err(e) => return Err(e.error).context("Cannot publish the clip"),
        }
    }
    bail!("Too many clips with this filename")
}

fn video_track(first: &Picture, clip: &Clip) -> Result<TrackConfig> {
    ensure!(first.key, "Replay did not start with a keyframe");
    let (sps, pps) = first.parameters();
    ensure!(
        (4..=65535).contains(&sps.len()) && (2..=65535).contains(&pps.len()),
        "The encoder did not supply valid H.264 parameters"
    );
    let mut track = TrackConfig::from(AvcConfig {
        width: clip.width.try_into()?,
        height: clip.height.try_into()?,
        seq_param_set: sps.to_vec(),
        pic_param_set: pps.to_vec(),
    });
    track.timescale = SAMPLE_RATE;
    Ok(track)
}

fn avc_sample(picture: &Picture, time: u64, next: u64, mut bytes: Vec<u8>) -> Result<Mp4Sample> {
    // MP4 carries length-prefixed AVC samples and stores the parameter sets
    // once in avcC. Keep SEI and all picture slices, including multi-slice IDRs.
    bytes.clear();
    bytes.reserve_exact(picture.data.len() + 16);
    let mut slice = false;
    let mut idr = false;
    for unit in nal_units(&picture.data) {
        match unit[0] & 31 {
            7..=9 => continue,
            5 => {
                idr = true;
                slice = true;
            }
            1..=4 => slice = true,
            _ => {}
        }
        bytes.extend_from_slice(&u32::try_from(unit.len())?.to_be_bytes());
        bytes.extend_from_slice(unit);
    }
    ensure!(slice && (!picture.key || idr), "Invalid H.264 picture");
    Ok(Mp4Sample {
        start_time: time,
        duration: next
            .checked_sub(time)
            .context("Video timestamps went backwards")?
            .try_into()?,
        rendering_offset: 0,
        is_sync: idr,
        bytes: bytes.into(),
    })
}

// Use a common timescale for the movie and both tracks. Round absolute offsets,
// rather than frame durations, so 59.94 fps and dropped frames don't drift.
fn samples(delta: u64) -> u64 {
    (delta * u64::from(SAMPLE_RATE) + SECOND / 2) / SECOND
}

fn mux(clip: &Clip, stream: &mut (impl Write + Seek)) -> Result<()> {
    let first = clip.pictures.first().context("The replay is empty")?;
    let last = clip.pictures.last().unwrap();
    let span = last
        .pts
        .checked_sub(first.pts)
        .context("Invalid replay timestamp")?
        .saturating_add(last.duration.clamp(1, SECOND));
    ensure!(
        clip.trim_lead_ms <= crate::replay::MAX_DECODE_LEAD / 10_000
            && span > clip.trim_lead_ms * 10_000
            && span - clip.trim_lead_ms * 10_000 <= 125 * SECOND,
        "The replay timestamp range is invalid"
    );
    let end = samples(span).max(1);
    let config = Mp4Config {
        major_brand: "isom".parse()?,
        minor_version: 512,
        compatible_brands: vec![
            "isom".parse()?,
            "iso2".parse()?,
            "avc1".parse()?,
            "mp41".parse()?,
        ],
        timescale: SAMPLE_RATE,
    };
    let mut writer = Mp4Writer::write_start(stream, &config)?;
    writer.add_track(&video_track(first, clip)?)?;
    let mut audio = if !clip.sounds.is_empty() || !clip.mic.is_empty() {
        let mut track = TrackConfig::from(AacConfig {
            bitrate: AUDIO_BITRATE,
            ..Default::default()
        });
        track.timescale = SAMPLE_RATE;
        writer.add_track(&track)?;
        Some(AacStream::new(clip, first.pts, end)?)
    } else {
        None
    };

    let mut time = 0;
    let mut video = Vec::new();
    for (index, picture) in clip.pictures.iter().enumerate() {
        let next = clip
            .pictures
            .get(index + 1)
            .map_or(end, |p| samples(p.pts.saturating_sub(first.pts)));
        ensure!(next > time && next <= end, "Invalid video timestamps");
        let sample = avc_sample(picture, time, next, video)?;
        writer.write_sample(1, &sample)?;
        // The writer copied the payload into its own chunk. Reuse this
        // allocation for the next conversion, including across keyframes.
        video = sample.bytes.into();
        if let Some(audio) = &mut audio {
            audio.write_until(&mut writer, next)?;
        }
        time = next;
    }
    // Release scratch space before the writer builds the MP4 index.
    drop((audio, video));
    writer.write_end()?;
    Ok(())
}

// WASAPI endpoints can start, pause and drift independently. Each cursor maps
// its own packets onto the same video clock, using just one AAC block of PCM.
struct Pcm<'a> {
    playback: CursorPcm<'a>,
    mic: CursorPcm<'a>,
}

impl<'a> Pcm<'a> {
    fn new(clip: &'a Clip, base: u64) -> Self {
        Self {
            playback: CursorPcm::new(&clip.sounds, base),
            mic: CursorPcm::new(&clip.mic, base),
        }
    }

    fn planar(&mut self, offset: i64, clip_end: i64, block: &mut [f32; 2 * BLOCK]) {
        block.fill(0.0);
        // Only silence may enter AAC after the last selected sample.
        let end = (offset + BLOCK as i64).min(clip_end);
        let sample = |lo, hi| i16::from_le_bytes([lo, hi]) as f32 / 32768.0;
        self.playback
            .read::<PCM_FRAME>(offset, end, |out, [l, h, r, s]| {
                block[out] = sample(l, h);
                block[BLOCK + out] = sample(r, s);
            });
        self.mic.read::<MIC_FRAME>(offset, end, |out, [lo, hi]| {
            let voice = sample(lo, hi);
            block[out] = mix(block[out], voice);
            block[BLOCK + out] = mix(block[BLOCK + out], voice);
        });
    }
}

// Leave either source unchanged on its own and add at unity gain through
// normal levels. Roll simultaneous peaks off smoothly before full scale.
fn mix(playback: f32, voice: f32) -> f32 {
    let sum = playback + voice;
    let knee = 0.875_f32.max(playback.abs()).max(voice.abs());
    let excess = sum.abs() - knee;
    if excess <= 0.0 {
        sum
    } else {
        let headroom = 1.0 - knee;
        (knee + headroom * excess / (headroom + excess)).copysign(sum)
    }
}

struct CursorPcm<'a> {
    packets: &'a [Arc<Sound>],
    base: u64,
    previous_end: Option<i64>,
}

impl<'a> CursorPcm<'a> {
    fn new(packets: &'a [Arc<Sound>], base: u64) -> Self {
        Self {
            packets,
            base,
            previous_end: None,
        }
    }

    fn read<const FRAME: usize>(
        &mut self,
        offset: i64,
        end: i64,
        mut put: impl FnMut(usize, [u8; FRAME]),
    ) {
        while let Some((sound, rest)) = self.packets.split_first() {
            let delta = i128::from(sound.pts) - i128::from(self.base);
            let measured = ((delta * i128::from(SAMPLE_RATE)
                + delta.signum() * i128::from(SECOND / 2))
                / i128::from(SECOND)) as i64;
            let start = self
                .previous_end
                .filter(|p| p.abs_diff(measured) <= AUDIO_JITTER_FRAMES as u64)
                .unwrap_or(measured);
            if start >= end {
                break;
            }
            let frames = sound.pcm.as_chunks::<FRAME>().0;
            let limit = start + frames.len() as i64;
            // A device reset may produce overlapping packets. Never mix the
            // same source into an output sample twice.
            let first = offset.max(start).max(self.previous_end.unwrap_or(start));
            for t in first..end.min(limit) {
                put((t - offset) as usize, frames[(t - start) as usize]);
            }
            if limit > end {
                break;
            }
            self.previous_end = Some(limit.max(self.previous_end.unwrap_or(limit)));
            self.packets = rest;
        }
    }
}

// Feed the encoder only as far as the next video timestamp requires. Its
// input clock leads the MP4 clock by lookahead and one block of priming.
struct AacStream<'a> {
    pcm: Pcm<'a>,
    encoder: AacEncoder,
    block: [f32; 2 * BLOCK],
    bytes: Vec<u8>,
    time: u64,
    end: u64,
}

impl<'a> AacStream<'a> {
    fn new(clip: &'a Clip, base: u64, end: u64) -> Result<Self> {
        const { assert!(ruaac::ENCODER_DELAY == BLOCK) }
        Ok(Self {
            pcm: Pcm::new(clip, base),
            encoder: AacEncoder::new(&EncoderOptions::new(SAMPLE_RATE, 2).bitrate(AUDIO_BITRATE))?,
            block: [0.0; 2 * BLOCK],
            bytes: Vec::new(),
            time: 0,
            end,
        })
    }

    fn write_until(&mut self, writer: &mut Mp4Writer<impl Write + Seek>, until: u64) -> Result<()> {
        while self.time < until {
            let offset = self.encoder.samples_in();
            if offset < self.end {
                self.pcm
                    .planar(offset as i64, self.end as i64, &mut self.block);
                if !self.encoder.encode(&self.block, &mut self.bytes)? {
                    continue;
                }
            } else {
                ensure!(
                    self.encoder.finish(&mut self.bytes)?,
                    "Incomplete audio encode"
                );
            }
            // The first emitted unit is all priming, even when the entire
            // clip fits in one block and the first unit comes from finish().
            if self.encoder.access_units() == 1 {
                continue;
            }
            let sample = Mp4Sample {
                start_time: self.time,
                duration: (self.end - self.time).min(BLOCK as u64) as u32,
                rendering_offset: 0,
                is_sync: true,
                bytes: std::mem::take(&mut self.bytes).into(),
            };
            writer.write_sample(2, &sample)?;
            self.time += u64::from(sample.duration);
            // Mp4Writer copies into its chunk buffer synchronously.
            self.bytes = sample.bytes.into();
        }
        if until == self.end {
            // Drain any trailing padding without extending the audio track.
            while self.encoder.finish(&mut self.bytes)? {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
