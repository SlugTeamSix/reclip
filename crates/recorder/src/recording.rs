//! Full recordings. The capture threads hand over each packet, and one thread
//! of its own turns them into a file that stays usable after a crash. The
//! newest seconds wait in memory first, so muting or turning an app off still
//! covers what was just said, the same as in a replay.
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Local};
use reclip_core::{AppSound, RecordingMix, RecordingStatus, log};

use crate::{
    mux::{
        self, Samples,
        fragments::{MAX_BOOKMARKS, Recovered, Setup, Writer, recover},
        live::LiveAudio,
    },
    platform,
    replay::{AppId, MIC_FRAME, PCM_FRAME, Picture, SAMPLE_RATE, SECOND, Sound},
};

/// Not `.reclip-`, which marks files that may be thrown away.
const EXTENSION: &str = "recording";
/// Long enough to cover the time between two looks for blocked apps.
const LAG: u64 = 6 * SECOND;
/// Windows sends no pictures while nothing on screen changes. Show the last one
/// for this long. After that, leave the rest of the wait out.
const HOLD: u64 = 30 * SECOND;
const BACKLOG: usize = 512 * 1024 * 1024;
/// Refuse to start below the first limit, and stop at the second.
pub const SPACE_TO_START: u64 = 2 << 30;
const SPACE_TO_STOP: u64 = 1 << 30;
const SPACE_CHECK: Duration = Duration::from_secs(4);

pub enum Message {
    /// Pictures from a new encoder follow, at this size.
    Start(u32, u32),
    Picture(Arc<Picture>),
    Game(Sound),
    Mic(Sound),
    App(AppId, Sound),
    ClearGame,
    ClearMic,
    ClearApps,
    /// An app and the processes that also contained its sound.
    ClearApp(String, Vec<u32>),
    TrimApp(AppId, Duration),
    /// The capture ended. Another one may follow.
    Break,
    Levels(RecordingMix, Vec<AppSound>),
    Bookmark(u64),
    Stop(u64),
}

impl Message {
    fn size(&self) -> usize {
        match self {
            Self::Picture(picture) => picture.data.len(),
            Self::Game(s) | Self::Mic(s) | Self::App(_, s) => s.pcm.len(),
            _ => 0,
        }
    }
}

#[derive(Default)]
struct Progress {
    ms: AtomicU64,
    bytes: AtomicU64,
    bookmarks: AtomicU32,
    waiting: AtomicBool,
    backlog: AtomicUsize,
    overflow: AtomicBool,
}

/// The end of the line that a replay buffer holds while recording.
#[derive(Clone)]
pub struct Tap {
    tx: Sender<Message>,
    progress: Arc<Progress>,
}

impl Tap {
    pub fn send(&self, message: Message) {
        let size = message.size();
        if size > 0 && self.progress.backlog.fetch_add(size, Ordering::Relaxed) > BACKLOG {
            // Losing a picture would break the ones after it.
            self.progress.overflow.store(true, Ordering::Relaxed);
            return;
        }
        let _ = self.tx.send(message);
    }

    #[cfg(test)]
    pub fn test() -> (Self, Receiver<Message>) {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::default();
        (Self { tx, progress }, rx)
    }
}

pub struct Plan {
    pub folder: PathBuf,
    pub game: String,
    pub when: DateTime<Local>,
    pub mix: RecordingMix,
    pub apps: Vec<AppSound>,
}

pub struct Part {
    pub path: PathBuf,
    pub duration_ms: u64,
}

/// What a recording left behind. A failure can still come with a file.
pub struct Outcome {
    pub parts: Vec<Part>,
    pub bookmarks: u32,
    pub error: Option<String>,
}

pub struct Recorder {
    tap: Tap,
    thread: Option<JoinHandle<()>>,
    pub stopping: bool,
}

impl Recorder {
    pub fn start(plan: Plan, done: impl FnOnce(Outcome) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(Progress::default());
        let tap = Tap {
            tx,
            progress: progress.clone(),
        };
        let thread = thread::Builder::new()
            .name("recording".into())
            .spawn(move || {
                platform::writer_priority();
                done(record(plan, &rx, progress));
            })?;
        Ok(Self {
            tap,
            thread: Some(thread),
            stopping: false,
        })
    }

