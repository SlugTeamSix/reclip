//! A replay owns compressed packets, never full GPU frames. Evict whole groups
//! so the first retained picture can be decoded without any earlier footage.
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use reclip_core::{MAX_SECONDS, MIN_SECONDS};
pub use reclip_core::{MIC_FRAME, PCM_FRAME, SAMPLE_RATE};

pub const SECOND: u64 = 10_000_000; // QPC ticks in 100 ns units
pub const AUDIO_JITTER_FRAMES: usize = SAMPLE_RATE as usize / 500; // 2 ms
const FRAME_GAP: Duration = Duration::from_secs(3);
// Short keyframe alignment is cheap to keep in the finished recording.
// A sparse source with a frame-count GOP can take much longer to produce
// the next IDR. Bound that decode-only history separately from the audio.
const KEY_SLACK: u64 = 3 * SECOND;
// A fractional frame period can put the exact IDR one QPC tick beyond
// the cutoff. A single MP4 timestamp tick is below audio/video precision.
const TRACK_TICK: u64 = SECOND / SAMPLE_RATE as u64;
pub const MAX_DECODE_LEAD: u64 = 60 * SECOND;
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

// Keep sources separate until a save. They arrive on independent device clocks,
// and muting the microphone must never erase game audio or buffered video.
#[derive(Default)]
struct AudioBuffer<const FRAME: usize> {
    packets: VecDeque<Arc<Sound>>,
    bytes: usize,
}

impl<const FRAME: usize> AudioBuffer<FRAME> {
    const LIMIT: usize = AUDIO_BYTES / PCM_FRAME * FRAME;

    fn push(&mut self, sound: Sound) {
        if sound.pcm.is_empty()
            || sound.pcm.capacity() > Self::LIMIT
            || !sound.pcm.len().is_multiple_of(FRAME)
            || self
                .packets
                .back()
                .is_some_and(|last| last.pts >= sound.pts)
        {
            return;
        }
        self.bytes += sound.pcm.capacity();
        self.packets.push_back(Arc::new(sound));
    }

    fn end(sound: &Sound) -> u64 {
        sound
            .pts
            .saturating_add((sound.pcm.len() / FRAME) as u64 * SECOND / u64::from(SAMPLE_RATE))
    }

    fn prune(&mut self, earliest: u64, history: u64) {
        let newest = self.packets.back().map_or(0, |a| a.pts);
        let cutoff = newest.saturating_sub(history + KEY_SLACK).max(earliest);
        while self.packets.front().is_some_and(|a| Self::end(a) <= cutoff)
            || self.bytes > Self::LIMIT
            || self.packets.len() > 64_000
        {
            let Some(sound) = self.packets.pop_front() else {
                break;
            };
            self.bytes -= sound.pcm.capacity();
        }
    }

    fn snapshot(&self, start: u64, end: u64) -> Vec<Arc<Sound>> {
        self.packets
            .iter()
            .filter(|a| a.pts < end && Self::end(a) > start)
            .cloned()
            .collect()
    }
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub struct Clip {
    /// When the preceding keyframe is unusually far away, decode from it
    /// but remove the excess from the saved file on the writer thread.
    pub trim_lead_ms: u64,
    pub width: u32,
    pub height: u32,
    pub pictures: Vec<Arc<Picture>>,
    pub sounds: Vec<Arc<Sound>>,
    pub mic: Vec<Arc<Sound>>,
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
    // An older IDR may still be needed to decode the visible interval.
    // Expanding the replay cannot make that discarded history public again.
    earliest: u64,
    received: Option<Instant>,
    groups: VecDeque<Group>,
    video_bytes: usize,
    video_count: usize,
    playback: AudioBuffer<PCM_FRAME>,
    mic: AudioBuffer<MIC_FRAME>,
    // Footage from before an interruption. It stays savable until the first
    // new keyframe, then waits here for its owner to free it off this thread.
    kept: Option<Box<Replay>>,
    replaced: Option<Box<Replay>>,
}

impl Replay {
    pub fn new(seconds: u32) -> Self {
        Self::empty(span(seconds))
    }

