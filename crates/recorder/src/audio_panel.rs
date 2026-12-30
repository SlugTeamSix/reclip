//! Metering is opt-in while the Audio panel is visible. With it closed,
//! each packet pays one relaxed flag load, no PCM pass and no extra wakeup.
use anyhow::{Result, ensure};
use reclip_core::{AudioLevels, Snapshot, State};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::Sender,
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    Input,
    gallery::Gallery,
    platform::{self, AudioSource},
    session::Session,
};

#[derive(Default)]
pub struct Meter {
    enabled: AtomicBool,
    peak: AtomicU32,
}

impl Meter {
    pub fn enable(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
        self.peak.store(0, Ordering::Relaxed);
    }

    pub fn observe(&self, pcm: &[u8]) {
        if !self.enabled.load(Ordering::Relaxed) || pcm.len() < 2 {
            return;
        }
        let samples = pcm.as_chunks::<2>().0;
        let sum: u64 = samples
            .iter()
            .map(|b| {
                let x = i32::from(i16::from_le_bytes(*b));
                (x * x) as u64
            })
            .sum();
        self.peak
            .fetch_max((sum / samples.len() as u64) as u32, Ordering::Relaxed);
    }

    pub fn read(&self) -> i8 {
        let power = self.peak.swap(0, Ordering::Relaxed);
        if power == 0 {
            -96
        } else {
            (10. * (power as f32 / 1_073_741_824.).log10())
                .round()
                .clamp(-96., 0.) as i8
        }
    }
}

struct InputTest {
    stop: Arc<AtomicBool>,
    meter: Arc<Meter>,
    end: Instant,
}

impl Drop for InputTest {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub struct AudioPanel {
    pub watching: bool,
    test: Option<InputTest>,
    token: u64,
    next: Instant,
    last: AudioLevels,
}

impl Default for AudioPanel {
    fn default() -> Self {
        Self {
            watching: false,
            test: None,
            token: 0,
            next: Instant::now(),
            last: AudioLevels::default(),
        }
    }
}

impl AudioPanel {
    pub fn watch(
        &mut self,
        open: bool,
        state: &mut Snapshot,
        session: Option<&mut Session>,
        tx: &Sender<Input>,
    ) -> Result<()> {
        self.watching = open;
        self.last = AudioLevels::default();
        if let Some(s) = session {
            s.enable_meters(open);
        }
        if open {
            self.refresh(state, tx)?;
        } else {
            self.stop_test(state);
            state.inputs.devices.clear();
            state.inputs.error = None;
            state.sound_apps.apps.clear();
            state.sound_apps.error = None;
        }
        Ok(())
    }

    pub fn list_apps(&self, state: &mut Snapshot, tx: &Sender<Input>) -> Result<()> {
        if !self.watching || state.sound_apps.loading {
            return Ok(());
        }
        let send = tx.clone();
        thread::Builder::new()
            .name("list-apps".into())
            .spawn(move || {
                let _ = send.send(Input::SoundApps(platform::sound_apps()));
            })?;
        state.sound_apps.loading = true;
        state.sound_apps.error = None;
        Ok(())
    }

    pub fn refresh(&self, state: &mut Snapshot, tx: &Sender<Input>) -> Result<()> {
        if !self.watching || state.inputs.loading {
            return Ok(());
        }
        let send = tx.clone();
        thread::Builder::new()
            .name("list-inputs".into())
            .spawn(move || {
                let _ = send.send(Input::Inputs(platform::devices()));
            })?;
        state.inputs.loading = true;
        state.inputs.error = None;
        Ok(())
    }

