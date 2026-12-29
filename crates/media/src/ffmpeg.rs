//! Non-Windows development backend. No commands are invoked from the packaged
//! Windows gallery. Local FFmpeg lets us exercise the UI and export pipeline in
//! development without a Windows GPU or game capture session.
use std::{
    io::{BufRead, BufReader},
    ops::Range,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::{Frame, Info, export::Encoding};

pub(super) type Source = std::path::PathBuf;

pub(super) fn open(path: &Path) -> Result<(Info, Source)> {
    let path = std::path::absolute(path)?;
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_streams",
            "-show_format",
            "-of",
            "json",
        ])
        .arg(&path)
        .output()
        .context("Install ffprobe for non-Windows development")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc: Value = serde_json::from_slice(&output.stdout)?;
    let streams = doc["streams"].as_array().context("No streams")?;
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .context("No video stream")?;
    let duration = video["duration"]
        .as_str()
        .or_else(|| doc["format"]["duration"].as_str())
        .context("No duration")?
        .parse::<f64>()?;
    let fps = video["avg_frame_rate"]
        .as_str()
        .and_then(|s| s.split_once('/'))
        .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?))
        .unwrap_or(30.0);
    Ok((
        Info {
            duration_ms: (duration * 1000.0).round() as u64,
            width: video["width"].as_u64().unwrap_or(0) as u32,
            height: video["height"].as_u64().unwrap_or(0) as u32,
            fps,
            bytes: 0,
            has_audio: streams.iter().any(|s| s["codec_type"] == "audio"),
        },
        path,
    ))
}

fn ffmpeg() -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        "2",
        "-filter_threads",
        "1",
    ]);
    cmd
}

fn seconds(ms: u64) -> String {
    format!("{:.6}", ms as f64 / 1000.0)
}

fn decode(path: &Path, ms: u64, (w, h): (u32, u32), info: &Info) -> Command {
    // Accurate input seeking drops any frames preceding -ss. Compensate for
    // fractional source frame timestamps rounded to integer milliseconds.
    let target = ms.min(
        info.duration_ms
            .saturating_sub((1000.0 / info.fps).round() as u64),
    );
    let mut cmd = ffmpeg();
    cmd.args(["-ss", &seconds(target.saturating_sub(1)), "-i"])
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-vf",
            &format!("scale={w}:{h}:flags=bilinear"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgra",
            "-threads",
            "1",
        ]);
    cmd
}

pub(super) fn thumbnails(
    path: &Path,
    times: &[u64],
    (width, height): (u32, u32),
    info: &Info,
    _keyframe: bool,
) -> Result<Vec<Frame>> {
    times
        .iter()
        .map(|&t| {
            let output = decode(path, t, (width, height), info)
                .args(["-frames:v", "1", "pipe:1"])
                .output()?;
            ensure!(
                output.status.success() && output.stdout.len() == (width * height * 4) as usize,
                "Can't decode frame at {t} ms. {}",
                String::from_utf8_lossy(&output.stderr)
            );
            Ok(Frame {
                width,
                height,
                bgra: output.stdout,
            })
        })
        .collect()
}

