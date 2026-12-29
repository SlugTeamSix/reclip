//! Report the encoder's actual output after the recording check. These
//! calculations only run on the small MP4 we just wrote, never during play.
use anyhow::{Result, ensure};

/// In an H.264 PPS the entropy flag follows two unsigned Exp-Golomb IDs.
/// Their bounds (255 and 31) put the flag within the first 29 payload bits.
/// There cannot be two consecutive zero bytes in this valid prefix.
fn entropy(pps: &[u8]) -> Option<&'static str> {
    let (&header, payload) = pps.split_first()?;
    if header & 0x9f != 8 {
        return None;
    }
    let mut bits = payload
        .iter()
        .take(4)
        .flat_map(|byte| (0..8).rev().map(move |shift| (byte >> shift) & 1));
    for limit in [255, 31] {
        let zeros = bits.position(|bit| bit == 1)?;
        if zeros > 8 {
            return None;
        }
        let mut code = 1;
        for _ in 0..zeros {
            code = 2 * code + u32::from(bits.next()?);
        }
        if code - 1 > limit {
            return None;
        }
    }
    Some(if bits.next()? == 1 { "CABAC" } else { "CAVLC" })
}

pub fn video_summary(track: &mp4::Mp4Track) -> Result<String> {
    let profile = match track.sequence_parameter_set()? {
        [_, 66, flags, ..] if flags & 0x40 != 0 => "Constrained Baseline",
        [_, 66, ..] => "Baseline",
        [_, 77, ..] => "Main",
        [_, 100, ..] => "High",
        _ => "other profile",
    };
    let coding = entropy(track.picture_parameter_set()?).unwrap_or("unknown entropy mode");
    // Use the actual video sample sizes excluding AAC, container and extradata.
    // Mp4Track::bitrate truncates the duration to whole seconds.
    let table = &track.trak.mdia.minf.stbl.stsz;
    let bytes: u64 = if table.sample_size == 0 {
        table.sample_sizes.iter().copied().map(u64::from).sum()
    } else {
        u64::from(table.sample_size) * u64::from(table.sample_count)
    };
    ensure!(track.timescale() > 0, "Invalid video timescale");
    let seconds = track.duration().as_secs_f64();
    ensure!(seconds > 0.0 && bytes > 0, "The test video is empty");
    let mbps = bytes as f64 * 8.0 / seconds / 1_000_000.0;
    Ok(format!("H.264 {profile} · {coding} · {mbps:.2} Mbps video"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_actual_pps_entropy_flag_after_both_ids() {
        for (pps, expected) in [
            (&[0x68, 0b1100_0000][..], Some("CAVLC")),
            (&[0x68, 0b1110_0000], Some("CABAC")),
            (&[0x68, 0b0100_1110], Some("CABAC")), // IDs 1 and 2
            (&[0x68, 0b0110_1000], Some("CAVLC")), // IDs 2 and 1
            (&[0x68, 0, 0x80, 0x02, 0x08], Some("CABAC")), // IDs 255 and 31
            (&[0x68, 0, 0x80, 0x82, 0x08], None),  // ID 256
            (&[0x68, 0b1000_0010, 0b0001_1000], None), // second ID 32
            (&[0x68, 0], None),
            (&[0x67, 0xff], None),
            (&[0x68], None),
            (&[], None),
        ] {
            assert_eq!(entropy(pps), expected, "{pps:?}");
        }
    }
}
