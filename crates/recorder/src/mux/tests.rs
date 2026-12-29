use super::*;
use crate::replay::{Replay, Sound};
use std::{process::Command, sync::Arc};

fn pcm_packet(pts: u64, count: usize, amplitude: i16) -> Sound {
    let mut pcm = Vec::with_capacity(count * PCM_FRAME);
    for _ in 0..count {
        pcm.extend_from_slice(&amplitude.to_le_bytes());
        pcm.extend_from_slice(&(-amplitude).to_le_bytes());
    }
    Sound { pts, pcm }
}

#[test]
fn sync_handles_leading_audio_jitter_and_silence() {
    let base = SECOND * 15_000;
    let sounds = vec![
        Arc::new(pcm_packet(base - SECOND / 100, 600, 8192)),
        Arc::new(pcm_packet(base + SECOND / 400 + 1000, 120, 16384)),
        Arc::new(pcm_packet(base + SECOND / 50, 512, 8192)),
    ];
    let clip = Clip {
        width: 1920,
        height: 1080,
        pictures: vec![],
        sounds,
    };
    let mut stream = Pcm::new(&clip, base);
    let mut block = [0.0; BLOCK * 2];
    stream.planar(0, &mut block);
    assert!(block[..120].iter().all(|&s| s == 0.25));
    assert!(block[120..240].iter().all(|&s| s == 0.5));
    assert!(block[240..960].iter().all(|&s| s == 0.0));
    assert_eq!(block[BLOCK + 960], -0.25);
    stream.planar(BLOCK as i64, &mut block);
    assert_eq!(block[447], 0.25);
    assert_eq!(block[448], 0.0);
}

#[test]
fn corrupt_input_never_publishes_a_partial_file() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("original.mp4");
    fs::write(&source, b"previous").unwrap();
    let clip = Clip {
        width: 1920,
        height: 1080,
        pictures: vec![Arc::new(Picture {
            pts: 0,
            duration: 333_333,
            key: true,
            data: vec![0, 0, 1, 7],
        })],
        sounds: vec![],
    };
    assert!(save(&clip, temp.path(), "test", Local::now()).is_err());
    assert_eq!(fs::read(&source).unwrap(), b"previous");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn avc_strips_annex_b_and_keeps_multiple_idr_slices() {
    let picture = Picture {
        pts: 0,
        duration: 333_333,
        key: true,
        data: vec![
            0, 0, 0, 1, 9, 16, 0, 0, 1, 7, 1, 2, 3, 0, 0, 0, 1, 8, 9, 0, 0, 1, 0x65, 4, 5, 0, 0, 1,
            0x65, 6,
        ],
    };
    let sample = avc_sample(&picture, 0, 1600).unwrap();
    assert_eq!(
        sample.bytes.as_ref(),
        &[0, 0, 0, 3, 0x65, 4, 5, 0, 0, 0, 2, 0x65, 6]
    );
    assert!(sample.is_sync);
    assert_eq!(sample.duration, 1600);
}

// Run with cargo test --release -p reclip-recorder -- --ignored --nocapture
// ffmpeg/ffprobe generate and independently verify synthetic test material only.
#[test]
#[ignore = "requires ffmpeg with libx264 and ffprobe on PATH"]
fn mp4_roundtrip() {
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30:duration=2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-x264-params",
            "keyint=30:scenecut=0:bframes=0:aud=1:repeat-headers=1",
            "-f",
            "h264",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut frames: Vec<Vec<u8>> = Vec::new();
    for unit in nal_units(&output.stdout) {
        if unit[0] & 31 == 9 {
            frames.push(Vec::new());
        }
        let frame = frames.last_mut().unwrap();
        frame.extend_from_slice(&[0, 0, 0, 1]);
        frame.extend_from_slice(unit);
    }
    assert_eq!(frames.len(), 60);
    let mut replay = Replay::new(20);
    replay.start(320, 180);
    let base = 123_456 * SECOND;
    for n in 0..(22 * 30) {
        let data = frames[n % 60].clone();
        let key = nal_units(&data).any(|n| n[0] & 31 == 5);
        replay.push_picture(Picture {
            pts: base + n as u64 * SECOND / 30,
            duration: SECOND / 30 + 1,
            key,
            data,
        });
    }
    for n in 0..2200 {
        let mut sound = pcm_packet(base + n * SECOND / 100, 480, 0);
        if n >= 225 && !(1200..1250).contains(&n) {
            for (i, frame) in sound.pcm.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let v = ((std::f32::consts::TAU * i as f32 / 48.0).sin() * 13000.0) as i16;
                frame[..2].copy_from_slice(&v.to_le_bytes());
                frame[2..].copy_from_slice(&v.to_le_bytes());
            }
            replay.push_sound(sound);
        }
    }

    let mut clip = replay.snapshot().unwrap();
    assert_eq!(clip.pictures.len(), 600);
    let temp = tempfile::tempdir().unwrap();
    let when = Local::now();
    let start = std::time::Instant::now();
    let first = save(&clip, temp.path(), "test : ?ゲーム", when).unwrap();
    eprintln!("20s replay + AAC written in {:.2?}", start.elapsed());
    clip.sounds.clear();
    let second = save(&clip, temp.path(), "test : ?ゲーム", when).unwrap();
    assert_ne!(first, second);
    for (path, count) in [(&first, 2), (&second, 1)] {
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-show_streams", "-of", "json"])
            .arg(path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let info: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        let streams = info["streams"].as_array().unwrap();
        assert_eq!(streams.len(), count);
        assert_eq!(streams[0]["codec_name"], "h264");
        assert_eq!(streams[0]["nb_frames"], "600");
        if count == 2 {
            assert_eq!(streams[1]["codec_name"], "aac");
            assert_eq!(streams[1]["sample_rate"], "48000");
        }
        for stream in streams {
            let duration = stream["duration"].as_str().unwrap().parse::<f64>().unwrap();
            assert!((duration - 20.0).abs() < 0.002);
        }
        let decode = Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(path)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decode.status.success(),
            "{}",
            String::from_utf8_lossy(&decode.stderr)
        );
    }
    // Exercise the exact APIs used by the editor on this recorder's output.
    let (info, preview) = reclip_media::card(&first, 160).unwrap();
    assert_eq!(
        (preview.width, preview.height, preview.bgra.len()),
        (160, 90, 160 * 90 * 4)
    );
    assert!(info.has_audio);
    assert_eq!(info.duration_ms, 20_000);
    let trimmed = reclip_media::export(
        &first,
        temp.path(),
        9_125,
        11_875,
        reclip_media::Quality::Compact,
        |_| {},
    )
    .unwrap();
    let trim_info = reclip_media::probe(&trimmed).unwrap();
    assert!(trim_info.has_audio && trim_info.duration_ms.abs_diff(2750) < 55);
    assert_eq!(reclip_core::library::scan(temp.path()).unwrap().len(), 3);
    let raw = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(first)
        .args(["-vn", "-ac", "1", "-f", "s16le", "-"])
        .output()
        .unwrap();
    assert!(raw.status.success());
    let samples: Vec<i16> = raw
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    let peak = |ms: usize| {
        samples[ms * 48..(ms + 100) * 48]
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap()
    };
    assert!(peak(40) < 100 && peak(300) > 8000);
    assert!(peak(10_100) < 100 && peak(10_600) > 8000 && peak(19_750) > 8000);
}
