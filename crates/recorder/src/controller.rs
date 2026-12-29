//! The recorder is the single owner of game selection, preferences and saves.
//! Capture threads never wait for the gallery, storage, or a user interaction.
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender},
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, ensure};
use chrono::{DateTime, Local};
use reclip_core::{Command, GameWindow, MAX_SECONDS, MIN_SECONDS, Snapshot, State, library};

use crate::{
    Input,
    config::{self, Preferences},
    gallery::Gallery,
    mux,
    platform::{self, Tray},
    replay::Clip,
    selection::{self, Desktop},
    session::Session,
};

struct Save {
    clip: Clip,
    folder: PathBuf,
    game: String,
    when: DateTime<Local>,
}

struct Retry {
    window: GameWindow,
    time: Instant,
    message: String,
}

struct Controller {
    tx: Sender<Input>,
    writer: SyncSender<Save>,
    tray: Tray,
    gallery: Option<Gallery>,
    sent: Option<Snapshot>,
    config_path: PathBuf,
    state: Snapshot,
    paused: bool,
    manual: Option<GameWindow>,
    desktop: Desktop,
    last_scan: Instant,
    next_id: u64,
    session: Option<Session>,
    stopping: Option<Session>,
    retry: Option<Retry>,
    audio_issue: Option<String>,
    settings_issue: Option<String>,
    notice_until: Instant,
    background_alert: Option<String>,
    saves: usize,
}

