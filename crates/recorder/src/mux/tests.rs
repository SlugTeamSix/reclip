use super::*;
use crate::replay::Replay;
use std::{io::Cursor, process::Command};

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
    stream.planar(0, i64::MAX, &mut block);
    assert!(block[..120].iter().all(|&s| s == 0.25));
    assert!(block[120..240].iter().all(|&s| s == 0.5));
    assert!(block[240..960].iter().all(|&s| s == 0.0));
    assert_eq!(block[BLOCK + 960], -0.25);
    stream.planar(BLOCK as i64, i64::MAX, &mut block);
    assert_eq!(block[447], 0.25);
    assert_eq!(block[448], 0.0);
}

#[test]
fn a_packet_spanning_three_blocks_preserves_the_next_jitter_correction() {
    let base = 10_000 * SECOND;
    let clip = Clip {
        width: 1280,
        height: 720,
        pictures: vec![],
        sounds: vec![
            Arc::new(pcm_packet(base, 2 * BLOCK + 16, 8192)),
            // Starts 96 samples late. Snap to the previous packet's end.
            Arc::new(pcm_packet(base + 45 * SECOND / 1000, 48, 16384)),
            // A real gap of 192 samples follows.
            Arc::new(pcm_packet(base + 48 * SECOND / 1000, 48, 4096)),
        ],
    };
    let mut pcm = Pcm::new(&clip, base);
    let mut block = [0.0; 2 * BLOCK];
    for offset in [0, BLOCK] {
        pcm.planar(offset as i64, i64::MAX, &mut block);
        assert!(block[..BLOCK].iter().all(|&s| s == 0.25));
    }
    pcm.planar((2 * BLOCK) as i64, i64::MAX, &mut block);
    assert!(block[..16].iter().all(|&s| s == 0.25));
    assert!(block[16..64].iter().all(|&s| s == 0.5));
    assert!(block[64..256].iter().all(|&s| s == 0.0));
    assert!(block[256..304].iter().all(|&s| s == 0.125));
    assert!(block[304..BLOCK].iter().all(|&s| s == 0.0));
    assert!(block[BLOCK + 256..BLOCK + 304].iter().all(|&s| s == -0.125));
}

// Minimal H.264 sample headers suffice for checking MP4 timestamps. The
// independent FFmpeg round-trip below covers actual picture decoding.
fn timed_clip(end: u64) -> Clip {
    let ticks = |sample| sample * SECOND / u64::from(SAMPLE_RATE);
    let pictures = (0..end)
        .step_by(800) // 60 fps
        .map(|time| {
            let key = time % u64::from(SAMPLE_RATE) == 0;
            Arc::new(Picture {
                pts: ticks(time),
                duration: ticks((time + 800).min(end)) - ticks(time),
                key,
                data: if key {
                    vec![0, 0, 1, 7, 77, 1, 31, 0, 0, 1, 8, 2, 0, 0, 1, 0x65, 4]
                } else {
                    vec![0, 0, 1, 0x41, 4]
                },
            })
        })
        .collect();
    let sounds = (0..end)
        .step_by(480)
        .map(|time| Arc::new(pcm_packet(ticks(time), 480, 8192)))
        .collect();
    Clip {
        width: 1280,
        height: 720,
        pictures,
        sounds,
    }
}

#[test]
fn final_aac_padding_cannot_contain_samples_outside_the_replay() {
    for end in [1, 799, 1023, 1024, 1025, 2047, 16000] {
        let encode = |tail: i16| {
            let mut clip = timed_clip(end);
            let mut sound = pcm_packet(0, end as usize, 8192);
            sound.pcm.extend(pcm_packet(0, BLOCK, tail).pcm);
            clip.sounds = vec![Arc::new(sound)];
            let mut stream = Cursor::new(Vec::new());
            mux(&clip, &mut stream).unwrap();
            stream.into_inner()
        };
        // Even the encoded bytes, including AAC padding, must be identical.
        assert!(
            encode(0) == encode(-24_000),
            "audio leaked after sample {end}"
        );
    }
}

#[test]
fn aac_priming_and_partial_last_units_match_the_video_timeline() {
    for end in [1, 1023, 1024, 1025, 2047, 2048, 2049, 9001] {
        let clip = timed_clip(end);
        let mut stream = Cursor::new(Vec::new());
        mux(&clip, &mut stream).unwrap();
        let size = stream.position();
        stream.set_position(0);
        let mut mp4 = mp4::Mp4Reader::read_header(stream, size).unwrap();
        let units = mp4.sample_count(2).unwrap();
        assert_eq!(u64::from(units), end.div_ceil(BLOCK as u64));
        for id in 1..=units {
            let unit = mp4.read_sample(2, id).unwrap().unwrap();
            let start = u64::from(id - 1) * BLOCK as u64;
            assert_eq!(unit.start_time, start);
            assert_eq!(u64::from(unit.duration), (end - start).min(BLOCK as u64));
            assert!(!unit.bytes.is_empty());
        }
        let count = mp4.sample_count(1).unwrap();
        let last = mp4.read_sample(1, count).unwrap().unwrap();
        assert_eq!(last.start_time + u64::from(last.duration), end);
    }
}

// cargo test --release -p reclip-recorder benchmark_audio -- --ignored --nocapture
#[test]
#[ignore = "manual release benchmark with synthetic PCM and minimal video"]
fn benchmark_audio_mux() {
    for seconds in [30, 120] {
        let clip = timed_clip(seconds * u64::from(SAMPLE_RATE));
        let mut stream = BufWriter::new(tempfile::tempfile().unwrap());
        let start = std::time::Instant::now();
        mux(&clip, &mut stream).unwrap();
        stream.flush().unwrap();
        eprintln!(
            "{seconds}s, {} stereo packets, {} video frames, {:.2?}",
            clip.sounds.len(),
            clip.pictures.len(),
            start.elapsed()
        );
    }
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
    let sample = avc_sample(&picture, 0, 1600, vec![0xff; 128]).unwrap();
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
        let file = fs::File::open(path).unwrap();
        let len = file.metadata().unwrap().len();
        let header = mp4::Mp4Reader::read_header(file, len).unwrap();
        let summary = crate::check_stats::video_summary(&header.tracks()[&1]).unwrap();
        let profile = streams[0]["profile"].as_str().unwrap();
        let rate = streams[0]["bit_rate"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap()
            / 1e6;
        assert_eq!(
            summary,
            format!("H.264 {profile} · CAVLC · {rate:.2} Mbps video")
        );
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
    assert!(info.has_audio());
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
    assert!(trim_info.has_audio() && trim_info.duration_ms.abs_diff(2750) < 55);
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