    fn empty(span: u64) -> Self {
        Self {
            width: 0,
            height: 0,
            span,
            earliest: 0,
            received: None,
            groups: VecDeque::new(),
            video_bytes: 0,
            video_count: 0,
            playback: AudioBuffer::default(),
            mic: AudioBuffer::default(),
            kept: None,
            replaced: None,
        }
    }

    pub fn resize(&mut self, seconds: u32) {
        if let Some(kept) = &mut self.kept {
            kept.resize(seconds);
        }
        self.span = span(seconds);
        self.prune();
    }

    pub fn start(&mut self, width: u32, height: u32) {
        // A new encoder may have different parameter sets, even at the same size.
        // Keep the finished footage aside until the encoder delivers a picture.
        let fresh = Self {
            width,
            height,
            ..Self::empty(self.span)
        };
        let mut old = std::mem::replace(self, fresh);
        self.replaced = old.replaced.take();
        self.kept = if old.groups.is_empty() {
            old.kept.take()
        } else {
            Some(Box::new(old))
        };
    }

    /// Take the savable footage out of a session that is ending. Late packets
    /// find an unstarted replay and are dropped.
    pub fn detach(&mut self) -> Option<Self> {
        let mut old = std::mem::replace(self, Self::empty(self.span));
        old.replaced = None;
        if old.groups.is_empty() {
            old.kept.take().map(|kept| *kept)
        } else {
            Some(old)
        }
    }

    pub fn push_picture(&mut self, picture: Picture) {
        let stale = self.stale();
        if self.width == 0
            || self.height == 0
            || (stale && !picture.key)
            || picture.data.is_empty()
            || picture.data.capacity() > VIDEO_BYTES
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
        if gap || changed || stale {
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
            if self.kept.is_some() {
                self.replaced = self.kept.take();
            }
            self.received = Some(Instant::now());
            self.video_count += 1;
            // Count retained allocations, including any spare capacity left
            // by the encoder, against the hard memory limits.
            self.video_bytes += picture.data.capacity();
            group.bytes += picture.data.capacity();
            group.pictures.push(Arc::new(picture));
            self.prune();
        }
    }

    pub fn push_sound(&mut self, sound: Sound) {
        if !self.stale() {
            self.playback.push(sound);
            self.prune_audio();
        }
    }

    pub fn push_mic(&mut self, sound: Sound) {
        if !self.stale() {
            self.mic.push(sound);
            self.prune_audio();
        }
    }

    pub fn clear_mic(&mut self) {
        self.mic = AudioBuffer::default();
        if let Some(kept) = &mut self.kept {
            kept.clear_mic();
        }
    }

    fn last(&self) -> Option<&Picture> {
        self.groups.back()?.pictures.last().map(AsRef::as_ref)
    }

    fn end(&self) -> u64 {
        self.last()
            .map_or(0, |p| p.pts.saturating_add(p.duration.clamp(1, SECOND)))
    }

    fn prune(&mut self) {
        let cutoff = self.end().saturating_sub(self.span).max(self.earliest);
        let aligned = cutoff.saturating_add(TRACK_TICK);
        // Retain the closest IDR at or before the requested in-point. Put
        // hard bounds on both payload and bookkeeping for broken encoders.
        while self.groups.get(1).is_some_and(|next| next.start <= aligned)
            || self
                .groups
                .front()
                .is_some_and(|g| cutoff.saturating_sub(g.start) > MAX_DECODE_LEAD)
            || self.video_bytes > VIDEO_BYTES
            || self.video_count > 16_000
        {
            let Some(group) = self.groups.pop_front() else {
                break;
            };
            self.video_bytes -= group.bytes;
            self.video_count -= group.pictures.len();
        }
        if self
            .groups
            .front()
            .is_some_and(|g| cutoff.saturating_sub(g.start) > KEY_SLACK)
        {
            self.earliest = cutoff;
        }
        self.prune_audio();
    }