    pub fn tap(&self) -> Tap {
        self.tap.clone()
    }

    pub fn bookmark(&self) -> Result<u32> {
        let count = &self.tap.progress.bookmarks;
        ensure!(
            count.load(Ordering::Relaxed) < MAX_BOOKMARKS as u32,
            "A recording can have up to {MAX_BOOKMARKS} bookmarks"
        );
        self.tap.send(Message::Bookmark(reclip_video::now()));
        Ok(count.fetch_add(1, Ordering::Relaxed) + 1)
    }

    pub fn set_levels(&self, mix: RecordingMix, apps: &[AppSound]) {
        self.tap.send(Message::Levels(mix, apps.to_vec()));
    }

    /// Finish the file on its own thread. The result arrives through `done`.
    pub fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            self.tap.send(Message::Stop(reclip_video::now()));
        }
    }

    pub fn status(&self) -> RecordingStatus {
        let progress = &self.tap.progress;
        RecordingStatus {
            seconds: (progress.ms.load(Ordering::Relaxed) / 1000) as u32,
            // Whole megabytes keep the gallery from redrawing for nothing.
            bytes: progress.bytes.load(Ordering::Relaxed) >> 20 << 20,
            bookmarks: progress.bookmarks.load(Ordering::Relaxed),
            waiting: progress.waiting.load(Ordering::Relaxed),
        }
    }

    pub fn join(mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn record(plan: Plan, rx: &Receiver<Message>, progress: Arc<Progress>) -> Outcome {
    let folder = plan.folder.clone();
    let mut take = Take::new(plan, progress.clone());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(&mut take, rx, &progress, &folder)
    }))
    .unwrap_or_else(|_| Err(anyhow!("The recording stopped unexpectedly")));
    // Keep what there is. If this fails too, the next start finishes it.
    let closed = take.close(None);
    Outcome {
        parts: take.finished,
        bookmarks: progress.bookmarks.load(Ordering::Relaxed),
        error: result.and(closed).err().map(|error| format!("{error:#}")),
    }
}

