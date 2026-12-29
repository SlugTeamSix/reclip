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

use super::{
    Frame, Info,
    export::{Codec, Encoding},
};

pub(super) type Source = std::path::PathBuf;

pub(super) fn available(codec: Codec) -> Result<()> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-codecs"])
        .output()
        .context("Can't query local FFmpeg codecs")?;
    ensure!(output.status.success(), "FFmpeg could not list codecs");
    check_listing(codec, &String::from_utf8_lossy(&output.stdout))
}

fn check_listing(codec: Codec, listing: &str) -> Result<()> {
    let encoder = match codec {
        Codec::Hevc => "libx265",
        Codec::Av1 => "libsvtav1",
    };
    let supported = listing.lines().any(|line| {
        let mut fields = line.split_ascii_whitespace();
        fields.next().is_some_and(|flags| flags.starts_with("DEV"))
            && fields
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(codec.name()))
            && fields.any(|word| word.trim_end_matches(')') == encoder)
    });
    ensure!(
        supported,
        "FFmpeg needs {encoder} and a compatible {} decoder",
        codec.name()
    );
    Ok(())
}

#[test]
fn codec_listing_requires_decode_and_the_exact_software_encoder() {
    let listings = [
        (
            " DEV.L. hevc HEVC (encoders: libx265 hevc_nvenc)",
            Codec::Hevc,
        ),
        (
            " DEV.L. av1 AV1 (encoders: libaom-av1 libsvtav1)",
            Codec::Av1,
        ),
    ];
    for (line, codec) in listings {
        assert!(check_listing(codec, line).is_ok());
        assert!(check_listing(codec, &line.replace("DEV", ".EV")).is_err());
        assert!(check_listing(codec, &line.replace("DEV", "D.V")).is_err());
        assert!(check_listing(codec, &line.replace("lib", "other-lib")).is_err());
    }
}

pub(super) fn open(path: &Path, expected: Option<Codec>) -> Result<(Info, Source)> {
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
    if let Some(codec) = expected {
        codec.verify(
            video["codec_name"]
                .as_str()
                .context("Missing video codec")?,
        )?;
        ensure!(
            doc["format"]["format_name"]
                .as_str()
                .is_some_and(|name| name.split(',').any(|format| format == "mp4")),
            "Expected an MP4 container"
        );
    }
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
            audio_tracks: streams
                .iter()
                .filter(|s| s["codec_type"] == "audio")
                .count()
                .try_into()?,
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
    control: &super::ExportControl,
    mut progress: impl FnMut(u8),
) -> Result<()> {
    let ms = range.end - range.start;
    let mut cmd = ffmpeg();
    cmd.args(["-ss", &seconds(range.start)]);
    // A frame at 966.67 ms is shown as 967 ms. For a cut away from
    // zero, accurate input seeking would discard it before the filters
    // get a chance to round. Keep the seek preroll until the trim filter
    // and remove it separately for audio, without any audio tolerance.
    let rate = if range.start > 0 {
        cmd.arg("-noaccurate_seek");
        format!(
            "trim=start=-0.0005:end={},fps={:.6}:start_time=0",
            seconds(ms),
            encoding.fps
        )
    } else {
        format!("fps={:.6}", encoding.fps)
    };
    cmd.arg("-i").arg(std::path::absolute(path)?).args([
        "-t",
        &seconds(ms),
        "-map",
        "0:v:0",
        "-map",
        "0:a:0?",
        "-map_metadata",
        "-1",
        // Drop excess frames before scaling on 60 -> 30 fps exports.
        "-vf",
        &format!(
            "{rate}:eof_action=pass,scale={}:{}:flags=bicubic",
            encoding.width, encoding.height
        ),
    ]);
    match encoding.codec {
        None => cmd.args(["-c:v", "libx264", "-preset", "veryfast"]),
        Some(Codec::Hevc) => cmd.args([
            "-c:v",
            "libx265",
            "-preset",
            "fast",
            "-g",
            "250",
            "-x265-params",
            "pools=2:frame-threads=1:log-level=error",
            "-tag:v",
            "hvc1",
        ]),
        // The SVT library otherwise prints its configuration independently
        // of FFmpeg's error-only log level on every export.
        Some(Codec::Av1) => cmd.env("SVT_LOG", "1").args([
            "-c:v",
            "libsvtav1",
            "-preset",
            "8",
            "-g",
            "250",
            "-svtav1-params",
            "lp=2",
        ]),
    };
    cmd.args([
        "-threads",
        "2",
        "-b:v",
        &encoding.video_bps.to_string(),
        "-pix_fmt",
        "yuv420p",
    ]);
    if encoding.audio_bps > 0 {
        if encoding.codec.is_some() {
            cmd.args(["-ac", "2"]);
        }
        if range.start > 0 {
            cmd.args(["-af", "atrim=start=0"]);
        }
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
    control.check()?;
    let mut child = Process(
        cmd.args(["-movflags", "+faststart", "-progress", "pipe:1", "-y"])
            .arg(std::path::absolute(output)?)
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let out = child.0.stdout.take().expect("progress piped");
    for line in BufReader::new(out).lines().map_while(Result::ok) {
        // Dropping Process also terminates and reaps this child on cancel.
        control.check()?;
        if let Some(us) = line
            .strip_prefix("out_time_us=")
            .and_then(|s| s.parse::<u64>().ok())
        {
            progress((us / 10 / ms).min(100) as u8);
        }
    }
    ensure!(
        child.0.wait()?.success(),
        "FFmpeg could not encode this clip"
    );
    Ok(())
}

use std::{
    io::{ErrorKind, Read},
    process::Child,
    time::{Duration, Instant},
};

use super::player::{Playback, Worker};

/// Stop and reap development processes on pause, seek, clip switch, cancel or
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
    if !info.has_audio() || cursor.muted || cursor.volume == 0.0 {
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
    let mut size = size;
    let mut first = true;
    let fps = info.fps.min(30.0);
    loop {
        let request = worker.take();
        if request.closed {
            return Ok(());
        }
        let old = cursor;
        let resize = request.preview_width.map(|width| info.preview_size(width));
        let seek = cursor.apply(request);
        if let Some(next) = resize
            && next != size
        {
            first |= next.0 > size.0;
            size = next;
            running = None;
        }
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
