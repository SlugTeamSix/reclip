//! Keep actual encoder/decoder interop coverage separate from unit fixtures.
//! FFmpeg is only a test tool here.

use std::{
    io::Write,
    process::{Command, Stdio},
};

use super::{AccessUnits, nal_units};

fn decode(stream: &[u8], format: &str) -> Vec<u8> {
    let mut ffmpeg = Command::new("ffmpeg")
        .args([
            "-v", "error", "-xerror", "-f", "h264", "-i", "-", "-f", format, "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    // Drain the decoder concurrently. Raw video easily fills a pipe before
    // the last encoded sample has been written.
    let mut input = ffmpeg.stdin.take().unwrap();
    let decoded = std::thread::scope(|scope| {
        scope.spawn(move || input.write_all(stream).unwrap());
        ffmpeg.wait_with_output().unwrap()
    });
    assert!(decoded.status.success() && !decoded.stdout.is_empty());
    decoded.stdout
}

#[test]
#[ignore = "requires ffmpeg with libx264"]
fn cuts_decode_after_a_driver_omits_repeated_headers() {
    let raw = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24:duration=2",
            "-c:v",
            "libx264",
            "-x264-params",
            "aud=1:repeat-headers=1:keyint=24:scenecut=0:bframes=0:slices=2",
            "-f",
            "h264",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        raw.status.success(),
        "{}",
        String::from_utf8_lossy(&raw.stderr)
    );

    // Keep the reference IDR intact but feed a second GOP without SPS/PPS
    // through the same parser used on live Media Foundation output.
    let mut frames = Vec::<Vec<u8>>::new();
    let mut reference = Vec::new();
    for unit in nal_units(&raw.stdout) {
        let kind = unit[0] & 31;
        if kind == 9 {
            frames.push(Vec::new());
        }
        let start = [0, 0, 0, 1];
        if frames.len() > 24 {
            reference.extend_from_slice(&start);
            reference.extend_from_slice(unit);
            if matches!(kind, 7 | 8) {
                continue;
            }
        }
        let frame = frames.last_mut().unwrap();
        frame.extend_from_slice(&start);
        frame.extend_from_slice(unit);
    }
    assert_eq!(frames.len(), 48);
    let mut parser = AccessUnits::default();
    let mut clip = Vec::new();
    for (index, frame) in frames.iter().enumerate() {
        let (idr, packet) = parser.packet(frame).unwrap().unwrap();
        assert_eq!(idr, index % 24 == 0);
        if index >= 24 {
            clip.extend_from_slice(&packet);
        }
    }
    assert_eq!(decode(&clip, "framecrc"), decode(&reference, "framecrc"));
}

#[test]
#[ignore = "requires ffmpeg with libx264"]
fn removing_cbr_filler_preserves_decoded_pixels() {
    let flat = "color=c=0x335c99:size=320x180:rate=24:duration=2";
    let motion = "testsrc2=size=320x180:rate=24:duration=2";
    for (source, hrd) in [(flat, "cbr"), (motion, "cbr"), (motion, "none")] {
        let raw = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                source,
                "-c:v",
                "libx264",
                "-profile:v",
                "baseline",
                "-threads",
                "2",
                "-b:v",
                "2M",
                "-maxrate",
                "2M",
                "-bufsize",
                "2M",
                "-x264-params",
                &format!(
                    "aud=1:repeat-headers=1:keyint=24:scenecut=0:bframes=0:slices=2:nal-hrd={hrd}"
                ),
                "-f",
                "h264",
                "-",
            ])
            .output()
            .unwrap();
        assert!(
            raw.status.success(),
            "{}",
            String::from_utf8_lossy(&raw.stderr)
        );
        let original = raw.stdout;
        // x264 prefixes each access unit delimiter with a four-byte start code.
        let mut starts: Vec<_> = memchr::memmem::find_iter(&original, &[0, 0, 0, 1, 9]).collect();
        assert_eq!(starts.len(), 48);
        assert_eq!(starts[0], 0);
        starts.push(original.len());
        let mut parser = AccessUnits::default();
        let mut clip = Vec::new();
        for (frame, pair) in starts.windows(2).enumerate() {
            let input = &original[pair[0]..pair[1]];
            let (idr, packet) = parser.packet(input).unwrap().unwrap();
            assert_eq!(idr, frame % 24 == 0);
            assert!(
                nal_units(input)
                    .filter(|n| n[0] != 12)
                    .eq(nal_units(&packet))
            );
            clip.extend_from_slice(&packet);
        }
        eprintln!(
            "{source} nal-hrd={hrd}: {} → {} bytes",
            original.len(),
            clip.len()
        );
        if source == flat {
            assert!(clip.len() < original.len(), "expected strict CBR padding");
        } else if hrd == "none" {
            assert!(clip == original, "unmodified control");
        }
        let expected = decode(&original, "rawvideo");
        assert_eq!(expected.len(), 48 * 320 * 180 * 3 / 2);
        assert!(decode(&clip, "rawvideo") == expected);
        assert_eq!(decode(&clip, "framecrc"), decode(&original, "framecrc"));
    }
}