pub fn run(tx: Sender<Input>, rx: Receiver<Input>, tray: Tray, background: bool) -> Result<()> {
    let path = config::location()?;
    let (pref, mut settings_issue) = match config::load(&path) {
        Ok(pref) => (pref, None),
        Err(error) => (
            Preferences {
                paused: true,
                ..Default::default()
            },
            Some(format!("{error}. Paused until you choose Resume.")),
        ),
    };
    if let Err(error) = config::check_folder(&pref.settings.folder) {
        settings_issue = Some(error.to_string());
    }
    let (writer, requests) = mpsc::sync_channel::<Save>(1);
    let sender = tx.clone();
    let worker = thread::Builder::new()
        .name("mp4-writer".into())
        .spawn(move || {
            platform::writer_priority();
            for job in requests {
                let result = std::panic::catch_unwind(|| {
                    mux::save(&job.clip, &job.folder, &job.game, job.when)
                })
                .unwrap_or_else(|_| Err(anyhow!("The MP4 writer stopped unexpectedly")));
                let _ = sender.send(Input::Saved(result));
            }
        })?;
    let mut app = Controller {
        tx,
        writer,
        tray,
        gallery: None,
        sent: None,
        config_path: path,
        state: Snapshot {
            settings: pref.settings,
            ..Default::default()
        },
        paused: pref.paused,
        manual: None,
        desktop: Desktop::default(),
        last_scan: Instant::now(),
        next_id: 0,
        session: None,
        stopping: None,
        retry: None,
        audio_issue: None,
        settings_issue,
        notice_until: Instant::now(),
        background_alert: None,
        saves: 0,
    };
    if !background {
        app.open()?;
    }
    app.tick();
    app.publish();
    let mut scan_at = Instant::now() + app.interval();
    loop {
        match rx.recv_timeout(scan_at.saturating_duration_since(Instant::now())) {
            Ok(Input::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(input) => {
                if let Err(error) = app.handle(input) {
                    app.notice(format!("{error:#}"), true);
                }
                if !cfg!(windows) && app.gallery.is_none() {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        if Instant::now() >= scan_at {
            app.timer();
            scan_at = Instant::now() + app.interval();
        } else {
            scan_at = scan_at.min(Instant::now() + app.interval());
        }
        app.publish();
    }

    if let Some(gallery) = app.gallery.take() {
        gallery.close();
    }
    if let Some(session) = app.session.take() {
        session.join();
    }
    if let Some(session) = app.stopping.take() {
        session.join();
    }
    // Close the queue, letting a just-saved clip finish even if Quit followed F8.
    drop(app.writer);
    let _ = worker.join();
    for input in rx.try_iter() {
        if let Input::Saved(Err(error)) = input {
            platform::show_error(&format!("Could not save a pending clip: {error:#}"));
        }
    }
    Ok(())
}

impl Controller {
    fn interval(&self) -> Duration {
        if self.stopping.is_some() {
            return Duration::from_millis(80);
        }
        if self.gallery.is_some()
            || self.session.is_some()
            || (!self.paused && self.manual.is_some())
        {
            return Duration::from_secs(1);
        }
        if self.paused || !self.state.settings.auto {
            return Duration::from_secs(60);
        }
        Duration::from_millis(750)
    }

    fn timer(&mut self) {
        // An unchanged foreground needs only a cheap HWND check in tray
        // mode. Periodic full scans catch games that open in the background.
        // Commands, encoder errors and window-close events bypass this cache.
        if self.gallery.is_none()
            && self.stopping.is_none()
            && matches!(self.state.state, State::Idle | State::Recording { .. })
            && self.last_scan.elapsed() < Duration::from_secs(6)
            && platform::unchanged(
                self.desktop.foreground,
                self.session.as_ref().map(|s| &s.window),
            )
        {
            return;
        }
        self.tick();
    }

    fn open(&mut self) -> Result<()> {
        if self.gallery.as_mut().is_some_and(Gallery::activate) {
            return Ok(());
        }
        self.gallery = Some(Gallery::open(self.tx.clone())?);
        self.sent = None;
        Ok(())
    }

    fn notice(&mut self, message: String, warning: bool) {
        if self.gallery.is_none() || warning {
            self.tray.notify(&message, warning);
        }
        self.state.notice_is_error = warning;
        self.state.notice = Some(message);
        self.notice_until = Instant::now() + Duration::from_secs(5);
    }

    fn publish(&mut self) {
        if Instant::now() >= self.notice_until {
            self.state.notice = None;
            self.state.notice_is_error = false;
        }
        self.state.manual = self.manual.is_some();
        self.state.saving = self.saves > 0;
        let (buffered_ms, stale) = self.session.as_ref().map_or((0, false), |session| {
            let replay = session.replay.lock();
            (replay.buffered_ms(), replay.stale())
        });
        self.state.buffered_ms = buffered_ms;
        self.state.hotkey_registered = self.tray.publish(
            &self.state.state,
            self.state.buffered_ms > 0,
            self.state.saving,
        );
        let hotkey_problem = !self.state.hotkey_registered && self.session.is_some();
        self.state.warning = self
            .settings_issue
            .clone()
            .or_else(|| stale.then(|| "Waiting for fresh frames from the game window.".into()))
            .or_else(|| self.audio_issue.clone())
            .or_else(|| {
                hotkey_problem.then(|| "F8 is in use. Save from Reclip or the tray.".into())
            });
        // Once per failure transition, including when F8 is already owned
        // by another application. Do not repeat on each automatic retry.
        if self.gallery.is_none() {
            let issue = match &self.state.state {
                State::Error { message } => Some(message.as_str()),
                State::Recording { .. } if hotkey_problem => {
                    Some("F8 is in use. Save from Reclip or the tray.")
                }
                _ => None,
            };
            if let Some(text) = issue {
                if self.background_alert.as_deref() != Some(text) {
                    self.tray.notify(text, true);
                    self.background_alert = Some(text.to_owned());
                }
            } else if !matches!(self.state.state, State::Starting { .. }) {
                self.background_alert = None;
            }
        }
        if let Some(editor) = self.gallery.as_ref() {
            self.state.windows.clone_from(&self.desktop.windows);
            if self.sent.as_ref() != Some(&self.state) {
                editor.send(&self.state);
                self.sent = Some(self.state.clone());
            }
        }
    }

    fn handle(&mut self, input: Input) -> Result<()> {
        match input {
            Input::Open => {
                self.open()?;
                self.tick();
            }
            Input::Closed(pid) if self.gallery.as_ref().is_some_and(|g| g.pid() == pid) => {
                if let Some(gallery) = self.gallery.take() {
                    gallery.close();
                }
                self.sent = None;
                self.state.windows.clear();
                self.desktop = Desktop::default();
                self.tick();
            }
            Input::Folder => library::open_folder(&self.state.settings.folder)?,
            Input::TogglePause => self.command(if self.paused {
                Command::Resume
            } else {
                Command::Pause
            })?,
            Input::Command(cmd) => self.command(cmd)?,
            Input::Started(id, state) if self.active(id) => {
                if let State::Recording {
                    hardware: false, ..
                } = &state
                {
                    self.notice(
                        "Hardware encoding unavailable. Using CPU at up to 720p30.".into(),
                        true,
                    );
                }
                self.state.state = state;
            }
            Input::Audio(id, issue) if self.active(id) => {
                if self.audio_issue != issue
                    && let Some(text) = &issue
                {
                    self.notice(text.clone(), true);
                }
                self.audio_issue = issue;
            }
            Input::Ended(id, outcome) if self.active(id) => {
                let window = self.session.as_ref().unwrap().window.clone();
                self.stop_session();
                // A closed window drops out on this tick. If Windows ends
                // capture but keeps the HWND, back off before reacquiring it.
                let (wait, message) = match outcome {
                    Ok(()) => (2, "Capture stopped. Reconnecting…".to_owned()),
                    Err(error) => (15, format!("{error:#}")),
                };
                self.retry = Some(Retry {
                    window,
                    time: Instant::now() + Duration::from_secs(wait),
                    message,
                });
                self.tick();
            }
            Input::Saved(result) => {
                self.saves = self.saves.saturating_sub(1);
                let path = result.context("Could not save replay")?;
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.notice(format!("Saved {name}"), false);
                if path.parent() == Some(self.state.settings.folder.as_path()) {
                    self.state.saved = Some(path);
                }
            }
            // Late events from a window that was closed or replaced must not
            // change the new session's status or resources.
            _ => {}
        }
        Ok(())
    }

    fn active(&self, id: u64) -> bool {
        self.session.as_ref().is_some_and(|s| s.id == id)
    }

    fn save(&mut self) -> Result<()> {
        let session = self
            .session
            .as_ref()
            .context("Choose a game window to start recording")?;
        let clip = session
            .replay
            .lock()
            .snapshot()
            .context("Waiting for fresh game frames")?;
        let job = Save {
            clip,
            folder: self.state.settings.folder.clone(),
            game: selection::label(&session.window),
            when: Local::now(),
        };
        self.writer
            .try_send(job)
            .map_err(|_| anyhow!("Two clips are already saving. Please try again."))?;
        self.saves += 1;
        Ok(())
    }

    fn command(&mut self, command: Command) -> Result<()> {
        let old = self.state.settings.clone();
        let was_paused = self.paused;
        let settings = &mut self.state.settings;
        match command {
            Command::Save => return self.save(),
            Command::Pause => {
                // Pause drops buffered data, but unlike Stop it retains the chosen
                // window for this session. Resume revalidates its HWND, PID and exe.
                self.paused = true;
                self.stop_session();
            }
            Command::Resume => {
                self.paused = false;
                self.retry = None;
            }
            Command::Stop => {
                self.manual = None;
                self.retry = None;
            }
            Command::Record(target) => {
                // Never trust a stale selection or resolve by title alone.
                self.desktop = platform::desktop(None)?;
                let current = self
                    .desktop
                    .find(&target)
                    .context("That window is no longer available")?;
                self.manual = Some(current.clone());
                self.retry = None;
                self.paused = false;
            }
            Command::SetAuto(enabled) => settings.auto = enabled,
            Command::SetAudio(audio) => {
                settings.audio = audio;
                self.retry = None;
            }
            Command::SetQuality(quality) => {
                settings.quality = quality;
                self.retry = None;
            }
            Command::SetBuffer(seconds) => {
                settings.buffer_seconds = seconds.clamp(MIN_SECONDS, MAX_SECONDS);
                if let Some(s) = &self.session {
                    s.replay.lock().resize(settings.buffer_seconds);
                }
            }
            Command::SetFolder(folder) => {
                config::check_folder(&folder)?;
                settings.folder = folder;
                self.state.saved = None;
                self.settings_issue = None;
            }
            Command::AddGame(input) => {
                let exe = config::executable(&input)?;
                ensure!(settings.games.len() < 1024, "The game list is full");
                if !settings.games.iter().any(|s| s.eq_ignore_ascii_case(&exe)) {
                    settings.games.push(exe);
                    settings.games.sort_by_key(|s| s.to_ascii_lowercase());
                }
            }
            Command::RemoveGame(exe) => settings.games.retain(|s| !s.eq_ignore_ascii_case(&exe)),
            Command::Refresh => {}
        }
        if self.state.settings != old || was_paused != self.paused {
            let pref = Preferences {
                paused: self.paused,
                settings: self.state.settings.clone(),
            };
            if let Err(error) = config::store(&self.config_path, &pref) {
                self.settings_issue = Some(format!("Changes are temporary. {error}"));
            } else if was_paused && !self.paused {
                self.settings_issue = None;
            }
        }
        self.tick();
        Ok(())
    }

    fn stop_session(&mut self) {
        if let Some(mut session) = self.session.take() {
            session.cancel();
            self.stopping = Some(session);
        }
        self.audio_issue = None;
    }

    fn inventory(&self) -> std::io::Result<Desktop> {
        if self.gallery.is_some() {
            return platform::desktop(None);
        }
        if let Some(window) = &self.manual {
            let desktop = platform::desktop(Some(std::slice::from_ref(&window.exe)))?;
            if !self.state.settings.auto || desktop.find(window).is_some() {
                return Ok(desktop);
            }
            // The pinned window closed. Look for an already running game
            // now, even if the foreground didn't change during this scan.
        }
        platform::desktop(Some(&self.state.settings.games))
    }

    fn tick(&mut self) {
        if self.stopping.as_ref().is_some_and(Session::finished)
            && let Some(session) = self.stopping.take()
        {
            session.join();
        }

        if self.gallery.is_some()
            || (!self.paused && (self.state.settings.auto || self.manual.is_some()))
        {
            match self.inventory() {
                Ok(desktop) => {
                    self.desktop = desktop;
                    self.last_scan = Instant::now();
                }
                Err(error) => {
                    self.stop_session();
                    self.state.state = State::Error {
                        message: format!("Cannot read game windows. {error}"),
                    };
                    return;
                }
            }
        }
        if self
            .manual
            .as_ref()
            .is_some_and(|window| self.desktop.find(window).is_none())
        {
            self.manual = None;
        }
        let target = self
            .desktop
            .choose(
                &self.state.settings,
                self.paused,
                self.manual.as_ref(),
                self.session.as_ref().map(|s| &s.window),
            )
            .cloned();
        if let Some(window) = &target
            && self.desktop.minimized.contains(&window.hwnd)
        {
            self.stop_session();
            self.retry = None;
            self.state.state = State::Suspended {
                game: selection::label(window),
            };
            return;
        }
        if let (Some(session), Some(window)) = (&self.session, &target)
            && session.matches(window, &self.state.settings)
        {
            return;
        }
        self.stop_session();
        let Some(window) = target else {
            self.retry = None;
            self.state.state = if self.paused {
                State::Paused
            } else {
                State::Idle
            };
            return;
        };
        if let Some(retry) = &self.retry
            && selection::same(&retry.window, &window)
            && retry.time > Instant::now()
        {
            self.state.state = State::Error {
                message: retry.message.clone(),
            };
            return;
        }
        self.retry = None;
        self.state.state = State::Starting {
            game: selection::label(&window),
        };
        if self.stopping.is_some() {
            return;
        }
        self.next_id += 1;
        match Session::start(self.next_id, window, &self.state.settings, self.tx.clone()) {
            Ok(session) => self.session = Some(session),
            Err(error) => {
                self.state.state = State::Error {
                    message: error.to_string(),
                }
            }
        }
    }
}
