//! A replay owns compressed packets, never full GPU frames. Evict whole groups
//! so the first retained picture can be decoded without any earlier footage.
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use reclip_core::{MAX_SECONDS, MIN_SECONDS};

pub const SECOND: u64 = 10_000_000; // QPC ticks in 100 ns units
pub const SAMPLE_RATE: u32 = 48_000;
pub const PCM_FRAME: usize = 4; // interleaved stereo, signed 16-bit little endian
const FRAME_GAP: Duration = Duration::from_secs(3);
const KEY_SLACK: u64 = 3 * SECOND;
const VIDEO_BYTES: usize = 352 * 1024 * 1024;
const AUDIO_BYTES: usize = 25 * 1024 * 1024;

#[derive(Debug)]
pub struct Picture {
    pub pts: u64,
    pub duration: u64,
    pub key: bool,
    pub data: Vec<u8>,
}

impl Picture {
    pub fn parameters(&self) -> (&[u8], &[u8]) {
        let unit = |kind| {
            reclip_video::nal_units(&self.data)
                .find(|nal| nal[0] & 31 == kind)
                .unwrap_or_default()
        };
        (unit(7), unit(8))
    }
}

#[derive(Debug)]
pub struct Sound {
    pub pts: u64,
    pub pcm: Vec<u8>,
}

impl Sound {
    fn end(&self) -> u64 {
        self.pts
            .saturating_add((self.pcm.len() / PCM_FRAME) as u64 * SECOND / SAMPLE_RATE as u64)
    }
}

#[derive(Debug)]
pub struct Clip {
    pub width: u32,
    pub height: u32,
    pub pictures: Vec<Arc<Picture>>,
    pub sounds: Vec<Arc<Sound>>,
}

struct Group {
    start: u64,
    bytes: usize,
    pictures: Vec<Arc<Picture>>,
}

pub struct Replay {
    width: u32,
    height: u32,
    span: u64,
    received: Option<Instant>,
    groups: VecDeque<Group>,
    video_bytes: usize,
    video_count: usize,
    sounds: VecDeque<Arc<Sound>>,
    audio_bytes: usize,
}

impl Replay {
    pub fn new(seconds: u32) -> Self {
        Self {
            width: 0,
            height: 0,
            span: span(seconds),
            received: None,
            groups: VecDeque::new(),
            video_bytes: 0,
            video_count: 0,
            sounds: VecDeque::new(),
            audio_bytes: 0,
        }
    }

    pub fn resize(&mut self, seconds: u32) {
        self.span = span(seconds);
        self.prune();
    }

    pub fn start(&mut self, width: u32, height: u32) {
        // A new encoder may have different parameter sets, even at the same size.
        self.received = None;
        self.groups.clear();
        self.video_bytes = 0;
        self.video_count = 0;
        self.width = width;
        self.height = height;
        self.sounds.clear();
        self.audio_bytes = 0;
    }

    pub fn push_picture(&mut self, picture: Picture) {
        if self.width == 0
            || self.height == 0
            || picture.data.is_empty()
            || picture.data.len() > VIDEO_BYTES
            || self.last().is_some_and(|last| last.pts >= picture.pts)
        {
            return;
        }
        // One MP4 track has one decoder configuration. An MFT may change
        // SPS/PPS without changing resolution. Restart at that IDR and never
        // turn a long capture interruption into a frozen frame with live audio.
        let gap = self
            .last()
            .is_some_and(|last| picture.pts - last.pts > FRAME_GAP.as_secs() * SECOND);
        let changed = picture.key
            && self
                .groups
                .back()
                .is_some_and(|group| picture.parameters() != group.pictures[0].parameters());
        if gap || changed || self.stale() {
            self.start(self.width, self.height);
        }
        if picture.key {
            self.groups.push_back(Group {
                start: picture.pts,
                bytes: 0,
                pictures: Vec::with_capacity(64),
            });
        }
        // Skip deltas at startup and after an unusually large or long GOP.
        if let Some(group) = self.groups.back_mut() {
            self.received = Some(Instant::now());
            self.video_count += 1;
            self.video_bytes += picture.data.len();
            group.bytes += picture.data.len();
            group.pictures.push(Arc::new(picture));
            self.prune();
        }
    }

