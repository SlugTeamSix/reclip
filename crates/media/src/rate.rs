//! The recorder keeps real capture times, so a loading screen or a stutter
//! lowers a clip's average frame rate. Exporting at that average would drop
//! frames from the action. Find the rate of the busiest second instead.

use std::{collections::VecDeque, fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};

use super::split::{children, one, prefix};

/// About nine hours at 60 fps with uneven frame times. A longer table keeps
/// the average.
const MAX_FRAMES: u64 = 1 << 22;
const MAX_RUNS: u32 = 1 << 21;
const COMMON: [u32; 11] = [24, 25, 30, 48, 50, 60, 75, 90, 100, 120, 144];

/// None for a steady clip, whose average is already right.
pub(super) fn peak(path: &Path) -> Result<Option<f64>> {
    let mut file = File::open(path)?;
    let end = file.metadata()?.len();
    let top = children(&mut file, 0..end)?;
    let movie = children(&mut file, one(&top, b"moov")?)?;
    for (_, track) in movie.iter().filter(|(kind, _)| kind == b"trak") {
        let parts = children(&mut file, track.clone())?;
        let media = children(&mut file, one(&parts, b"mdia")?)?;
        let handler = prefix::<12>(&mut file, &one(&media, b"hdlr")?)?;
        if &handler[8..] != b"vide" {
            continue;
        }
        let header = prefix::<24>(&mut file, &one(&media, b"mdhd")?)?;
        let offset = if header[0] == 1 { 20 } else { 12 };
        let scale = u32::from_be_bytes(header[offset..offset + 4].try_into()?);
        let info = children(&mut file, one(&media, b"minf")?)?;
        let tables = children(&mut file, one(&info, b"stbl")?)?;
        let times = one(&tables, b"stts")?;
        let count = prefix::<8>(&mut file, &times)?;
        let count = u32::from_be_bytes(count[4..].try_into()?);
        ensure!(
            count <= MAX_RUNS && u64::from(count) * 8 <= times.end - times.start - 8,
            "Invalid MP4 frame times"
        );
        // prefix left the cursor at the first run.
        let mut bytes = vec![0; count as usize * 8];
        file.read_exact(&mut bytes)?;
        let runs: Vec<(u32, u32)> = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|&[a, b, c, d, e, f, g, h]| {
                (
                    u32::from_be_bytes([a, b, c, d]),
                    u32::from_be_bytes([e, f, g, h]),
                )
            })
            .collect();
        return busiest_second(&runs, scale);
    }
    Ok(None)
}

/// Each run is a number of frames and their shared duration.
fn busiest_second(runs: &[(u32, u32)], scale: u32) -> Result<Option<f64>> {
    ensure!(scale > 0, "Invalid MP4 time scale");
    let frames: u64 = runs.iter().map(|(count, _)| u64::from(*count)).sum();
    ensure!(frames <= MAX_FRAMES, "Too many frames to measure");
    let longest = runs.iter().map(|(count, _)| *count).max();
    // Encoders often give only the last frame another duration.
    if longest.is_none_or(|count| u64::from(count) * 20 >= frames * 19) {
        return Ok(None);
    }
    let mut window = VecDeque::new();
    let (mut now, mut most) = (0u64, 0);
    for &(count, ticks) in runs {
        for _ in 0..count {
            while window
                .front()
                .is_some_and(|first| now - first >= u64::from(scale))
            {
                window.pop_front();
            }
            window.push_back(now);
            most = most.max(window.len());
            now += u64::from(ticks);
        }
    }
    // Too short to hold a full second.
    if now < u64::from(scale) {
        return Ok(None);
    }
    let rate = u32::try_from(most).context("Too many frames")?;
    // Uneven times can fit one more frame into a second than was requested.
    let rate = COMMON
        .into_iter()
        .find(|common| rate == *common || rate == common + 1)
        .unwrap_or(rate);
    Ok((rate <= 240).then_some(f64::from(rate)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_scene_does_not_lower_the_rate_of_the_action() {
        // Twenty seconds at 5 fps, then ten at 60 from a 165 Hz display.
        let mut runs = vec![(100, 9600)];
        runs.extend([(1, 873), (2, 582), (1, 1163)].repeat(150));
        let rate = busiest_second(&runs, 48_000).unwrap();
        assert_eq!(rate, Some(60.));
        // A game that never reached the requested rate.
        let slow = [(1, 1000), (1, 1182)].repeat(300);
        let rate = busiest_second(&slow, 48_000).unwrap().unwrap();
        assert!((44. ..=45.).contains(&rate), "{rate}");
    }

    #[test]
    fn steady_short_and_damaged_clips_keep_the_reported_rate() {
        assert_eq!(busiest_second(&[(900, 1001)], 30_000).unwrap(), None);
        assert_eq!(
            busiest_second(&[(900, 800), (1, 40)], 48_000).unwrap(),
            None
        );
        assert_eq!(busiest_second(&[], 48_000).unwrap(), None);
        assert_eq!(busiest_second(&[(5, 800), (5, 900)], 48_000).unwrap(), None);
        assert!(busiest_second(&[(1, 1)], 0).is_err());
        assert!(busiest_second(&[(u32::MAX, 0), (u32::MAX, 1)], 48_000).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"\0\0\0\x08moov").unwrap();
        assert_eq!(peak(file.path()).unwrap(), None);
        std::fs::write(file.path(), b"not a video").unwrap();
        assert!(peak(file.path()).is_err());
    }
}
