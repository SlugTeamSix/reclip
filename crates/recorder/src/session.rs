use crate::{
    Input,
    audio_panel::Meter,
    platform,
    platform::AudioSource,
    replay::{Picture, Replay},
    selection,
};
use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use reclip_core::{Audio, GameWindow, MicStatus, Quality, Settings, State};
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
    mic_stop: Option<Arc<AtomicBool>>,
    game_meter: Arc<Meter>,
    mic_meter: Arc<Meter>,
    meter_enabled: bool,
    mic_device: Option<String>,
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
        let game_meter = Arc::new(Meter::default());
        let meter = game_meter.clone();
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
                            if !audio_started
                                && let Some(source) = AudioSource::playback(scope, target.pid)
                            {
                                audio_started = true;
                                if let Err(e) = start_audio(
                                    id,
                                    source,
                                    None,
                                    meter.clone(),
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
            mic_stop: None,
            game_meter,
            mic_meter: Arc::new(Meter::default()),
            meter_enabled: false,
            mic_device: settings.microphone_device.as_ref().map(|d| d.id.clone()),
        })
    }

    pub fn enable_meters(&mut self, enabled: bool) {
        self.meter_enabled = enabled;
        self.game_meter.enable(enabled);
        self.mic_meter.enable(enabled);
    }

    pub fn read_meters(&self) -> reclip_core::AudioLevels {
        reclip_core::AudioLevels {
            game_db: self.game_meter.read(),
            mic_db: self.mic_meter.read(),
        }
    }

    pub fn select_microphone(&mut self, id: Option<String>, tx: &Sender<Input>) {
        if id != self.mic_device {
            // No samples from the previously selected endpoint in a new save.
            self.set_microphone(false, tx);
            self.mic_device = id;
        }
    }

    // Only called after the video session starts. Repeated Started events
    // (e.g. a window resize) must not start a second copy of the microphone.
    pub fn set_microphone(&mut self, enabled: bool, tx: &Sender<Input>) -> Option<MicStatus> {
        if !enabled {
            if let Some(stop) = self.mic_stop.take() {
                stop.store(true, Ordering::Release);
                self.replay.lock().clear_mic();
                // A late callback from the old device cannot reach the new meter.
                self.mic_meter = Arc::new(Meter::default());
                self.mic_meter.enable(self.meter_enabled);
            }
            return Some(MicStatus::Inactive);
        }
        if self.mic_stop.is_some() || self.stop.load(Ordering::Acquire) {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let result = start_audio(
            self.id,
            AudioSource::Microphone,
            self.mic_device.clone(),
            self.mic_meter.clone(),
            stop.clone(),
            Arc::downgrade(&self.replay),
            tx.clone(),
        );
        self.mic_stop = Some(stop);
        Some(match result {
            Ok(()) => MicStatus::Starting,
            Err(error) => MicStatus::Unavailable(format!("Mic unavailable · {error}")),
        })
    }

    pub fn current_mic(&self, stop: &Arc<AtomicBool>) -> bool {
        self.mic_stop
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, stop))
    }

    pub fn cancel(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(stop) = self.mic_stop.take() {
            stop.store(true, Ordering::Release);
        }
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
    source: AudioSource,
    device: Option<String>,
    meter: Arc<Meter>,
    stop: Arc<AtomicBool>,
    replay: Weak<Mutex<Replay>>,
    tx: Sender<Input>,
) -> Result<()> {
    let mic = source == AudioSource::Microphone;
    thread::Builder::new()
        .name(if mic { "microphone" } else { "loopback" }.into())
        .spawn(move || {
            let report = |error: Option<String>| {
                let message = match source {
                    AudioSource::Microphone => Input::Microphone(
                        id,
                        stop.clone(),
                        error.map_or(MicStatus::Live, MicStatus::Unavailable),
                    ),
                    _ => Input::Audio(id, error),
                };
                let _ = tx.send(message);
            };
            let mut failures = 0_u32;
            while !stop.load(Ordering::Acquire) {
                let result = catch_unwind(AssertUnwindSafe(|| {
                    platform::capture_audio(
                        source,
                        device.as_deref(),
                        &stop,
                        || report(None),
                        |sound| {
                            // Device activation and waits can outlive this session.
                            // Never pin its entire video history on the audio thread.
                            let Some(replay) = replay.upgrade() else {
                                return;
                            };
                            failures = 0;
                            meter.observe(&sound.pcm);
                            // Serialize the final cancellation check with clear_mic.
                            // Even a pending callback cannot restore muted audio.
                            let mut replay = replay.lock();
                            if !stop.load(Ordering::Acquire) {
                                if mic {
                                    replay.push_mic(sound);
                                } else {
                                    replay.push_sound(sound);
                                }
                            }
                        },
                    )
                }))
                .unwrap_or_else(|_| Err(anyhow!("Audio capture stopped unexpectedly")));
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let Err(error) = result else {
                    break;
                };
                failures = failures.saturating_add(1);
                let issue = match source {
                    AudioSource::Game(_) => "Game audio unavailable",
                    AudioSource::System => "App audio unavailable",
                    AudioSource::Microphone => {
                        "Mic unavailable. Check your Windows input device and microphone access"
                    }
                };
                report(Some(format!("{issue} · {error}")));
                if !mic && failures >= 3 {
                    break;
                }
                // An absent mic or a denied permission can recover mid-game.
                // Back off after two quick retries. Reopening it must not
                // require toggling mute and erasing the earlier conversation.
                let delay = if failures >= 3 { 150 } else { 20 };
                for _ in 0..delay {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        })?;
    Ok(())
}
