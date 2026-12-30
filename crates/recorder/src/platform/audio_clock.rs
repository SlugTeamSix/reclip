//! Some endpoints briefly stop providing valid QPC timestamps. Backdate the
//! entire batch drained after one event so a late wake preserves every sample.
use crate::replay::{AUDIO_JITTER_FRAMES, SAMPLE_RATE, SECOND, Sound};

pub struct Packet {
    pub position: u64,
    pub discontinuity: bool,
    pub timestamp: Option<u64>,
    pub frames: u32,
    pub pcm: Vec<u8>,
}

/// A producer can write literal zeroes without marking a packet silent.
/// Keep the duration in the batch so a missing timestamp still backdates
/// correctly. Only skip exact silence. Even one low bit is real audio.
pub fn take_pcm(pcm: &mut Vec<u8>, silent: bool, frames: usize) -> Vec<u8> {
    // Keep short unflagged gaps that the writer could mistake for clock
    // jitter. Allow for jitter at both ends of a gap.
    let long_enough = frames > 2 * AUDIO_JITTER_FRAMES;
    // Fixed-size comparisons let the compiler check multiple samples at once.
    let (blocks, tail) = pcm.as_chunks::<64>();
    if silent
        || (long_enough && blocks.iter().all(|b| *b == [0; 64]) && tail.iter().all(|&b| b == 0))
    {
        Vec::new()
    } else {
        std::mem::take(pcm)
    }
}

/// Some drivers supply a reliable frame counter even when QPC timestamps
/// are unusable. Avoid repeatedly splicing audio at scheduler wake times.
#[derive(Default)]
pub struct PacketClock {
    anchor: Option<Anchor>,
}

struct Anchor {
    position: u64,
    pts: u64,
    next: u64,
}

impl PacketClock {
    fn timestamp(&mut self, packet: &Packet, now: u64, remaining: u64) -> u64 {
        let real = packet
            .timestamp
            .filter(|&t| t > 0 && now.abs_diff(t) <= SECOND);
        let next = packet.position.saturating_add(u64::from(packet.frames));
        let pts =
            real.unwrap_or_else(|| now.saturating_sub(remaining * SECOND / u64::from(SAMPLE_RATE)));
        if real.is_none()
            && !packet.discontinuity
            && let Some(a) = self.anchor.as_mut()
            && a.next == packet.position
        {
            // Map the absolute frame distance once, so fractional packet
            // durations never accumulate rounding errors. Re-anchor after a
            // pause or if the device drifts more than 20 ms from wall time.
            let elapsed =
                (packet.position - a.position).saturating_mul(SECOND) / u64::from(SAMPLE_RATE);
            let predicted = a.pts.saturating_add(elapsed);
            if predicted.abs_diff(pts) <= SECOND / 50 {
                a.next = next;
                return predicted;
            }
        }
        self.anchor = Some(Anchor {
            position: packet.position,
            pts,
            next,
        });
        pts
    }