    fn prune_audio(&mut self) {
        // Keep enough preroll to cover a packet crossing the first IDR.
        // An encoder that never produces one cannot build a full PCM history.
        let history = if self.groups.is_empty() { 0 } else { self.span };
        let earliest = self
            .earliest
            .max(self.groups.front().map_or(0, |g| g.start));
        self.playback.prune(earliest, history);
        self.mic.prune(earliest, history);
    }

    pub fn stale(&self) -> bool {
        self.received.is_some_and(|last| last.elapsed() > FRAME_GAP)
    }

    /// Pictures are arriving. Otherwise a save returns the footage from before
    /// the interruption.
    pub fn live(&self) -> bool {
        !self.groups.is_empty() && !self.stale()
    }

    /// Give the controller ownership of replaced packets so it can drop them
    /// outside the replay lock.
    pub fn take_replaced(&mut self) -> Option<Box<Self>> {
        self.replaced.take()
    }

    pub fn buffered_ms(&self) -> u64 {
        let Some(group) = self.groups.front() else {
            return self.kept.as_ref().map_or(0, |kept| kept.buffered_ms());
        };
        self.end()
            .saturating_sub(group.start.max(self.earliest))
            .saturating_add(TRACK_TICK)
            .min(self.span)
            / 10_000
    }

    // F8 only copies Arc handles. MP4 writing & AAC encoding run with no replay lock.
    pub fn snapshot(&self) -> Option<Clip> {
        let Some(first) = self.groups.front() else {
            return self.kept.as_ref()?.snapshot();
        };
        let start = first.start;
        let end = self.end();
        let mut pictures = Vec::with_capacity(self.video_count);
        for group in &self.groups {
            pictures.extend(group.pictures.iter().cloned());
        }
        Some(Clip {
            trim_lead_ms: self.earliest.saturating_sub(start).div_ceil(10_000),
            width: self.width,
            height: self.height,
            pictures,
            sounds: self.playback.snapshot(start, end),
            mic: self.mic.snapshot(start, end),
        })
    }
}

fn span(seconds: u32) -> u64 {
    u64::from(seconds.clamp(MIN_SECONDS, MAX_SECONDS)) * SECOND
}

#[cfg(test)]
mod soak;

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
    fn saving_every_four_seconds_preserves_the_previous_twenty_six() {
        let mut replay = Replay::new(30);
        replay.start(1280, 720);
        let mut previous: Option<Clip> = None;
        // Save at 30s, 34s, ... 126s, crossing several full buffer lengths.
        for n in 0..1260 {
            let picture = frame(n, n % 10 == 0);
            replay.push_mic(Sound {
                pts: picture.pts,
                pcm: vec![1; MIC_FRAME],
            });
            replay.push_sound(Sound {
                pts: picture.pts,
                pcm: vec![1; PCM_FRAME],
            });
            replay.push_picture(picture);
            if n < 299 || !(n - 299).is_multiple_of(40) {
                continue;
            }
            let clip = replay.snapshot().unwrap();
            let start = (n - 299) * SECOND / 10;
            assert_eq!(replay.buffered_ms(), 30_000);
            assert_eq!(clip.trim_lead_ms, 0);
            assert_eq!((clip.pictures.len(), clip.sounds.len()), (300, 300));
            assert!(clip.pictures[0].key);
            assert_eq!(clip.pictures[0].pts, start);
            assert_eq!(clip.sounds[0].pts, start);
            assert_eq!(clip.mic.len(), 300);
            assert_eq!(clip.mic[0].pts, start);
            let last = clip.pictures.last().unwrap();
            assert_eq!(last.pts + last.duration, start + 30 * SECOND);
            if let Some(prior) = previous {
                for i in 0..260 {
                    assert!(Arc::ptr_eq(&prior.pictures[i + 40], &clip.pictures[i]));
                    assert!(Arc::ptr_eq(&prior.sounds[i + 40], &clip.sounds[i]));
                    assert!(Arc::ptr_eq(&prior.mic[i + 40], &clip.mic[i]));
                }
            }
            previous = Some(clip);
        }
    }