    pub fn push_sound(&mut self, sound: Sound) {
        if self.stale()
            || sound.pcm.is_empty()
            || sound.pcm.len() > AUDIO_BYTES
            || !sound.pcm.len().is_multiple_of(PCM_FRAME)
            || self.sounds.back().is_some_and(|last| last.pts >= sound.pts)
        {
            return;
        }
        self.audio_bytes += sound.pcm.len();
        self.sounds.push_back(Arc::new(sound));
        self.prune_audio();
    }

    fn last(&self) -> Option<&Picture> {
        self.groups.back()?.pictures.last().map(AsRef::as_ref)
    }

    fn end(&self) -> u64 {
        self.last()
            .map_or(0, |p| p.pts.saturating_add(p.duration.clamp(1, SECOND)))
    }

    fn prune(&mut self) {
        let cutoff = self.end().saturating_sub(self.span);
        // Retain the closest IDR at or before the requested in-point. Put
        // hard bounds on both payload and bookkeeping for broken encoders.
        while self.groups.get(1).is_some_and(|next| next.start <= cutoff)
            || self
                .groups
                .front()
                .is_some_and(|g| cutoff.saturating_sub(g.start) > KEY_SLACK)
            || self.video_bytes > VIDEO_BYTES
            || self.video_count > 16_000
        {
            let Some(group) = self.groups.pop_front() else {
                break;
            };
            self.video_bytes -= group.bytes;
            self.video_count -= group.pictures.len();
        }
        self.prune_audio();
    }

    fn prune_audio(&mut self) {
        let newest = self.sounds.back().map_or(0, |a| a.pts);
        let cutoff = newest
            .saturating_sub(self.span + KEY_SLACK)
            .max(self.groups.front().map_or(0, |g| g.start));
        while self.sounds.front().is_some_and(|a| a.end() <= cutoff)
            || self.audio_bytes > AUDIO_BYTES
            || self.sounds.len() > 64_000
        {
            let Some(sound) = self.sounds.pop_front() else {
                break;
            };
            self.audio_bytes -= sound.pcm.len();
        }
    }

    pub fn stale(&self) -> bool {
        self.received.is_some_and(|last| last.elapsed() > FRAME_GAP)
    }

    pub fn buffered_ms(&self) -> u64 {
        if self.stale() {
            return 0;
        }
        let Some(group) = self.groups.front() else {
            return 0;
        };
        self.end().saturating_sub(group.start).min(self.span) / 10_000
    }

    // F8 only copies Arc handles. MP4 writing & AAC encoding run with no replay lock.
    pub fn snapshot(&self) -> Option<Clip> {
        if self.stale() {
            return None;
        }
        let start = self.groups.front()?.start;
        let end = self.end();
        let mut pictures = Vec::with_capacity(self.video_count);
        for group in &self.groups {
            pictures.extend(group.pictures.iter().cloned());
        }
        let sounds = self
            .sounds
            .iter()
            .filter(|a| a.pts < end && a.end() > start)
            .cloned()
            .collect();
        Some(Clip {
            width: self.width,
            height: self.height,
            pictures,
            sounds,
        })
    }
}