fn run(take: &mut Take, rx: &Receiver<Message>, progress: &Progress, folder: &Path) -> Result<()> {
    let mut checked = Instant::now();
    loop {
        match rx.recv_timeout(SPACE_CHECK) {
            Ok(message) => {
                progress
                    .backlog
                    .fetch_sub(message.size(), Ordering::Relaxed);
                if let Message::Stop(now) = message {
                    return take.close(Some(now));
                }
                take.handle(message)?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        if progress.overflow.load(Ordering::Relaxed) {
            bail!("The drive is too slow, so the recording was stopped");
        }
        if checked.elapsed() >= SPACE_CHECK {
            checked = Instant::now();
            if platform::free_space(folder).is_some_and(|free| free < SPACE_TO_STOP) {
                bail!("The drive is almost full, so the recording was stopped");
            }
        }
    }
}

/// One file that is being written.
struct Current {
    out: Writer,
    audio: LiveAudio,
    stage: PathBuf,
    base: String,
    size: (u32, u32),
    parameters: (Vec<u8>, Vec<u8>),
}

/// Puts packets on the timeline of the file. A capture that ended and started
/// again continues where it left off, without the wait in between.
struct Take {
    plan: Plan,
    progress: Arc<Progress>,
    current: Option<Current>,
    /// The clock at the start of the file, moved along by every cut.
    origin: u64,
    /// Pictures whose turn hasn't come. The newest one always stays here,
    /// since the next one decides how long it is shown.
    pictures: VecDeque<(u64, Arc<Picture>)>,
    size: (u32, u32),
    /// Only a keyframe from the next encoder can continue.
    broken: bool,
    marks: Vec<u64>,
    scratch: Vec<u8>,
    finished: Vec<Part>,
    finished_bytes: u64,
}

impl Take {
    fn new(plan: Plan, progress: Arc<Progress>) -> Self {
        Self {
            plan,
            progress,
            current: None,
            origin: 0,
            pictures: VecDeque::new(),
            size: (0, 0),
            broken: true,
            marks: Vec::new(),
            scratch: Vec::new(),
            finished: Vec::new(),
            finished_bytes: 0,
        }
    }

    fn handle(&mut self, message: Message) -> Result<()> {
        match message {
            Message::Start(width, height) => {
                self.size = (width, height);
                self.interrupted();
            }
            Message::Break => self.interrupted(),
            Message::Picture(picture) => self.picture(picture)?,
            Message::Bookmark(now) => {
                let time = match self.newest() {
                    None => 0,
                    Some(end) if self.broken => end,
                    Some(_) => now.saturating_sub(self.origin),
                };
                self.marks.push(time);
            }
            Message::Levels(mix, apps) => {
                if let Some(current) = &mut self.current {
                    current.audio.set_levels(mix, &apps);
                }
                // Tracks can't be added to a file that is already open.
                self.plan.mix = RecordingMix {
                    separate_tracks: self.plan.mix.separate_tracks,
                    ..mix
                };
                self.plan.apps = apps;
            }
            Message::Game(sound) => {
                if let Some((audio, sound)) = self.sound::<PCM_FRAME>(sound) {
                    audio.push_game(sound);
                }
            }
            Message::Mic(sound) => {
                if let Some((audio, sound)) = self.sound::<MIC_FRAME>(sound) {
                    audio.push_mic(sound);
                }
            }
            Message::App(id, sound) => {
                if let Some((audio, sound)) = self.sound::<PCM_FRAME>(sound) {
                    audio.push_app(id, sound);
                }
            }
            Message::ClearGame => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_game();
                }
            }
            Message::ClearApps => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_apps();
                }
            }
            Message::ClearMic => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_mic();
                }
            }
            Message::ClearApp(exe, shared) => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_app(&exe, &shared);
                }
            }
            Message::TrimApp(id, recent) => {
                if let Some(current) = &mut self.current {
                    current.audio.trim_app(&id, recent);
                }
            }
            Message::Stop(_) => {}
        }
        Ok(())
    }

    fn interrupted(&mut self) {
        self.broken = true;
        self.progress.waiting.store(true, Ordering::Relaxed);
    }

    /// Where the newest picture ends when nothing follows it.
    fn newest(&self) -> Option<u64> {
        let (time, picture) = self.pictures.back()?;
        Some(time + picture.duration.clamp(1, SECOND))
    }

    /// Move a packet to the time of the file, without anything from before it.
    fn sound<const FRAME: usize>(&mut self, mut sound: Sound) -> Option<(&mut LiveAudio, Sound)> {
        let last = self.pictures.back()?.0;
        let current = self.current.as_mut()?;
        if let Some(early) = self.origin.checked_sub(sound.pts).filter(|&t| t > 0) {
            let frames = (early * u64::from(SAMPLE_RATE)).div_ceil(SECOND) as usize;
            if frames * FRAME >= sound.pcm.len() {
                return None;
            }
            sound.pcm.drain(..frames * FRAME);
            sound.pts = 0;
        } else {
            sound.pts -= self.origin;
        }
        // Nothing changes on screen. That wait won't be in the file, so don't
        // collect its sound either.
        if sound.pts > last + HOLD + SECOND {
            current
                .audio
                .discard(last + SECOND, sound.pts.saturating_sub(2 * SECOND));
        }
        Some((&mut current.audio, sound))
    }

    fn picture(&mut self, picture: Arc<Picture>) -> Result<()> {
        if (self.broken && !picture.key) || picture.data.is_empty() {
            return Ok(());
        }
        if self.current.is_none() {
            if !picture.key {
                return Ok(());
            }
            self.current = Some(self.open(&picture)?);
            self.origin = picture.pts;
            self.pictures.push_back((0, picture));
            self.broken = false;
            self.progress.waiting.store(false, Ordering::Relaxed);
            return Ok(());
        }
        let last = self.pictures.back().context("Missing picture")?.0;
        let Some(mut time) = picture.pts.checked_sub(self.origin) else {
            return Ok(());
        };
        if mux::samples(time) <= mux::samples(last) {
            return Ok(());
        }
        let end = self.newest().unwrap_or(time).min(time);
        // One track has one decoder configuration.
        let changed = picture.key
            && self.current.as_ref().is_some_and(|current| {
                let (sps, pps) = picture.parameters();
                current.size != self.size
                    || current.parameters.0 != sps
                    || current.parameters.1 != pps
            });
        if changed {
            let mut next = self.open(&picture)?;
            if let Some(current) = &self.current {
                next.audio.take_over(&current.audio, time);
            }
            let (before, after) = std::mem::take(&mut self.marks)
                .into_iter()
                .partition::<Vec<_>, _>(|&mark| mark < time);
            self.marks = before;
            let finished = self.finish(end);
            self.marks = after.into_iter().map(|mark| mark - time).collect();
            self.origin = picture.pts;
            self.current = Some(next);
            time = 0;
            finished?;
        } else if self.broken || time - last > HOLD {
            if let Some(current) = &mut self.current {
                current.audio.splice(end, time);
            }
            for mark in &mut self.marks {
                if *mark > end {
                    *mark = mark.saturating_sub(time - end).max(end);
                }
            }
            self.origin += time - end;
            time = end;
        }
        self.broken = false;
        self.progress.waiting.store(false, Ordering::Relaxed);
        self.pictures.push_back((time, picture));
        self.settle(time.saturating_sub(LAG))?;
        self.report(time);
        Ok(())
    }

    fn report(&self, time: u64) {
        let earlier: u64 = self.finished.iter().map(|part| part.duration_ms).sum();
        let written = self.current.as_ref().map_or(0, |c| c.out.bytes());
        let progress = &self.progress;
        progress
            .ms
            .store(earlier + time / 10_000, Ordering::Relaxed);
        progress
            .bytes
            .store(self.finished_bytes + written, Ordering::Relaxed);
    }

    /// Write everything up to this time.
    fn settle(&mut self, until: u64) -> Result<()> {
        let current = self.current.as_mut().context("No open recording")?;
        while let [Some((time, picture)), Some((next, _))] =
            [self.pictures.front(), self.pictures.get(1)]
            && *next <= until
        {
            let bytes = std::mem::take(&mut self.scratch);
            let (time, next) = (mux::samples(*time), mux::samples(*next));
            let sample = mux::avc_sample(picture, time, next, bytes)?;
            current.out.put(1, &sample)?;
            self.scratch = sample.bytes.into();
            self.pictures.pop_front();
        }
        let heard = current
            .audio
            .advance(&mut current.out, mux::samples(until))?;
        current.out.heard(heard);
        self.marks.retain(|&mark| {
            if mark <= until {
                current.out.mark(mux::samples(mark));
            }
            mark > until
        });
        Ok(())
    }

    fn open(&self, first: &Picture) -> Result<Current> {
        let (width, height) = self.size;
        let mut setup = Setup::new(&mux::video_track(first, width, height)?)?;
        let audio = LiveAudio::open(
            &mut setup,
            self.plan.mix,
            &self.plan.apps,
            self.plan.mix.separate_tracks,
        )?;
        let base = mux::clip_name(&self.plan.game, self.plan.when);
        let (file, stage) = create(&self.plan.folder, &base)?;
        let (sps, pps) = first.parameters();
        Ok(Current {
            out: setup.start(file)?,
            audio,
            stage,
            base,
            size: self.size,
            parameters: (sps.to_vec(), pps.to_vec()),
        })
    }

    /// End the current file at this time and give it its name.
    fn finish(&mut self, end: u64) -> Result<()> {
        let Some(mut current) = self.current.take() else {
            return Ok(());
        };
        let end = mux::samples(end);
        while let Some((time, picture)) = self.pictures.pop_front() {
            let next = self.pictures.front().map_or(end, |p| mux::samples(p.0));
            let bytes = std::mem::take(&mut self.scratch);
            let sample = mux::avc_sample(&picture, mux::samples(time), next, bytes)?;
            current.out.put(1, &sample)?;
            self.scratch = sample.bytes.into();
        }
        let heard = current.audio.finish(&mut current.out, end)?;
        current.out.heard(heard);
        for mark in self.marks.drain(..) {
            current.out.mark(mux::samples(mark).min(end));
        }
        let bytes = current.out.bytes();
        let duration = current.out.finish()?;
        let path = publish(current.stage, &current.base)?;
        self.finished_bytes += bytes;
        self.finished.push(Part {
            path,
            duration_ms: duration * 1000 / u64::from(SAMPLE_RATE),
        });
        Ok(())
    }

    /// The player may press stop while nothing moves on screen.
    fn close(&mut self, now: Option<u64>) -> Result<()> {
        let Some(mut end) = self.newest() else {
            return Ok(());
        };
        let now = now.and_then(|now| now.checked_sub(self.origin));
        if let Some(now) = now
            && !self.broken
            && now <= self.pictures.back().map_or(0, |p| p.0) + HOLD
        {
            end = end.max(now);
        }
        self.finish(end)
    }
}