    #[test]
    fn a_long_gop_on_sparse_input_keeps_a_decodable_thirty_seconds() {
        let mut replay = Replay::new(30);
        replay.start(1280, 720);
        // A 60 fps preset, 2 actual frames/second and one IDR per 60 inputs.
        // Every source frame is timely, but the next IDR is 30 seconds away.
        for n in 0..=188 {
            replay.push_picture(Picture {
                pts: n * SECOND / 2,
                duration: SECOND / 60,
                key: n % 60 == 0,
                data: vec![1; 16],
            });
            if n >= 60 && matches!(n % 60, 0 | 8) {
                let clip = replay.snapshot().unwrap();
                assert!(clip.pictures[0].key);
                assert_eq!(clip.pictures[0].pts, (n / 60 - 1) * 30 * SECOND);
                assert_eq!(replay.buffered_ms(), 30_000, "saved at {}s", n / 2);
                if n % 60 == 0 {
                    assert_eq!(clip.trim_lead_ms, 0);
                } else {
                    assert!((4016..=4017).contains(&clip.trim_lead_ms));
                }
            }
        }
    }

    #[test]
    fn extra_decoder_history_is_bounded_and_does_not_extend_pcm_history() {
        let mut replay = Replay::new(120);
        replay.start(1280, 720);
        for n in 0..180 {
            let mut picture = frame(n * 10, n == 0);
            picture.duration = SECOND;
            replay.push_picture(picture);
            replay.push_sound(Sound {
                pts: n * SECOND,
                pcm: vec![1; PCM_FRAME],
            });
            if n == 122 {
                // Three seconds of alignment still takes the fast remux path.
                assert_eq!(replay.snapshot().unwrap().trim_lead_ms, 0);
            }
        }
        let clip = replay.snapshot().unwrap();
        assert_eq!(clip.trim_lead_ms, 60_000);
        assert_eq!(clip.pictures.len(), 180);
        assert_eq!(clip.sounds[0].pts, 60 * SECOND);
        // No second IDR arrived. Discard an overlong group as a whole.
        replay.push_picture(frame(1800, false));
        assert!(replay.snapshot().is_none());
        assert_eq!((replay.video_count, replay.video_bytes), (0, 0));
        replay.push_picture(frame(1810, true));
        assert_eq!(replay.snapshot().unwrap().trim_lead_ms, 0);
    }

    #[test]
    fn extending_a_replay_never_exposes_its_discarded_decoder_lead() {
        let mut replay = Replay::new(20);
        replay.start(1280, 720);
        for n in 0..54 {
            let mut picture = frame(n * 10, n % 30 == 0);
            picture.duration = SECOND;
            replay.push_picture(picture);
        }
        assert_eq!(replay.snapshot().unwrap().trim_lead_ms, 4_000);
        replay.resize(60);
        assert_eq!(replay.buffered_ms(), 20_000);
        let extended = replay.snapshot().unwrap();
        assert_eq!(extended.pictures[0].pts, 30 * SECOND);
        assert_eq!(extended.trim_lead_ms, 4_000);
        let mut next = frame(540, false);
        next.duration = SECOND;
        replay.push_picture(next);
        assert_eq!(replay.buffered_ms(), 21_000);
        assert_eq!(replay.snapshot().unwrap().trim_lead_ms, 4_000);
        replay.start(640, 360);
        replay.push_picture(frame(0, true));
        assert_eq!(replay.snapshot().unwrap().trim_lead_ms, 0);
    }