    pub fn deliver(&mut self, batch: &mut Vec<Packet>, now: u64, push: &mut impl FnMut(Sound)) {
        let mut remaining: u64 = batch.iter().map(|p| u64::from(p.frames)).sum();
        for packet in batch.drain(..) {
            let pts = self.timestamp(&packet, now, remaining);
            remaining -= u64::from(packet.frames);
            // Silent packets count towards timing but need no storage.
            if !packet.pcm.is_empty() {
                push(Sound {
                    pts,
                    pcm: packet.pcm,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::PCM_FRAME;

    #[test]
    fn silent_buffers_are_reused_without_gating_quiet_sound() {
        let mut pcm = vec![0; 480 * 4];
        let ptr = pcm.as_ptr();
        assert!(take_pcm(&mut pcm, false, 480).is_empty());
        assert_eq!(pcm.as_ptr(), ptr);
        pcm[1919] = 1;
        assert!(take_pcm(&mut pcm, true, 480).is_empty());
        assert_eq!(pcm.as_ptr(), ptr);
        pcm[1919] = 0;
        pcm[1918] = 1;
        let audio = take_pcm(&mut pcm, false, 480);
        assert_eq!(audio.as_ptr(), ptr);
        assert_eq!(audio[1918], 1);
        assert!(pcm.is_empty());
    }

    #[test]
    fn zero_detection_covers_every_channel_and_partial_block() {
        let mut short = vec![0; 2 * AUDIO_JITTER_FRAMES * PCM_FRAME];
        assert!(!take_pcm(&mut short, false, 2 * AUDIO_JITTER_FRAMES).is_empty());
        for frames in [193, 207, 208, 209, 479, 480, 481] {
            let mut pcm = vec![0; frames * PCM_FRAME];
            assert!(take_pcm(&mut pcm, false, frames).is_empty());
            for index in 0..pcm.len() {
                pcm[index] = 1;
                pcm = take_pcm(&mut pcm, false, frames);
                assert_eq!(pcm.len(), frames * PCM_FRAME);
                assert_eq!(pcm[index], 1);
                pcm[index] = 0;
            }
        }
    }

    #[test]
    fn zero_pcm_advances_the_fallback_clock_without_storing_sound() {
        let mut batch = [1, 0, 1, 0]
            .into_iter()
            .enumerate()
            .map(|(i, level)| Packet {
                position: i as u64 * 480,
                discontinuity: false,
                timestamp: None,
                frames: 480,
                pcm: take_pcm(&mut vec![level; 480 * 4], false, 480),
            })
            .collect();
        let mut times = Vec::new();
        PacketClock::default().deliver(&mut batch, SECOND, &mut |sound| {
            times.push(SECOND - sound.pts)
        });
        assert_eq!(times, [400_000, 200_000]);
    }

    #[test]
    fn late_wake_retains_packet_spacing_and_prefers_real_qpc() {
        let now = SECOND * 60;
        let mut batch = vec![None, Some(0), Some(7), None, Some(now - 90_000)]
            .into_iter()
            .enumerate()
            .map(|(i, timestamp)| Packet {
                position: i as u64 * 480,
                discontinuity: false,
                timestamp,
                frames: 480,
                pcm: vec![1; 4],
            })
            .collect::<Vec<_>>();
        batch[1].pcm.clear();
        let mut times = Vec::new();
        PacketClock::default().deliver(&mut batch, now, &mut |sound| times.push(now - sound.pts));
        assert_eq!(times, [500_000, 300_000, 200_000, 90_000]);
        assert!(batch.is_empty());
    }

    #[test]
    fn fallback_tracks_frames_through_jitter_but_honors_gaps_and_real_time() {
        let mut clock = PacketClock::default();
        let mut read = |step: u64, end: u64, discontinuity, timestamp| {
            let p = Packet {
                position: step * 480u64,
                discontinuity,
                timestamp,
                frames: 480,
                pcm: vec![],
            };
            clock.timestamp(&p, end, 480)
        };
        let t = SECOND * 100;
        assert_eq!(read(0, t + 100_000, false, None), t);
        assert_eq!(read(1, t + 280_000, false, Some(0)), t + 100_000);
        assert_eq!(read(2, t + 315_000, false, Some(7)), t + 200_000);
        // Missing frames, flagged discontinuities, a long device pause
        // with no index change, and repeated unknown positions all reset.
        assert_eq!(read(4, t + 500_000, false, None), t + 400_000);
        assert_eq!(read(5, t + 695_000, true, None), t + 595_000);
        assert_eq!(
            read(6, t + 2 * SECOND, false, None),
            t + 2 * SECOND - 100_000
        );
        assert_eq!(
            read(6, t + 2 * SECOND + 81_000, false, None),
            t + 2 * SECOND - 19_000
        );
        assert_eq!(
            read(
                7,
                t + 2 * SECOND + 190_000,
                false,
                Some(t + 2 * SECOND + 75_000)
            ),
            t + 2 * SECOND + 75_000
        );
    }

    #[test]
    fn fallback_bounds_drift_with_unusual_packet_sizes_and_device_rates() {
        for ppm in [999_500, 1_000_000, 1_000_500] {
            let mut clock = PacketClock::default();
            let mut p = Packet {
                position: 0,
                discontinuity: false,
                timestamp: None,
                frames: 479,
                pcm: vec![],
            };
            for _ in 0..120_000 {
                let ideal = p.position * SECOND / u64::from(SAMPLE_RATE);
                let adjusted = ideal * ppm / 1_000_000;
                let end = SECOND + adjusted + u64::from(p.frames) * SECOND / u64::from(SAMPLE_RATE);
                let pts = clock.timestamp(&p, end, u64::from(p.frames));
                assert!(pts.abs_diff(SECOND + adjusted) <= SECOND / 50);
                if ppm == 1_000_000 {
                    assert_eq!(pts, SECOND + ideal);
                }
                p.position += u64::from(p.frames);
            }
        }
    }
}