fn create(folder: &Path, base: &str) -> Result<(fs::File, PathBuf)> {
    fs::create_dir_all(folder).context("Cannot create the clips folder")?;
    let mut options = fs::File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Nothing else may move, delete or change it meanwhile.
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    for index in 0..1000 {
        let path = folder.join(mux::numbered(base, index, EXTENSION));
        match options.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).context("Cannot write to the clips folder"),
        }
    }
    bail!("Too many recordings with this filename")
}

/// A virus scanner may be reading a file that was just written. Windows
/// reports that as access denied or as a sharing or lock violation.
fn in_use(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || matches!(error.raw_os_error(), Some(32 | 33))
}

fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..10 {
        match action() {
            Err(error) if in_use(&error) => thread::sleep(Duration::from_millis(100)),
            result => return result,
        }
    }
    action()
}

/// Give a finished file its final name. It is never deleted here.
fn publish(stage: PathBuf, base: &str) -> Result<PathBuf> {
    let folder = stage.parent().context("Missing folder")?.to_owned();
    let mut file = tempfile::TempPath::try_from_path(stage)?;
    let (mut index, mut tries) = (0, 0);
    loop {
        let path = folder.join(mux::numbered(base, index, "mp4"));
        let error = match file.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(error) => error,
        };
        file = error.path;
        match error.error.kind() {
            io::ErrorKind::AlreadyExists if index < 1000 => index += 1,
            _ if in_use(&error.error) && tries < 20 => {
                tries += 1;
                thread::sleep(Duration::from_millis(250));
            }
            _ => {
                let _ = file.keep();
                return Err(error.error).context("Cannot name the finished recording");
            }
        }
    }
}

