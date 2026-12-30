//! Optional interactive test for the user's PC. Capture a window we own, run
//! through the normal audio, encoder, replay and MP4 code, and show the result.
//! This never enumerates games, registers F8, or changes settings.
use crate::{Input, config, mux, session::Session};
use anyhow::{Context, Result, bail};
use chrono::Local;
use reclip_core::{Audio, GameWindow, State, library};
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*, Graphics::Gdi::*, Media::Audio::*, System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const LENGTH_MS: u64 = 5000;

pub fn run() -> Result<()> {
    let mut settings = config::load(&config::location()?)?.settings;
    config::check_folder(&settings.folder)?;
    // Even if the user normally captures all apps, don't mix unrelated
    // conversations into a diagnostic. Respect their audio-off preference.
    if settings.audio != Audio::Off {
        settings.audio = Audio::Game;
    }
    let window = CheckWindow::open()?;
    let target = GameWindow {
        hwnd: window.0 as u64,
        pid: std::process::id(),
        title: "Recording check".into(),
        exe: "reclip.exe".into(),
    };
    let (tx, rx) = mpsc::channel();
    let border = reclip_video::CaptureBorder::default();
    if settings.hide_capture_border {
        let capture = border.clone();
        // Keep the diagnostic window pumping even if Windows prompts again.
        let _ = thread::Builder::new()
            .name("border-access".into())
            .spawn(move || {
                capture.apply(reclip_video::CaptureBorder::request_access());
            });
    }
    let session = Session::start(1, target, &settings, border, tx)?;
    let started = Instant::now();
    let mut video = String::new();
    let mut audio = None;
    let mut tone = None;
    let result = loop {
        if !window.pump(started.elapsed()) {
            break Ok(None);
        }
        let mut failure = None;
        for event in rx.try_iter() {
            match event {
                Input::Started(
                    _,
                    State::Recording {
                        encoder,
                        width,
                        height,
                        fps,
                        hardware,
                        ..
                    },
                ) => {
                    let mode = if hardware { "Hardware" } else { "Software" };
                    video = format!("{mode} · {encoder}\n{width} × {height} · target {fps} fps");
                }
                Input::Audio(_, error) => audio = error,
                Input::Ended(_, outcome) => {
                    failure = Some(
                        outcome
                            .err()
                            .unwrap_or_else(|| anyhow::anyhow!("Capture ended early")),
                    )
                }
                _ => {}
            }
        }
        if let Some(error) = failure {
            break Err(error);
        }
        let elapsed = session.replay.lock().buffered_ms();
        if elapsed >= 1500 && tone.is_none() && settings.audio == Audio::Game {
            tone = Some(thread::spawn(play_tone));
        }
        if elapsed >= LENGTH_MS {
            break Ok(session.replay.lock().snapshot());
        }
        if started.elapsed() > Duration::from_secs(25) {
            break Err(anyhow::anyhow!(
                "Timed out waiting for five seconds of video. Keep the test window visible and try again."
            ));
        }
        thread::sleep(Duration::from_millis(15));
    };
    session.join();
    drop(window);
    let played = tone.is_some_and(|thread| thread.join().unwrap_or(false));
    let Some(clip) = result.context("Reclip recording check failed")? else {
        return Ok(());
    };
    let signal = clip.sounds.iter().any(|s| {
        s.pcm
            .as_chunks::<2>()
            .0
            .iter()
            .any(|b| i16::from_le_bytes(*b).unsigned_abs() > 32)
    });
    let sound = if settings.audio == Audio::Off {
        "Audio disabled".to_owned()
    } else if signal {
        "Test sound captured".to_owned()
    } else if !played {
        "Could not play the test sound. Check the default sound device.".to_owned()
    } else {
        audio.unwrap_or_else(|| {
            "No sound detected. Check Windows audio output and process loopback support.".to_owned()
        })
    };
    let longest = clip
        .pictures
        .windows(2)
        .map(|pair| pair[1].pts.saturating_sub(pair[0].pts))
        .max()
        .unwrap_or(0);
    let total = clip.pictures.len();
    let saving = Instant::now();
    let path = mux::save(clip, &settings.folder, "Reclip check", Local::now())?;
    let save_ms = saving.elapsed().as_millis();
    let file = std::fs::File::open(&path)?;
    let len = file.metadata()?.len();
    let header = mp4::Mp4Reader::read_header(file, len).context("Cannot reopen the test MP4")?;
    if header.duration() < Duration::from_secs(4) {
        bail!("The test clip was unexpectedly short.");
    }
    let track = header
        .tracks()
        .get(&1)
        .context("Missing test video track")?;
    let encoding = crate::check_stats::video_summary(track)?;
    let count = track.sample_count() as usize;
    if count != total {
        bail!("The saved test clip is missing video frames.");
    }
    let fps = count as f64 / track.duration().as_secs_f64();
    let gap_ms = longest as f64 / 10_000.;
    let mb = len as f64 / 1_000_000.;
    let summary = format!(
        "Saved a five-second test clip\n\n{video}\n{encoding}\n\
         {count} frames · {fps:.1} fps average · longest gap {gap_ms:.1} ms\n\
         {sound}\n{mb:.1} MB · saved in {save_ms} ms\n\n{}\n\nShow the clip in Explorer?",
        path.display()
    );
    let text: Vec<u16> = summary.encode_utf16().chain([0]).collect();
    if unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            w!("Reclip recording check"),
            MB_YESNO | MB_ICONINFORMATION,
        )
    } == IDYES
    {
        library::reveal(&path)?;
    }
    Ok(())
}

