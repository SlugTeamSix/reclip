//! Package compressed video directly when the encoder honors the keyframe
//! interval. AAC encoding and any exceptional long-GOP trim run only on save.
use std::{
    collections::VecDeque,
    fs,
    io::{BufWriter, Seek, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::mic_filter::MicFilter;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Local};
use mp4::{AacConfig, AvcConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig};
use reclip_core::{RecordingMix, library::catalog::Recording};
use reclip_video::nal_units;

pub mod fragments;
pub mod live;
mod split;
use ruaac::{AacEncoder, EncoderOptions};

use crate::replay::{
    AUDIO_JITTER_FRAMES, AppId, AppTrack, Clip, MIC_FRAME, PCM_FRAME, Picture, SAMPLE_RATE, SECOND,
    Sound,
};

const BLOCK: usize = 1024;

/// Where finished samples go: a replay's MP4, or a recording that is running.
pub trait Samples {
    fn add(&mut self, track: &TrackConfig) -> Result<()>;
    fn put(&mut self, track: u32, sample: &Mp4Sample) -> Result<()>;
}

impl<W: Write + Seek> Samples for Mp4Writer<W> {
    fn add(&mut self, track: &TrackConfig) -> Result<()> {
        Ok(self.add_track(track)?)
    }

    fn put(&mut self, track: u32, sample: &Mp4Sample) -> Result<()> {
        Ok(self.write_sample(track, sample)?)
    }
}

// Recording checks are always excluded from automatic cleanup.
#[cfg(any(test, windows))]
pub fn save_with_mix(
    clip: Clip,
    folder: &Path,
    game: &str,
    when: DateTime<Local>,
    mix: RecordingMix,
) -> Result<PathBuf> {
    save_recording(clip, folder, game, when, mix).map(|saved| saved.path)
}

pub struct Saved {
    pub path: PathBuf,
    pub recording: std::io::Result<Recording>,
    pub duration_ms: u64,
}

pub fn save_recording(
    clip: Clip,
    folder: &Path,
    game: &str,
    when: DateTime<Local>,
    mix: RecordingMix,
) -> Result<Saved> {
    let mix = mix.clamped();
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
    // Separate tracks are optional. Encode the selected interval only,
    // independently of any extra frames needed by the long-GOP decoder.
    // One source alone needs no extra track.
    let sources = [
        mix.game_level != 0 && !clip.sounds.is_empty(),
        mix.mic_level != 0 && !clip.mic.is_empty(),
        clip.apps.iter().any(audible),
    ];
    let separate = mix.separate_tracks && sources.iter().filter(|&&used| used).count() > 1;
    let duration_ms = {
        let mut stream = BufWriter::with_capacity(256 * 1024, output.as_file_mut());
        let duration = mux_with_mix(&clip, &mut stream, (!separate).then_some(mix))?;
        stream.flush()?;
        duration
    };
    let audio = if separate {
        let mut audio = tempfile::tempfile().context("Can't stage the audio tracks")?;
        let mut stream = BufWriter::with_capacity(64 * 1024, &mut audio);
        split_tracks(&clip, &mut stream, mix)?;
        stream.flush()?;
        drop(stream);
        Some(audio)
    } else {
        None
    };
    // The temporary MP4 now owns all the data the renderer needs. Let
    // the replay evict its old packets even during a slow precise trim.
    let trim_lead_ms = clip.trim_lead_ms;
    let last_duration = clip.pictures.last().context("Empty replay")?.duration;
    drop(clip);
    // Bind ownership to the staged handle. If the filesystem cannot provide
    // file IDs, still publish the clip and leave it out of automatic cleanup.
    let (file, mut output) = if let Some(scratch) = &scratch {
        // Close the muxer file handle before asking Windows to open it.
        let original = output.into_temp_path();
        let period = last_duration.clamp(1, SECOND);
        let fps = ((SECOND + period / 2) / period).clamp(1, 120) as u32;
        let trimmed = reclip_media::trim_replay(&original, scratch.path(), trim_lead_ms, fps)
            .context("Could not trim the replay from its preceding keyframe")?;
        let file = fs::File::options().read(true).write(true).open(&trimmed)?;
        (file, trimmed)
    } else {
        output.into_parts()
    };
    finish_file(&file, audio)?;
    let recording = Recording::staged(file, &output);

    let base = clip_name(game, when);
    for index in 0..1000 {
        let path = folder.join(numbered(&base, index, "mp4"));
        match output.persist_noclobber(&path) {
            Ok(()) => {
                return Ok(Saved {
                    path,
                    recording,
                    duration_ms,
                });
            }
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => output = e.path,
            Err(e) => return Err(e.error).context("Cannot publish the clip"),
        }
    }
    bail!("Too many clips with this filename")
}

/// Prefixing with a date also avoids reserved DOS names (CON, AUX, etc).
pub fn clip_name(game: &str, when: DateTime<Local>) -> String {
    let title: String = game
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .take(64)
        .collect();
    let name = format!(
        "{} {}",
        when.format("%Y-%m-%d %H-%M-%S"),
        title.trim_matches([' ', '.'])
    );
    name.trim_end().to_owned()
}

pub fn numbered(base: &str, index: u32, extension: &str) -> String {
    match index {
        0 => format!("{base}.{extension}"),
        _ => format!("{base} ({index}).{extension}"),
    }
}

fn finish_file(file: &fs::File, audio: Option<fs::File>) -> Result<()> {
    if let Some(mut audio) = audio {
        split::attach(&mut file.try_clone()?, &mut audio)
            .context("Could not attach the separate audio tracks")?;
    }
    file.sync_all().context("Could not flush the video to disk")
}

pub fn video_track(first: &Picture, width: u32, height: u32) -> Result<TrackConfig> {
    ensure!(first.key, "Replay did not start with a keyframe");
    let (sps, pps) = first.parameters();
    ensure!(
        (4..=65535).contains(&sps.len()) && (2..=65535).contains(&pps.len()),
        "The encoder did not supply valid H.264 parameters"
    );
    let mut track = TrackConfig::from(AvcConfig {
        width: width.try_into()?,
        height: height.try_into()?,
        seq_param_set: sps.to_vec(),
        pic_param_set: pps.to_vec(),
    });
    track.timescale = SAMPLE_RATE;
    Ok(track)
}

pub fn avc_sample(
    picture: &Picture,
    time: u64,
    next: u64,
    mut bytes: Vec<u8>,
) -> Result<Mp4Sample> {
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
pub fn samples(delta: u64) -> u64 {
    (delta * u64::from(SAMPLE_RATE) + SECOND / 2) / SECOND
}

fn audible(app: &AppTrack) -> bool {
    app.level != 0 && !app.sounds.is_empty()
}

/// Without a mix, write the video alone and leave the audio for later.
fn mux_with_mix(
    clip: &Clip,
    stream: &mut (impl Write + Seek),
    mix: Option<RecordingMix>,
) -> Result<u64> {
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
    let mut writer = Mp4Writer::write_start(stream, &mp4_config()?)?;
    writer.add_track(&video_track(first, clip.width, clip.height)?)?;
    let audio = mix.filter(|mix| {
        (mix.game_level > 0 && !clip.sounds.is_empty())
            || (mix.mic_level > 0 && !clip.mic.is_empty())
            || clip.apps.iter().any(audible)
    });
    let mut audio = audio
        .map(|mix| AudioWriter::new(&mut writer, clip, first.pts, end, mix, false))
        .transpose()?;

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
        video = sample.bytes.into();
        if let Some(audio) = &mut audio {
            audio.write_until(&mut writer, next)?;
        }
        time = next;
    }
    drop((audio, video));
    writer.write_end()?;
    // Use the actual video span, including any keyframe alignment but
    // excluding extra history that the precise trim will discard.
    Ok((span + 5_000) / 10_000 - clip.trim_lead_ms)
}

fn mp4_config() -> Result<Mp4Config> {
    Ok(Mp4Config {
        major_brand: "isom".parse()?,
        minor_version: 512,
        compatible_brands: vec![
            "isom".parse()?,
            "iso2".parse()?,
            "avc1".parse()?,
            "mp41".parse()?,
        ],
        timescale: SAMPLE_RATE,
    })
}

fn split_tracks(clip: &Clip, stream: &mut (impl Write + Seek), mix: RecordingMix) -> Result<()> {
    let base = clip.pictures.first().context("Missing start")?.pts + clip.trim_lead_ms * 10_000;
    let last = clip.pictures.last().context("Missing end")?;
    let end = samples(
        last.pts
            .saturating_add(last.duration.clamp(1, SECOND))
            .saturating_sub(base),
    )
    .max(1);
    let mut writer = Mp4Writer::write_start(stream, &mp4_config()?)?;
    let mut audio = AudioWriter::new(&mut writer, clip, base, end, mix, true)?;
    audio.write_until(&mut writer, end)?;
    drop(audio);
    writer.write_end()?;
    Ok(())
}

// WASAPI endpoints can start, pause and drift independently. Each cursor maps
// its own packets onto the same video clock, using just one AAC block of PCM.
struct Pcm {
    playback: CursorPcm<PCM_FRAME>,
    mic: CursorPcm<MIC_FRAME>,
    apps: Vec<AppPcm>,
    filter: MicFilter,
    game_gain: f32,
    mic_gain: f32,
}

struct AppPcm {
    /// A finished replay no longer needs to tell its apps apart.
    id: Option<AppId>,
    cursor: CursorPcm<PCM_FRAME>,
    gain: f32,
}

/// One AAC block from each source. Stereo blocks hold left, then right.
struct Block {
    game: [f32; 2 * BLOCK],
    apps: [f32; 2 * BLOCK],
    mic: [f32; BLOCK],
}

impl Default for Block {
    fn default() -> Self {
        Self {
            game: [0.; 2 * BLOCK],
            apps: [0.; 2 * BLOCK],
            mic: [0.; BLOCK],
        }
    }
}

impl Pcm {
    fn new(clip: &Clip, base: u64, opt: RecordingMix) -> Self {
        Self {
            playback: CursorPcm::new(&clip.sounds, base),
            mic: CursorPcm::new(&clip.mic, base),
            apps: clip
                .apps
                .iter()
                .filter(|app| audible(app))
                .map(|app| {
                    let level = app.level.min(RecordingMix::MAX_LEVEL);
                    AppPcm {
                        id: None,
                        cursor: CursorPcm::new(&app.sounds, base),
                        gain: f32::from(level) / 100.,
                    }
                })
                .collect(),
            filter: MicFilter::new(opt.suppression, opt.gate_db),
            game_gain: f32::from(opt.game_level) / 100.,
            mic_gain: f32::from(opt.mic_level) / 100.,
        }
    }

    fn read(&mut self, offset: i64, clip_end: i64, block: &mut Block) {
        let Block {
            game: stereo,
            apps,
            mic: mono,
        } = block;
        stereo.fill(0.);
        apps.fill(0.);
        mono.fill(0.);
        let end = (offset + BLOCK as i64).min(clip_end);
        if self.game_gain != 0. {
            self.playback.read(offset, end, |out, [l, h, r, s]| {
                stereo[out] = gain([l, h], self.game_gain);
                stereo[BLOCK + out] = gain([r, s], self.game_gain);
            });
        }
        for app in &mut self.apps {
            app.cursor.read(offset, end, |out, [l, h, r, s]| {
                apps[out] = mix(apps[out], gain([l, h], app.gain));
                apps[BLOCK + out] = mix(apps[BLOCK + out], gain([r, s], app.gain));
            });
        }
        if self.mic_gain != 0. && !self.mic.packets.is_empty() {
            self.mic.read(offset, end, |out, bytes| {
                mono[out] = f32::from(i16::from_le_bytes(bytes)) / 32768.;
            });
            let used = &mut mono[..(end - offset) as usize];
            self.filter.process(used);
            if self.mic_gain != 1. {
                for sample in used {
                    *sample = (*sample * self.mic_gain).clamp(-1., 1.);
                }
            }
        }
    }
}

fn gain(bytes: [u8; 2], gain: f32) -> f32 {
    (f32::from(i16::from_le_bytes(bytes)) * (gain / 32768.)).clamp(-1., 1.)
}

fn add_apps(stereo: &mut [f32; BLOCK * 2], apps: &[f32; BLOCK * 2]) {
    for (sample, &app) in stereo.iter_mut().zip(apps) {
        *sample = mix(*sample, app);
    }
}

fn add_voice(stereo: &mut [f32; BLOCK * 2], mono: &[f32; BLOCK]) {
    for (i, &voice) in mono.iter().enumerate() {
        stereo[i] = mix(stereo[i], voice);
        stereo[BLOCK + i] = mix(stereo[BLOCK + i], voice);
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

struct CursorPcm<const FRAME: usize> {
    packets: VecDeque<Arc<Sound>>,
    base: u64,
    previous_end: Option<i64>,
}

impl<const FRAME: usize> CursorPcm<FRAME> {
    fn new(packets: &[Arc<Sound>], base: u64) -> Self {
        Self {
            packets: packets.iter().cloned().collect(),
            base,
            previous_end: None,
        }
    }

    fn read(&mut self, offset: i64, end: i64, mut put: impl FnMut(usize, [u8; FRAME])) {
        while let Some(sound) = self.packets.front() {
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
            self.packets.pop_front();
        }
    }
}

// Encode only on a save. The optional isolated tracks share these PCM
// blocks and a single pass of the mic filter with the ready-to-play mix.
struct AudioWriter {
    pcm: Pcm,
    main: AacStream,
    isolated: Option<Box<Isolated>>,
    block: Box<Block>,
    end: u64,
    has_voice: bool,
}

/// Fixed positions let the editor tell the stems apart. A recording with apps
/// always has a game and a mic track, even if one of them stayed silent.
struct Isolated {
    game: AacStream,
    mic: AacStream,
    apps: Option<AacStream>,
}

impl AudioWriter {
    fn new(
        writer: &mut impl Samples,
        clip: &Clip,
        base: u64,
        end: u64,
        mix: RecordingMix,
        split: bool,
    ) -> Result<Self> {
        let pcm = Pcm::new(clip, base, mix);
        let apps = split && !pcm.apps.is_empty();
        let has_voice = mix.mic_level != 0 && !clip.mic.is_empty();
        let first = if split { 1 } else { 2 };
        Self::open(writer, pcm, end, first, split, apps, has_voice)
    }

    fn open(
        writer: &mut impl Samples,
        pcm: Pcm,
        end: u64,
        first: u32,
        split: bool,
        apps: bool,
        has_voice: bool,
    ) -> Result<Self> {
        let formats = reclip_media::SPLIT_TRACKS;
        let main = AacStream::add(writer, first, formats[0])?;
        let isolated = if split {
            Some(Box::new(Isolated {
                game: AacStream::add(writer, first + 1, formats[1])?,
                mic: AacStream::add(writer, first + 2, formats[2])?,
                apps: apps
                    .then(|| AacStream::add(writer, first + 3, formats[3]))
                    .transpose()?,
            }))
        } else {
            None
        };
        Ok(Self {
            main,
            isolated,
            pcm,
            block: Box::default(),
            end,
            has_voice,
        })
    }

    fn write_block(&mut self, writer: &mut impl Samples) -> Result<()> {
        let offset = self.main.encoder.samples_in();
        let block = &mut *self.block;
        self.pcm.read(offset as i64, self.end as i64, block);
        if let Some(stems) = self.isolated.as_mut() {
            stems.game.encode(&block.game, writer, self.end)?;
            stems.mic.encode(&block.mic, writer, self.end)?;
            if let Some(apps) = &mut stems.apps {
                apps.encode(&block.apps, writer, self.end)?;
            }
        }
        if !self.pcm.apps.is_empty() {
            add_apps(&mut block.game, &block.apps);
        }
        if self.has_voice {
            add_voice(&mut block.game, &block.mic);
        }
        self.main.encode(&block.game, writer, self.end)
    }

    fn write_until(&mut self, writer: &mut impl Samples, until: u64) -> Result<()> {
        while self.main.time < until && self.main.encoder.samples_in() < self.end {
            self.write_block(writer)?;
        }
        if until == self.end {
            self.main.finish(writer, self.end)?;
            if let Some(stems) = self.isolated.as_mut() {
                stems.game.finish(writer, self.end)?;
                stems.mic.finish(writer, self.end)?;
                if let Some(apps) = &mut stems.apps {
                    apps.finish(writer, self.end)?;
                }
            }
        }
        Ok(())
    }
}

struct AacStream {
    track: u32,
    encoder: AacEncoder,
    bytes: Vec<u8>,
    time: u64,
}

impl AacStream {
    fn add(writer: &mut impl Samples, id: u32, (channels, bitrate): (u32, u32)) -> Result<Self> {
        const { assert!(ruaac::ENCODER_DELAY == BLOCK) }
        let mono = channels == 1;
        let mut config = TrackConfig::from(AacConfig {
            bitrate,
            chan_conf: if mono {
                mp4::ChannelConfig::Mono
            } else {
                mp4::ChannelConfig::Stereo
            },
            ..Default::default()
        });
        config.timescale = SAMPLE_RATE;
        writer.add(&config)?;
        Ok(Self {
            track: id,
            time: 0,
            bytes: Vec::new(),
            encoder: AacEncoder::new(
                &EncoderOptions::new(SAMPLE_RATE, if mono { 1 } else { 2 }).bitrate(bitrate),
            )?,
        })
    }

    fn encode(&mut self, pcm: &[f32], writer: &mut impl Samples, end: u64) -> Result<()> {
        if self.encoder.encode(pcm, &mut self.bytes)? {
            self.packet(writer, end)?;
        }
        Ok(())
    }

    fn finish(&mut self, writer: &mut impl Samples, end: u64) -> Result<()> {
        while self.encoder.finish(&mut self.bytes)? {
            self.packet(writer, end)?;
        }
        ensure!(self.time == end, "Incomplete audio encode");
        Ok(())
    }

    fn packet(&mut self, writer: &mut impl Samples, end: u64) -> Result<()> {
        // The first access unit is priming even when it comes from finish().
        if self.encoder.access_units() == 1 || self.time >= end {
            return Ok(());
        }
        let sample = Mp4Sample {
            start_time: self.time,
            duration: (end - self.time).min(BLOCK as u64) as u32,
            rendering_offset: 0,
            is_sync: true,
            bytes: std::mem::take(&mut self.bytes).into(),
        };
        writer.put(self.track, &sample)?;
        self.time += u64::from(sample.duration);
        self.bytes = sample.bytes.into();
        Ok(())
    }
}

// This short diagnostic is the only caller that needs to distinguish a
// device delivering silence from a gate removing the whole mic signal.
#[cfg(any(test, windows))]
pub fn voice_after_filter(clip: &Clip, mix: RecordingMix) -> bool {
    let (Some(first), Some(last)) = (clip.pictures.first(), clip.pictures.last()) else {
        return false;
    };
    let base = first.pts.saturating_add(clip.trim_lead_ms * 10_000);
    let span = last
        .pts
        .saturating_add(last.duration.clamp(1, SECOND))
        .saturating_sub(base);
    let end = samples(span.min(125 * SECOND)) as i64;
    let mut pcm = Pcm::new(
        clip,
        base,
        RecordingMix {
            game_level: 0,
            ..mix
        },
    );
    let mut block = Box::<Block>::default();
    (0..end).step_by(BLOCK).any(|offset| {
        pcm.read(offset, end, &mut block);
        block.mic.iter().any(|x| x.abs() > 0.001)
    })
}

#[cfg(test)]
mod tests;