    #[test]
    fn a_fractional_frame_tick_does_not_force_an_extra_group_or_transcode() {
        let mut replay = Replay::new(30);
        replay.start(1280, 720);
        for i in 0..3600 {
            replay.push_picture(Picture {
                pts: i * SECOND / 60,
                duration: SECOND / 60,
                key: i % 1800 == 0,
                data: vec![1; 16],
            });
        }
        assert_eq!(replay.end(), 60 * SECOND - 1);
        assert_eq!(replay.buffered_ms(), 30_000);
        let clip = replay.snapshot().unwrap();
        assert_eq!(clip.pictures[0].pts, 30 * SECOND);
        assert_eq!(clip.trim_lead_ms, 0);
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
        assert_eq!(replay.video_count, 0);
        replay.push_picture(frame(1600, true));
        let restarted = replay.snapshot().unwrap();
        assert_eq!((restarted.width, restarted.pictures.len()), (640, 1));
        assert_eq!(first.pictures[0].pts, 6 * SECOND);
    }

    #[test]
    fn counts_spare_capacity_and_releases_it_when_pruning() {
        let mut replay = Replay::new(20);
        replay.start(1280, 720);
        let mut first = frame(0, true);
        first.data.reserve(4096);
        let retained = first.data.capacity();
        replay.push_picture(first);
        let mut pcm = Vec::with_capacity(4096);
        pcm.extend_from_slice(&[1; 4]);
        let audio = pcm.capacity();
        replay.push_sound(Sound { pts: 0, pcm });
        assert_eq!(
            (replay.video_bytes, replay.playback.bytes),
            (retained, audio)
        );
        for n in 1..=209 {
            replay.push_picture(frame(n, n % 10 == 0));
        }
        assert_eq!(replay.buffered_ms(), 20_000);
        assert_eq!((replay.video_bytes, replay.playback.bytes), (200 * 16, 0));
    }