fn span(seconds: u32) -> u64 {
    u64::from(seconds.clamp(MIN_SECONDS, MAX_SECONDS)) * SECOND
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(n: u64, key: bool) -> Picture {
        Picture {
            pts: n * SECOND / 10,
            duration: SECOND / 10,
            key,
            data: vec![1; 16],
        }
    }

    #[test]
    fn warm_up_then_roll_past_keyframes_and_resize_live() {
        let mut replay = Replay::new(30);
        replay.start(1280, 720);
        replay.push_picture(frame(0, false));
        assert!(replay.snapshot().is_none());
        for n in 1..=359 {
            replay.push_picture(frame(n, n % 10 == 0));
        }
        let first = replay.snapshot().unwrap();
        assert_eq!(replay.buffered_ms(), 30_000);
        assert_eq!(first.pictures.len(), 300);
        assert_eq!(first.pictures[0].pts, 6 * SECOND);
        replay.push_picture(frame(360, true));
        replay.resize(1);
        let second = replay.snapshot().unwrap();
        assert!(second.pictures[0].key);
        assert_eq!(second.pictures.len(), 201);
        assert!(Arc::ptr_eq(&first.pictures[100], &second.pictures[0]));
        replay.resize(u32::MAX);
        assert_eq!(replay.buffered_ms(), 20_100);
        for n in 361..=1599 {
            replay.push_picture(frame(n, n % 10 == 0));
        }
        assert_eq!(replay.buffered_ms(), 120_000);
        assert_eq!(replay.video_bytes, 1200 * 16);
        assert_eq!(first.pictures.len(), 300);
        replay.start(640, 360);
        assert!(replay.snapshot().is_none());
        assert_eq!(first.pictures[0].pts, 6 * SECOND);
    }

    #[test]
    fn lost_keyframes_and_non_monotonic_times_never_create_invalid_snapshots() {
        let mut replay = Replay::new(20);
        replay.start(1280, 720);
        replay.push_picture(frame(50, true));
        replay.push_picture(frame(49, false));
        replay.push_picture(frame(50, true));
        assert_eq!(replay.video_count, 1);
        replay.push_picture(frame(300, false));
        assert!(replay.snapshot().is_none());
        replay.push_picture(frame(301, true));
        assert_eq!(replay.snapshot().unwrap().pictures.len(), 1);
    }

    #[test]
    fn retains_only_overlapping_pcm_including_a_straddling_packet() {
        let mut replay = Replay::new(20);
        replay.start(800, 600);
        for pts in [0, SECOND - 1000, SECOND, 2 * SECOND] {
            replay.push_sound(Sound {
                pts,
                pcm: vec![0; 480 * 4],
            });
        }
        replay.push_picture(frame(10, true));
        let snap = replay.snapshot().unwrap();
        assert_eq!(snap.sounds.len(), 2);
        assert_eq!(snap.sounds[0].pts, SECOND - 1000);
    }

    #[test]
    fn no_stale_saves_or_pcm_across_a_capture_gap() {
        let mut replay = Replay::new(30);
        replay.start(640, 360);
        replay.push_picture(frame(0, true));
        replay.received = Some(Instant::now() - Duration::from_secs(4));
        assert!(replay.snapshot().is_none());
        assert_eq!(replay.buffered_ms(), 0);
        replay.push_sound(Sound {
            pts: 2 * SECOND,
            pcm: vec![1; 480 * 4],
        });
        assert_eq!(replay.audio_bytes, 0);
        replay.push_picture(frame(40, false));
        assert!(replay.snapshot().is_none());
        replay.push_picture(frame(41, true));
        assert_eq!(replay.buffered_ms(), 100);
        replay.push_picture(frame(99, true));
        assert_eq!(replay.snapshot().unwrap().pictures.len(), 1);
    }

    #[test]
    fn restart_only_when_h264_parameters_change() {
        let mut replay = Replay::new(20);
        replay.start(1280, 720);
        for (n, profile) in [77, 77, 100].into_iter().enumerate() {
            let mut p = frame(n as u64 * 10, true);
            p.data = vec![0, 0, 1, 7, profile, 1, 1, 0, 0, 1, 8, 2, 0, 0, 1, 5, 6];
            replay.push_picture(p);
            assert_eq!(
                replay.snapshot().unwrap().pictures.len(),
                if n == 1 { 2 } else { 1 }
            );
        }
    }
}
