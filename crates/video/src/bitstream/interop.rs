//! Keep actual encoder/decoder interop coverage separate from unit fixtures.
//! FFmpeg is only a test tool here.

use std::{
    io::Write,
    process::{Command, Stdio},
};

use super::{AccessUnits, nal_units};

fn decoded_frame_checksums(stream: &[u8]) -> Vec<u8> {
    let mut ffmpeg = Command::new("ffmpeg")
        .args([
            "-v", "error", "-xerror", "-f", "h264", "-i", "-", "-f", "framecrc", "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    ffmpeg.stdin.take().unwrap().write_all(stream).unwrap();
    let decoded = ffmpeg.wait_with_output().unwrap();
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
    assert_eq!(
        decoded_frame_checksums(&clip),
        decoded_frame_checksums(&reference)
    );
}
