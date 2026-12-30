//! Accelerated replay ownership check. No wall-clock sleeps, capture devices or files.
use super::*;
use crate::controller::MAX_PENDING_SAVES;
use reclip_core::{Quality, Settings};

const STEP: usize = 4;

// Interleave 60 fps video and 10 ms PCM packets on one 300 Hz clock. Use a
// larger keyframe and a different allocation pattern each second while
// keeping the exact target rate. These bytes exercise retention, not decoding.
fn feed_second(ring: &mut Replay, second: usize, bytes: usize) {
    let key_bytes = bytes * (8 + second % 5) / 100;
    let delta_bytes = bytes - key_bytes;
    let samples = SAMPLE_RATE as usize / 100;
    for tick in 0..300_usize {
        let pts = second as u64 * SECOND + tick as u64 * SECOND / 300;
        if tick.is_multiple_of(5) {
            let i = tick / 5;
            let size = if i == 0 {
                key_bytes
            } else {
                delta_bytes * i / 59 - delta_bytes * (i - 1) / 59
            };
            ring.push_picture(Picture {
                pts,
                duration: SECOND / 60,
                key: i == 0,
                data: vec![1; size],
            });
        }
        if tick.is_multiple_of(3) {
            ring.push_sound(Sound {
                pts,
                pcm: vec![1; samples * PCM_FRAME],
            });
            ring.push_mic(Sound {
                pts,
                pcm: vec![1; samples * MIC_FRAME],
            });
        }
    }
}

fn release(old: Clip) {
    // All three first packets have left the ring and any later snapshots.
    let video = Arc::downgrade(&old.pictures[0]);
    let game = Arc::downgrade(&old.sounds[0]);
    let mic = Arc::downgrade(&old.mic[0]);
    drop(old);
    assert_eq!(video.strong_count(), 0);
    assert_eq!(game.strong_count(), 0);
    assert_eq!(mic.strong_count(), 0);
}

#[test]
#[ignore = "allocates the full 120 s high-quality buffer plus two overlapping snapshots"]
fn sustained_replay_releases_expired_video_and_both_audio_sources() {
    let seconds: usize = std::env::var("RECLIP_SOAK_SECONDS")
        .map(|s| s.parse().expect("RECLIP_SOAK_SECONDS must be an integer"))
        .unwrap_or(600);
    assert!((240..=86_400).contains(&seconds));

    for (quality, window) in [(Quality::Balanced, 30), (Quality::High, 120)] {
        let settings = Settings {
            quality,
            microphone: true,
            ..Settings::default()
        };
        let (height, fps, bitrate) = quality.parameters();
        assert_eq!(fps, 60);
        let mut ring = Replay::new(window);
        ring.start(height * 16 / 9, height);
        let expected = settings.replay_bytes(window) as usize;
        let window = window as usize;
        let mut pending = VecDeque::<Clip>::new();
        let mut snapshots = 0;
        for elapsed in 1..=seconds {
            feed_second(&mut ring, elapsed - 1, bitrate as usize / 8);
            if elapsed < window {
                continue;
            }
            let retained = ring.video_bytes + ring.playback.bytes + ring.mic.bytes;
            assert_eq!(retained, expected, "after {elapsed} seconds");
            assert_eq!(ring.groups.len(), window);
            assert_eq!(ring.video_count, window * 60);
            assert_eq!(ring.playback.packets.len(), window * 100);
            assert_eq!(ring.mic.packets.len(), window * 100);
            if !(elapsed - window).is_multiple_of(STEP) {
                continue;
            }
            if pending.len() == MAX_PENDING_SAVES {
                release(pending.pop_front().unwrap());
            }
            let clip = ring.snapshot().unwrap();
            assert_eq!(ring.buffered_ms(), window as u64 * 1_000);
            if let Some(prev) = pending.back() {
                assert!(Arc::ptr_eq(&prev.pictures[STEP * 60], &clip.pictures[0]));
                assert!(Arc::ptr_eq(&prev.sounds[STEP * 100], &clip.sounds[0]));
                assert!(Arc::ptr_eq(&prev.mic[STEP * 100], &clip.mic[0]));
            }
            pending.push_back(clip);
            snapshots += 1;
        }
        drop(ring);
        for clip in pending {
            release(clip);
        }
        eprintln!(
            "{quality:?} {window}s, {seconds} s simulated, {expected} bytes in the full ring, {snapshots} snapshots released"
        );
    }
}