/// The name of a recording in progress starts with its date, like a clip.
fn recording_base(name: &str) -> Option<&str> {
    let base = name.strip_suffix(EXTENSION)?.strip_suffix('.')?;
    let date = base.get(..19)?;
    let pattern = "0000-00-00 00-00-00";
    date.bytes()
        .zip(pattern.bytes())
        .all(|(b, p)| {
            if p == b'0' {
                b.is_ascii_digit()
            } else {
                b == p
            }
        })
        .then_some(base)
}

/// Finish recordings that a crash or power cut interrupted.
pub fn recover_all(folder: &Path) -> Vec<PathBuf> {
    let mut recovered = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(base) = name.to_str().and_then(recording_base) else {
            continue;
        };
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        match recover_one(&entry.path(), base) {
            Ok(Some(path)) => recovered.push(path),
            Ok(None) => {}
            Err(error) => log::write(format_args!("Can't recover a recording: {error:#}")),
        }
    }
    recovered
}

fn recover_one(path: &Path, base: &str) -> Result<Option<PathBuf>> {
    let mut options = fs::File::options();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // This fails while it is still being recorded.
        options.share_mode(0);
    }
    match recover(patiently(|| options.open(path))?)? {
        Recovered::Empty => {
            patiently(|| fs::remove_file(path))?;
            Ok(None)
        }
        Recovered::Complete | Recovered::Finished => publish(path.to_owned(), base).map(Some),
    }
}

#[cfg(test)]
mod tests;
