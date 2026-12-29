//! End-to-end through the target platform's real codecs. Feed a synthetic
//! two-second clip whose sole keyframe is at zero to detect keyframe-only cuts.
//! Run with: cargo test -p reclip-media --test mp4 -- --ignored

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use reclip_media::{Frame, Player, Quality, Snapshot, card, export, probe, thumbnails};

enum Audio {
    Absent,
    Silent,
    Marker,
}

fn fixture(dir: &Path, audio: Audio) -> Result<PathBuf> {
    let path = dir.join("Test game 🎮.mp4");
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args([
        "-v", "error", "-nostdin", "-f", "lavfi", "-i",
        "color=c=red:s=320x180:r=30:d=1[a];color=c=blue:s=320x180:r=30:d=1[b];[a][b]concat=n=2:v=1:a=0",
    ]);
    let source = match audio {
        Audio::Absent => None,
        Audio::Silent => Some("anullsrc=r=48000:cl=stereo:d=2"),
        // White noise starts exactly at the red/blue cut. Only used for
        // waveform checks, never played through a real output device.
        Audio::Marker => Some("anoisesrc=r=48000:d=0.2:a=0.2:s=42,adelay=1000,apad=whole_dur=2"),
    };
    if let Some(filter) = source {
        ffmpeg.args(["-f", "lavfi", "-i", filter, "-ac", "2", "-c:a", "aac"]);
    }
    let status = ffmpeg
        .args([
            "-r",
            "30",
            "-threads",
            "1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-bf",
            "0",
            "-g",
            "120",
            "-sc_threshold",
            "0",
        ])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "Failed to generate MP4 fixture");
    Ok(path)
}

fn check_audio_sync(path: &Path) -> Result<()> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-map", "0:a:0", "-f", "s16le", "-ac", "1", "-ar", "48000", "pipe:1",
        ])
        .output()?;
    assert!(output.status.success());
    let (samples, trailing) = output.stdout.as_chunks::<2>();
    assert!(trailing.is_empty());
    let duration_ms = samples.len() / 48;
    assert!(
        duration_ms.abs_diff(800) < 40,
        "audio length {duration_ms} ms"
    );
    let marker_ms = samples
        .iter()
        .enumerate()
        .find(|(_, sample)| i16::from_le_bytes(**sample).unsigned_abs() > 600)
        .expect("expected non-silent audio")
        .0
        / 48;
    assert!(marker_ms.abs_diff(350) < 35, "audio cut at {marker_ms} ms");
    Ok(())
}

fn red(frame: &Frame) -> bool {
    assert_eq!(frame.bgra.len(), (4 * frame.width * frame.height) as usize);
    let middle = ((frame.height / 2) * frame.width + frame.width / 2) as usize * 4;
    let [b, g, r, a] = frame.bgra[middle..middle + 4] else {
        unreachable!()
    };
    assert_eq!(a, 255);
    assert!(
        g < 10 && r.abs_diff(b) > 200,
        "Expected a red or blue test frame"
    );
    r > b
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn preview_and_trim_mid_gop_preserve_duration_audio_and_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Marker)?;
    let original = fs::read(&path)?;
    let (info, poster) = card(&path, 80)?;
    assert_eq!((poster.width, poster.height), (80, 44));
    assert!(red(&poster));
    assert_eq!((info.width, info.height), (320, 180));
    assert!(info.duration_ms.abs_diff(2_000) <= 33 && info.has_audio);
    let frames = thumbnails(&path, &[0, 500, 1_500, 2_000], 160)?;
    assert_eq!((frames[0].width, frames[0].height), (160, 90));
    assert_eq!(
        frames.iter().map(red).collect::<Vec<_>>(),
        [true, true, false, false]
    );

    for quality in [Quality::Source, Quality::Compact] {
        let mut progress = vec![];
        let out = export(&path, dir.path(), 650, 1_450, quality, |pct| {
            progress.push(pct)
        })?;
        assert_eq!(progress.first(), Some(&0));
        assert_eq!(progress.last(), Some(&100));
        assert!(progress.windows(2).all(|w| w[0] < w[1]));
        let info = probe(&out)?;
        assert!(
            info.duration_ms.abs_diff(800) <= 34,
            "unexpected duration {info:?}"
        );
        assert!(info.has_audio);
        check_audio_sync(&out)?;
        let cuts = thumbnails(&out, &[100, 600], 128)?;
        assert!(red(&cuts[0]) && !red(&cuts[1]));
    }
    let copy = export(&path, dir.path(), 0, u64::MAX, Quality::Source, |_| {})?;
    assert_eq!(fs::read(copy)?, original);
    assert_eq!(fs::read(&path)?, original);
    assert!(export(&path, dir.path(), 900, 300, Quality::Compact, |_| {}).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 4);
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn silent_trim_has_no_audio_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Absent)?;
    let out = export(&path, dir.path(), 110, 1_120, Quality::Compact, |_| {})?;
    assert!(!probe(&out)?.has_audio);
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn compact_limits_resolution_and_frame_rate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Wide.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=c=yellow:s=1440x900:r=60:d=0.5",
            "-threads",
            "2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-bf",
            "0",
        ])
        .arg(&path)
        .status()?;
    assert!(status.success());
    let out = export(&path, dir.path(), 0, 500, Quality::Compact, |_| {})?;
    let info = probe(&out)?;
    assert_eq!((info.width, info.height), (1152, 720));
    assert!((info.fps - 30.0).abs() < 0.1);
    Ok(())
}

fn wait_for(player: &Player, accept: impl Fn(&Snapshot) -> bool) -> Result<Snapshot> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let changes = player.notifications();
    while Instant::now() < deadline {
        if changes.try_recv().is_ok() {
            let state = player.poll();
            ensure!(state.error.is_none(), "Preview error: {:?}", state.error);
            if accept(&state) {
                return Ok(state);
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    anyhow::bail!("Preview timeout at {} ms", player.poll().position_ms);
}

#[test]
#[ignore = "needs FFmpeg for the fixture and the platform's video playback APIs"]
fn preview_seeks_steps_loops_and_pauses_at_selection_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Silent)?;
    let player = Player::open(path, 160);
    let first = wait_for(&player, |s| s.frame.is_some())?;
    assert!(!first.playing && red(first.frame.as_ref().unwrap()));
    assert!(player.poll().frame.is_none());
    for offset in 0..=1_500 {
        player.seek(offset);
    }
    let seek = wait_for(&player, |s| {
        s.position_ms == 1_500 && s.frame.as_ref().is_some_and(|f| !red(f))
    })?;
    assert!(!seek.playing);
    player.set_volume(0.3);
    player.set_range(500, 1_400, true);
    player.set_playing(true);
    wait_for(&player, |s| {
        s.playing && s.position_ms >= 1_000 && s.frame.as_ref().is_some_and(|f| !red(f))
    })?;
    wait_for(&player, |s| {
        s.playing && (500..1_000).contains(&s.position_ms) && s.frame.as_ref().is_some_and(red)
    })?;
    player.set_muted(true);
    player.set_range(500, 1_200, false);
    wait_for(&player, |s| !s.playing && s.position_ms == 1_200)?;
    player.seek(933);
    wait_for(&player, |s| {
        s.position_ms == 933 && s.frame.as_ref().is_some_and(red)
    })?;
    let changes = player.notifications();
    drop(player);
    assert!(changes.is_closed());
    Ok(())
}
