//! Package the compressed video without another lossy encode. Raw 48 kHz
//! loopback audio is only converted to AAC for clips the player actually saves.
use std::{
    fs,
    io::{BufWriter, Seek, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Local};
use mp4::{AacConfig, AvcConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig};
use reclip_video::nal_units;
use ruaac::{AacEncoder, EncoderOptions};

use crate::replay::{Clip, PCM_FRAME, Picture, SAMPLE_RATE, SECOND};

const AUDIO_BITRATE: u32 = 160_000;
const BLOCK: usize = 1024;

pub fn save(clip: &Clip, folder: &Path, game: &str, when: DateTime<Local>) -> Result<PathBuf> {
    fs::create_dir_all(folder).context("Cannot create the clips folder")?;
    let mut output = tempfile::Builder::new()
        .prefix(".reclip-")
        .suffix(".part")
        .tempfile_in(folder)
        .context("Cannot write to the clips folder")?;
    {
        let mut stream = BufWriter::with_capacity(256 * 1024, output.as_file_mut());
        mux(clip, &mut stream)?;
        stream.flush()?;
    }
    output
        .as_file()
        .sync_all()
        .context("Could not flush the video to disk")?;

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
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => output = e.file,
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

fn avc_sample(picture: &Picture, time: u64, next: u64) -> Result<Mp4Sample> {
    // MP4 carries length-prefixed AVC samples and stores the parameter sets
    // once in avcC. Keep SEI and all picture slices, including multi-slice IDRs.
    let mut bytes = Vec::with_capacity(picture.data.len() + 16);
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
        span <= 125 * SECOND,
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
    let mut audio = if !clip.sounds.is_empty() {
        let mut track = TrackConfig::from(AacConfig {
            bitrate: AUDIO_BITRATE,
            ..Default::default()
        });
        track.timescale = SAMPLE_RATE;
        writer.add_track(&track)?;
        encode_audio(clip, first.pts, end)?.into_iter().peekable()
    } else {
        Vec::new().into_iter().peekable()
    };

    let mut time = 0;
    for (index, picture) in clip.pictures.iter().enumerate() {
        let next = clip
            .pictures
            .get(index + 1)
            .map_or(end, |p| samples(p.pts.saturating_sub(first.pts)));
        ensure!(next > time, "Invalid video timestamps");
        writer.write_sample(1, &avc_sample(picture, time, next)?)?;
        while audio.peek().is_some_and(|sample| sample.start_time < next) {
            writer.write_sample(2, &audio.next().unwrap())?;
        }
        time = next;
    }
    writer.write_end()?;
    Ok(())
}

// A silent game may produce no packets for seconds. Map each packet onto the
// video's QPC timeline, smoothing clock jitter smaller than two milliseconds.
// A cursor over borrowed slices keeps extra PCM memory constant at one AAC frame.
struct Pcm<'a> {
    parts: Vec<(i64, &'a [u8])>,
    cursor: usize,
}

impl<'a> Pcm<'a> {
    fn new(clip: &'a Clip, base: u64) -> Self {
        let mut parts = Vec::with_capacity(clip.sounds.len());
        let mut position: Option<i64> = None;
        for sound in &clip.sounds {
            let delta = i128::from(sound.pts) - i128::from(base);
            let measured = (delta * i128::from(SAMPLE_RATE) / i128::from(SECOND)) as i64;
            let start = position
                .filter(|p| p.abs_diff(measured) <= 96)
                .unwrap_or(measured);
            let frames = (sound.pcm.len() / PCM_FRAME) as i64;
            position = Some(start + frames);
            parts.push((start, sound.pcm.as_slice()));
        }
        Self { parts, cursor: 0 }
    }

    fn planar(&mut self, offset: i64, block: &mut [f32; 2 * BLOCK]) {
        block.fill(0.0);
        let end = offset + BLOCK as i64;
        while let Some(&(start, bytes)) = self.parts.get(self.cursor) {
            if start >= end {
                break;
            }
            let limit = start + (bytes.len() / PCM_FRAME) as i64;
            for t in offset.max(start)..end.min(limit) {
                let i = (t - start) as usize * PCM_FRAME;
                let out = (t - offset) as usize;
                block[out] = i16::from_le_bytes([bytes[i], bytes[i + 1]]) as f32 / 32768.0;
                block[BLOCK + out] =
                    i16::from_le_bytes([bytes[i + 2], bytes[i + 3]]) as f32 / 32768.0;
            }
            if limit > end {
                break;
            }
            self.cursor += 1;
        }
    }
}

fn encode_audio(clip: &Clip, base: u64, end: u64) -> Result<Vec<Mp4Sample>> {
    const {
        assert!(ruaac::ENCODER_DELAY == BLOCK);
    }
    let mut encoder = AacEncoder::new(&EncoderOptions::new(SAMPLE_RATE, 2).bitrate(AUDIO_BITRATE))?;
    let mut pcm = Pcm::new(clip, base);
    let mut block = [0.0f32; 2 * BLOCK];
    let mut bytes = Vec::new();
    let mut output = Vec::with_capacity((end as usize).div_ceil(BLOCK));
    let mut priming = true;
    let mut append = |unit: &[u8]| {
        // The first raw access unit is entirely encoder delay. Align the
        // remaining units with video time zero, including a short final unit.
        if priming {
            priming = false;
            return;
        }
        let time = (output.len() * BLOCK) as u64;
        if time < end {
            output.push(Mp4Sample {
                start_time: time,
                duration: (end - time).min(BLOCK as u64) as u32,
                rendering_offset: 0,
                is_sync: true,
                bytes: unit.to_vec().into(),
            });
        }
    };
    for offset in (0..end).step_by(BLOCK) {
        pcm.planar(offset as i64, &mut block);
        if encoder.encode(&block, &mut bytes)? {
            append(&bytes);
        }
    }
    while encoder.finish(&mut bytes)? {
        append(&bytes);
    }
    ensure!(
        output.len() == (end as usize).div_ceil(BLOCK),
        "Incomplete audio encode"
    );
    Ok(output)
}

#[cfg(test)]
mod tests;