struct CheckWindow(HWND);

impl CheckWindow {
    fn open() -> io::Result<Self> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(paint),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("Reclip.RecordingCheck"),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
            let hwnd = CreateWindowExW(
                0,
                class.lpszClassName,
                w!("Reclip recording check · Keep this window visible"),
                WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                960,
                540,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(hwnd))
        }
    }

    fn pump(&self, elapsed: Duration) -> bool {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if IsWindow(self.0) == 0 {
                return false;
            }
            SetWindowLongPtrW(self.0, GWLP_USERDATA, elapsed.as_millis() as isize);
            InvalidateRect(self.0, null(), 0);
            UpdateWindow(self.0);
        }
        true
    }
}

impl Drop for CheckWindow {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn paint(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let time = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
        let fill = |rect, color| {
            let brush = CreateSolidBrush(color);
            FillRect(dc, &rect, brush);
            DeleteObject(brush);
        };
        fill(area, 0x101010);
        let left = (time % 2000) as i32 * (area.right - 68) / 2000;
        fill(
            RECT {
                left,
                right: left + 68,
                top: 0,
                bottom: area.bottom,
            },
            0x4785ff,
        );
        // A shifting stripe and elapsed counter make dropped frames visible.
        let title: Vec<u16> = format!("RECLIP     {:02}.{:03} s", time / 1000, time % 1000)
            .encode_utf16()
            .collect();
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xffffff);
        let font = CreateFontW(
            -36,
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            w!("Segoe UI"),
        );
        let previous = SelectObject(dc, font);
        DrawTextW(
            dc,
            title.as_ptr(),
            title.len() as i32,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, previous);
        DeleteObject(font);
        EndPaint(hwnd, &ps);
        0
    }
}

// Quiet mono calibration pulse. SND_SYNC keeps the WAV allocation alive.
fn play_tone() -> bool {
    let count = 12_000u32;
    let length = count * size_of::<i16>() as u32;
    let mut wave = Vec::with_capacity(44 + length as usize);
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + length).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wave.extend_from_slice(&48000u32.to_le_bytes());
    wave.extend_from_slice(&96000u32.to_le_bytes());
    wave.extend_from_slice(b"\x02\0\x10\0data");
    wave.extend_from_slice(&length.to_le_bytes());
    for i in 0..count {
        let fade = i.min(count - 1 - i).min(480) as f32 / 480.0;
        let sample = ((std::f32::consts::TAU * i as f32 / 80.).sin() * 2200. * fade) as i16;
        wave.extend_from_slice(&sample.to_le_bytes());
    }
    unsafe {
        PlaySoundW(
            wave.as_ptr().cast(),
            null_mut(),
            SND_SYNC | SND_MEMORY | SND_NODEFAULT,
        ) != 0
    }
}