    pub fn test(&mut self, start: bool, state: &mut Snapshot, tx: &Sender<Input>) -> Result<()> {
        if !start {
            self.stop_test(state);
            return Ok(());
        }
        ensure!(
            self.watching
                && matches!(state.state, State::Idle | State::Paused)
                && state.settings.mic_enabled(),
            "Enable your mic and pause recording before testing the input"
        );
        if self.test.is_some() {
            return Ok(());
        }
        let device = state
            .settings
            .microphone_device
            .as_ref()
            .map(|d| d.id.clone());
        let signal = InputTest {
            stop: Arc::new(AtomicBool::new(false)),
            meter: Arc::new(Meter::default()),
            end: Instant::now() + Duration::from_secs(30),
        };
        signal.meter.enable(true);
        let stop = signal.stop.clone();
        let meter = signal.meter.clone();
        self.token = self.token.wrapping_add(1);
        let token = self.token;
        let send = tx.clone();
        thread::Builder::new()
            .name("input-meter".into())
            .spawn(move || {
                // Only the block power survives. Never send a packet to the replay.
                let result = platform::capture_audio(
                    AudioSource::Microphone,
                    device.as_deref(),
                    &stop,
                    || {},
                    |sound| meter.observe(&sound.pcm),
                );
                let _ = send.send(Input::TestEnded(token, result));
            })?;
        self.test = Some(signal);
        state.inputs.test_error = None;
        state.testing_input = true;
        Ok(())
    }

    pub fn stop_test(&mut self, state: &mut Snapshot) {
        self.test = None;
        state.inputs.test_error = None;
        state.testing_input = false;
    }

    pub fn ended(&mut self, token: u64, state: &mut Snapshot) -> bool {
        if self.token == token && self.test.is_some() {
            self.stop_test(state);
            return true;
        }
        false
    }

    pub fn deadline(&self, recording: bool, scan: Instant) -> Instant {
        if self.watching
            && (recording || self.test.is_some() || self.last != AudioLevels::default())
        {
            self.next.min(scan)
        } else {
            scan
        }
    }

    pub fn update(
        &mut self,
        session: Option<&Session>,
        gallery: Option<&Gallery>,
        state: &mut Snapshot,
    ) {
        let now = Instant::now();
        if !self.watching || now < self.next {
            return;
        }
        self.next = now + Duration::from_millis(100);
        if self.test.as_ref().is_some_and(|t| now >= t.end) {
            self.stop_test(state);
        }
        let mut levels = session.map_or_else(AudioLevels::default, |session| {
            session.read_meters(&state.settings)
        });
        if let Some(test) = &self.test {
            levels.mic_db = test.meter.read();
        }
        if self.last != levels
            && let Some(gallery) = gallery
        {
            gallery.meters(levels);
            self.last = levels;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn meter_sleeps_until_visible_and_returns_to_silence() {
        let meter = Meter::default();
        let half = 16384_i16.to_le_bytes().repeat(480);
        meter.observe(&half);
        assert_eq!(meter.read(), -96);
        meter.enable(true);
        meter.observe(&half);
        meter.observe(&[0; 100]);
        assert_eq!(meter.read(), -6);
        assert_eq!(meter.read(), -96);
        meter.observe(&(-32768_i16).to_le_bytes().repeat(4800));
        assert_eq!(meter.read(), 0);
        meter.observe(&half);
        meter.enable(false);
        assert_eq!(meter.read(), -96);
    }
    #[test]
    fn a_late_worker_cannot_end_the_new_test_and_timeout_releases_the_input() {
        let stop = Arc::new(AtomicBool::new(false));
        let mut panel = AudioPanel {
            watching: true,
            token: 5,
            test: Some(InputTest {
                stop: stop.clone(),
                meter: Arc::new(Meter::default()),
                end: Instant::now(),
            }),
            ..AudioPanel::default()
        };
        let mut state = Snapshot {
            testing_input: true,
            ..Snapshot::default()
        };
        assert!(!panel.ended(4, &mut state));
        assert!(state.testing_input && !stop.load(Ordering::Acquire));
        panel.update(None, None, &mut state);
        assert!(!state.testing_input && stop.load(Ordering::Acquire));
        assert!(!panel.ended(5, &mut state));
        let later = Instant::now() + Duration::from_secs(60);
        assert_eq!(panel.deadline(false, later), later);
    }

    #[test]
    fn no_background_timer_or_input_when_panel_closed() {
        let mut panel = AudioPanel::default();
        let later = Instant::now() + Duration::from_secs(60);
        assert_eq!(panel.deadline(true, later), later);
        let mut state = Snapshot::default();
        let (tx, _) = std::sync::mpsc::channel();
        assert!(panel.test(true, &mut state, &tx).is_err());
        panel.watching = true;
        assert_eq!(panel.deadline(false, later), later);
        assert!(panel.deadline(true, later) < later);
        state.settings.microphone = false;
        assert!(panel.test(true, &mut state, &tx).is_err());
        assert!(!state.testing_input);
    }
}