pub(super) fn render(
    path: &Path,
    output: &Path,
    range: Range<u64>,
    encoding: &Encoding,
    mut progress: impl FnMut(u8),
) -> Result<()> {
    let ms = range.end - range.start;
    let mut cmd = ffmpeg();
    cmd.args(["-ss", &seconds(range.start), "-i"])
        .arg(std::path::absolute(path)?)
        .args([
            "-t",
            &seconds(ms),
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-map_metadata",
            "-1",
            "-vf",
            &format!("scale={}:{}:flags=bicubic", encoding.width, encoding.height),
            "-r",
            &format!("{:.6}", encoding.fps),
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-threads",
            "2",
            "-b:v",
            &encoding.video_bps.to_string(),
            "-pix_fmt",
            "yuv420p",
        ]);
    if encoding.audio_bps > 0 {
        cmd.args([
            "-c:a",
            "aac",
            "-b:a",
            &encoding.audio_bps.to_string(),
            "-ar",
            "48000",
        ]);
    } else {
        cmd.arg("-an");
    }
    let mut child = cmd
        .args(["-movflags", "+faststart", "-progress", "pipe:1", "-y"])
        .arg(std::path::absolute(output)?)
        .stdout(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().expect("progress piped");
    for line in BufReader::new(out).lines().map_while(Result::ok) {
        if let Some(us) = line
            .strip_prefix("out_time_us=")
            .and_then(|s| s.parse::<u64>().ok())
        {
            progress((us / 10 / ms).min(100) as u8);
        }
    }
    ensure!(child.wait()?.success(), "FFmpeg could not encode this clip");
    Ok(())
}

use std::{
    io::{ErrorKind, Read},
    process::Child,
    time::{Duration, Instant},
};

use super::player::{Playback, Worker};

/// Stop and reap both development processes on pause, seek, clip switch or
/// error. Keep stderr separate from the gallery's command protocol.
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Running {
    video: Process,
    audio: Option<Process>,
    start: Instant,
    offset: u64,
    next: u64,
}

fn audio(path: &Path, info: &Info, cursor: &Playback) -> Option<Process> {
    if !info.has_audio || cursor.muted || cursor.volume == 0.0 {
        return None;
    }
    // ffplay is optional in a headless development environment.
    Command::new("ffplay")
        .args([
            "-nostats",
            "-loglevel",
            "quiet",
            "-nodisp",
            "-vn",
            "-autoexit",
            "-ss",
            &seconds(cursor.position),
            "-t",
            &seconds(cursor.end.saturating_sub(cursor.position)),
            "-volume",
            &(cursor.volume * 100.0).round().to_string(),
        ])
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .ok()
        .map(Process)
}

fn read_frame(child: &mut Process, (width, height): (u32, u32)) -> Result<Option<Frame>> {
    let mut bgra = vec![0; (width * height * 4) as usize];
    let pipe = child.0.stdout.as_mut().expect("video piped");
    match pipe.read_exact(&mut bgra) {
        Ok(()) => Ok(Some(Frame {
            width,
            height,
            bgra,
        })),
        Err(err) if err.kind() == ErrorKind::UnexpectedEof && child.0.wait()?.success() => Ok(None),
        Err(err) => Err(err).context("Can't decode the preview"),
    }
}

pub(super) fn play(path: &Path, info: &Info, size: (u32, u32), worker: &Worker) -> Result<()> {
    let path = std::path::absolute(path)?;
    let mut cursor = Playback::new(info.duration_ms);
    let mut running: Option<Running> = None;
    let mut first = true;
    let fps = info.fps.min(30.0);
    loop {
        let request = worker.take();
        if request.closed {
            return Ok(());
        }
        let old = cursor;
        let seek = cursor.apply(request);
        if seek || !cursor.playing {
            running = None;
        }
        if !cursor.playing {
            let frame = if first || seek {
                thumbnails(&path, &[cursor.position], size, info, false)?.pop()
            } else {
                None
            };
            first = false;
            worker.publish(&cursor, frame);
            worker.wait(None);
            continue;
        }
        first = false;
        let Some(run) = running.as_mut() else {
            let mut video = Process(
                decode(&path, cursor.position, size, info)
                    .args(["-r", &format!("{fps:.6}"), "-fps_mode", "cfr", "pipe:1"])
                    .stdout(Stdio::piped())
                    .spawn()?,
            );
            let frame = read_frame(&mut video, size)?.context("No video frame at this position")?;
            running = Some(Running {
                video,
                audio: audio(&path, info, &cursor),
                start: Instant::now(),
                offset: cursor.position,
                next: 1,
            });
            worker.publish(&cursor, Some(frame));
            continue;
        };
        if old.muted != cursor.muted || old.volume != cursor.volume || old.end != cursor.end {
            run.audio = audio(&path, info, &cursor);
        }
        let frame_ms = (run.next as f64 * 1000.0 / fps).round() as u64;
        let position = (run.offset + frame_ms).min(cursor.end);
        let delay =
            Duration::from_millis(position - run.offset).saturating_sub(run.start.elapsed());
        if !delay.is_zero() {
            worker.wait(Some(delay));
            continue;
        }
        let frame = if position < cursor.end {
            read_frame(&mut run.video, size)?
        } else {
            None
        };
        run.next += 1;
        if cursor.advance(position, frame.is_none()) {
            running = None;
        }
        worker.publish(&cursor, frame);
    }
}
