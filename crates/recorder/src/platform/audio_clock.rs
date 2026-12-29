//! Some endpoints briefly stop providing valid QPC timestamps. Backdate the
//! entire batch drained after one event so a late wake preserves every sample.
use crate::replay::{SAMPLE_RATE, SECOND, Sound};

pub struct Packet {
    pub timestamp: Option<u64>,
    pub frames: u32,
    pub pcm: Vec<u8>,
}

pub fn deliver(batch: &mut Vec<Packet>, now: u64, push: &mut impl FnMut(Sound)) {
    let mut remaining: u64 = batch.iter().map(|p| u64::from(p.frames)).sum();
    for packet in batch.drain(..) {
        let pts = packet
            .timestamp
            .filter(|&time| time > 0 && now.abs_diff(time) <= SECOND)
            .unwrap_or_else(|| now.saturating_sub(remaining * SECOND / u64::from(SAMPLE_RATE)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_wake_retains_packet_spacing_and_prefers_real_qpc() {
        let now = SECOND * 60;
        let mut batch = vec![None, Some(0), Some(7), None, Some(now - 90_000)]
            .into_iter()
            .map(|timestamp| Packet {
                timestamp,
                frames: 480,
                pcm: vec![1; 4],
            })
            .collect::<Vec<_>>();
        batch[1].pcm.clear();
        let mut times = Vec::new();
        deliver(&mut batch, now, &mut |sound| times.push(now - sound.pts));
        assert_eq!(times, [500_000, 300_000, 200_000, 90_000]);
        assert!(batch.is_empty());
    }
}
