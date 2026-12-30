use crate::{
    Input, platform,
    replay::{Picture, Replay},
    selection,
};
use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use reclip_core::{Audio, GameWindow, Quality, Settings, State};
use reclip_video::{CaptureBorder, EncoderSettings, Event, Target};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub struct Session {
    pub id: u64,
    pub window: GameWindow,
    pub replay: Arc<Mutex<Replay>>,
    quality: Quality,
    audio: Audio,
    stop: Arc<AtomicBool>,
    video: Option<JoinHandle<()>>,
}

impl Session {
    pub fn matches(&self, window: &GameWindow, settings: &Settings) -> bool {
        self.quality == settings.quality
            && self.audio == settings.audio
            && selection::same(&self.window, window)
    }

    pub fn start(
        id: u64,
        window: GameWindow,
        settings: &Settings,
        border: CaptureBorder,
        tx: Sender<Input>,
    ) -> Result<Self> {
        let target = Target {
            hwnd: window.hwnd,
            pid: window.pid,
        };
        let game = selection::label(&window);
        let (max_height, fps, bitrate) = settings.quality.parameters();
        let profile = EncoderSettings {
            max_height,
            fps,
            bitrate,
        };
        let scope = settings.audio;
        let stop = Arc::new(AtomicBool::new(false));
        let replay = Arc::new(Mutex::new(Replay::new(settings.buffer_seconds)));
        let ring = replay.clone();
        let flag = stop.clone();

        let video = thread::Builder::new()
            .name("window-capture".into())
            .spawn(move || {
                let control = tx.clone();
                let cancelled = flag.clone();
                let mut audio_started = false;
                let handler = move |event| {
                    if cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    match event {
                        Event::BorderChanged { hidden, applied } => {
                            let _ = control.send(Input::BorderChanged(id, hidden, applied));
                        }
                        Event::Started {
                            encoder,
                            hardware,
                            width,
                            height,
                            fps,
                        } => {
                            ring.lock().start(width, height);
                            let state = State::Recording {
                                game: game.clone(),
                                encoder,
                                hardware,
                                width,
                                height,
                                fps,
                            };
                            let _ = control.send(Input::Started(id, state));
                            if !audio_started && scope != Audio::Off {
                                audio_started = true;
                                if let Err(e) = start_audio(
                                    id,
                                    target.pid,
                                    scope,
                                    cancelled.clone(),
                                    Arc::downgrade(&ring),
                                    control.clone(),
                                ) {
                                    let _ = control.send(Input::Audio(id, Some(e.to_string())));
                                }
                            }
                        }
                        Event::Packet {
                            pts_100ns,
                            duration_100ns,
                            key,
                            data,
                        } => {
                            ring.lock().push_picture(Picture {
                                pts: pts_100ns,
                                duration: duration_100ns,
                                key,
                                data,
                            });
                        }
                    }
                };
                let result = catch_unwind(AssertUnwindSafe(|| {
                    reclip_video::run(target, profile, flag.clone(), border, handler)
                }))
                .unwrap_or_else(|_| Err(anyhow!("Video capture stopped unexpectedly")));
                flag.store(true, Ordering::Release);
                let _ = tx.send(Input::Ended(id, result));
            })?;
        Ok(Self {
            id,
            window,
            replay,
            quality: settings.quality,
            audio: scope,
            stop,
            video: Some(video),
        })
    }

    pub fn cancel(&mut self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn finished(&self) -> bool {
        self.video.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn join(mut self) {
        self.cancel();
        if let Some(thread) = self.video.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn start_audio(
    id: u64,
    pid: u32,
    scope: Audio,
    stop: Arc<AtomicBool>,
    replay: Weak<Mutex<Replay>>,
    tx: Sender<Input>,
) -> Result<()> {
    thread::Builder::new()
        .name("loopback".into())
        .spawn(move || {
            let mut failures = 0;
            while !stop.load(Ordering::Acquire) {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    platform::capture_audio(pid, scope, &stop, |sound| {
                        // Device activation and waits can outlive this session.
                        // Never pin its entire video history on the audio thread.
                        let Some(replay) = replay.upgrade() else {
                            return;
                        };
                        if failures > 0 {
                            let _ = tx.send(Input::Audio(id, None));
                            failures = 0;
                        }
                        replay.lock().push_sound(sound);
                    })
                }))
                .unwrap_or_else(|_| Err(anyhow!("Audio capture stopped unexpectedly")));
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let Err(error) = result else {
                    break;
                };
                failures += 1;
                let _ = tx.send(Input::Audio(id, Some(format!("No audio · {error}"))));
                if failures >= 3 {
                    break;
                }
                // Give an unplugged/replaced output endpoint time to settle.
                for _ in 0..20 {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        })?;
    Ok(())
}