    #[test]
    fn lost_keyframes_and_non_monotonic_times_never_create_invalid_snapshots() {
        let mut replay = Replay::new(20);
        replay.start(1280, 720);
        replay.push_picture(frame(50, true));
        replay.push_picture(frame(49, false));
        replay.push_picture(frame(50, true));
        assert_eq!(replay.video_count, 1);
        // The gap itself holds nothing decodable. Offer the earlier footage.
        replay.push_picture(frame(300, false));
        assert_eq!(replay.snapshot().unwrap().pictures[0].pts, 5 * SECOND);
        assert_eq!(replay.video_count, 0);
        replay.push_picture(frame(301, true));
        let clip = replay.snapshot().unwrap();
        assert_eq!(clip.pictures.len(), 1);
        assert_eq!(clip.pictures[0].pts, 301 * SECOND / 10);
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
    fn a_frozen_replay_stays_savable_until_a_new_keyframe_replaces_it() {
        let mut replay = Replay::new(30);
        replay.start(640, 360);
        for n in 0..50 {
            replay.push_picture(frame(n, n % 10 == 0));
            replay.push_sound(Sound {
                pts: n * SECOND / 10,
                pcm: vec![1; PCM_FRAME],
            });
        }
        assert!(replay.live());
        replay.received = Some(Instant::now() - Duration::from_secs(4));
        assert!(replay.stale() && !replay.live());
        assert_eq!(replay.buffered_ms(), 5_000);
        // Sound and undecodable pictures after the freeze never join it.
        replay.push_sound(Sound {
            pts: 6 * SECOND,
            pcm: vec![1; PCM_FRAME],
        });
        replay.push_picture(frame(90, false));
        let frozen = replay.snapshot().unwrap();
        assert_eq!((frozen.pictures.len(), frozen.sounds.len()), (50, 50));
        assert!(replay.take_replaced().is_none());
        replay.push_picture(frame(91, true));
        assert!(replay.live());
        assert_eq!(replay.buffered_ms(), 100);
        let fresh = replay.snapshot().unwrap();
        assert_eq!((fresh.pictures.len(), fresh.sounds.len()), (1, 0));
        assert_eq!((fresh.width, fresh.height), (640, 360));
        // The owner frees the old packets. A pending save keeps its own handles.
        assert_eq!(Arc::strong_count(&frozen.pictures[0]), 2);
        drop(replay.take_replaced().unwrap());
        assert_eq!(Arc::strong_count(&frozen.pictures[0]), 1);
        assert!(replay.take_replaced().is_none());
        assert_eq!(replay.span, 30 * SECOND);
    }

    #[test]
    fn restarted_encoders_and_ended_sessions_keep_one_earlier_replay() {
        let mut replay = Replay::new(30);
        replay.start(1280, 720);
        for n in 0..250 {
            replay.push_picture(frame(n, n % 10 == 0));
        }
        replay.push_mic(Sound {
            pts: 24 * SECOND,
            pcm: vec![2; MIC_FRAME],
        });
        // Several restarts without a picture must not lose or stack footage.
        replay.start(640, 360);
        replay.start(800, 600);
        assert!(!replay.live());
        let clip = replay.snapshot().unwrap();
        assert_eq!((clip.width, clip.pictures.len()), (1280, 250));
        assert_eq!(clip.mic.len(), 1);
        // Settings still apply to footage nobody has saved.
        replay.clear_mic();
        replay.resize(20);
        let clip = replay.snapshot().unwrap();
        assert!(clip.mic.is_empty());
        assert_eq!(replay.buffered_ms(), 20_000);
        let mut kept = replay.detach().unwrap();
        assert_eq!(kept.buffered_ms(), 20_000);
        assert!(replay.detach().is_none() && replay.snapshot().is_none());
        // A late packet from the ended capture has nowhere to go.
        replay.push_picture(frame(251, true));
        assert_eq!(replay.buffered_ms(), 0);
        kept.clear_mic();
        assert_eq!(kept.snapshot().unwrap().width, 1280);
    }

    #[test]
    fn muting_only_discards_unsaved_voice_and_new_capture_starts_clean() {
        let mut replay = Replay::new(30);
        replay.start(1280, 720);
        replay.push_picture(frame(10, true));
        replay.push_sound(Sound {
            pts: SECOND,
            pcm: vec![1; PCM_FRAME],
        });
        // Mono starts a sample before the video and overlaps by one sample.
        replay.push_mic(Sound {
            pts: SECOND - TRACK_TICK,
            pcm: vec![2; 2 * MIC_FRAME],
        });
        replay.push_mic(Sound {
            pts: SECOND,
            pcm: vec![1],
        }); // malformed
        let pending = replay.snapshot().unwrap();
        assert_eq!(pending.mic.len(), 1);
        replay.clear_mic();
        assert_eq!(replay.mic.bytes, 0);
        let muted = replay.snapshot().unwrap();
        assert!(muted.mic.is_empty());
        assert!(Arc::ptr_eq(&pending.sounds[0], &muted.sounds[0]));
        assert!(Arc::ptr_eq(&pending.pictures[0], &muted.pictures[0]));
        assert_eq!(pending.mic[0].pcm, [2; 4]);
        replay.push_mic(Sound {
            pts: SECOND + 10,
            pcm: vec![3; MIC_FRAME],
        });
        assert_eq!(replay.snapshot().unwrap().mic[0].pcm, [3; 2]);
        replay.start(1280, 720);
        replay.push_picture(frame(10, true));
        assert!(replay.snapshot().unwrap().mic.is_empty());
    }

    #[test]
    fn audio_preroll_is_bounded_while_waiting_for_the_first_keyframe() {
        let mut replay = Replay::new(120);
        replay.start(1280, 720);
        for i in 0..=120 {
            replay.push_sound(Sound {
                pts: i * SECOND,
                pcm: vec![1; PCM_FRAME],
            });
        }
        assert_eq!(replay.playback.packets.len(), 4);
        assert_eq!(
            replay.playback.packets.front().unwrap().pts,
            120 * SECOND - KEY_SLACK
        );
        replay.push_picture(frame(1200, true));
        assert_eq!(replay.snapshot().unwrap().sounds.len(), 1);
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
