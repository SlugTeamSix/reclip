use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use super::{Frame, Info, TrackMix, backend, open};

pub(super) const HOVER_MS: u64 = 5_000;
pub(super) const HOVER_FPS: u64 = 10;
pub(super) const HOVER_PERIOD: Duration = Duration::from_millis(1_000 / HOVER_FPS);

#[derive(Debug, Default)]
pub struct Snapshot {
    pub info: Option<Info>,
    pub position_ms: u64,
    pub playing: bool,
    /// A play or pause request is newer than this decoder snapshot.
    pub playback_pending: bool,
    /// A newly decoded image, transferred to the caller once. Keep the previous
    /// image if this is `None` (for example, after changing the volume).
    pub frame: Option<Frame>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(super) struct Requests {
    #[cfg(not(windows))]
    hover_decoder: Option<Box<backend::Process>>,
    seek_ms: Option<u64>,
    pub preview_width: Option<u32>,
    playing: Option<bool>,
    muted: Option<bool>,
    volume: Option<f32>,
    range: Option<(u64, u64, bool)>,
    pub closed: bool,
}

/// Latest-state mailbox: repeated seeks replace each other while a decode is in
/// flight. Both the frame queue and the wake-up queues are bounded to one.
pub struct Player {
    hover: bool,
    pending: Arc<Mutex<Requests>>,
    wake: mpsc::SyncSender<()>,
    state: Arc<Mutex<Snapshot>>,
    changed: async_channel::Receiver<()>,
}

impl Player {
    fn mailbox(hover: bool) -> (Self, Worker) {
        let (wake, work) = mpsc::sync_channel(1);
        let (notify, changed) = async_channel::bounded(1);
        let pending = Arc::default();
        let state = Arc::default();
        let player = Self {
            hover,
            pending: Arc::clone(&pending),
            wake: wake.clone(),
            state: Arc::clone(&state),
            changed,
        };
        let worker = Worker {
            hover,
            pending,
            #[cfg(windows)]
            wake,
            work,
            state,
            notify,
        };
        (player, worker)
    }

    /// Open a paused preview. File access and decoding happen on a worker.
    pub fn open(path: PathBuf, max_width: u32) -> Self {
        Self::open_with_mix(path, max_width, None)
    }

    /// Open a paused preview with the same track balance as the export.
    pub fn open_with_mix(path: PathBuf, max_width: u32, mix: Option<TrackMix>) -> Self {
        Self::start(path, max_width, mix, false)
    }

    /// Play up to five seconds from the start, silently, at most 384×216
    /// and 10 fps. Transport, sound and resize controls have no effect.
    /// The notification stream closes after the decoder exits. Poll once
    /// more for the final state and any unconsumed frame.
    pub fn open_hover(path: PathBuf, max_width: u32) -> Self {
        Self::start(path, max_width, None, true)
    }

    fn start(path: PathBuf, max_width: u32, mix: Option<TrackMix>, hover: bool) -> Self {
        let (player, worker) = Self::mailbox(hover);
        let notify = worker.notify.clone();
        let result = thread::Builder::new()
            .name(if hover { "clip-hover" } else { "clip-preview" }.into())
            .spawn(move || {
                if worker.closed() {
                    return;
                }
                let result = open(&path).and_then(|(info, source)| {
                    if worker.closed() {
                        return Ok(());
                    }
                    let mix = info.checked_mix(mix)?;
                    let size = if hover {
                        info.fit(max_width.clamp(2, 384), 216)
                    } else {
                        info.preview_size(max_width)
                    };
                    worker.state.lock().unwrap().info = Some(info.clone());
                    let _ = worker.notify.try_send(());
                    backend::play(source, &info, size, mix, &worker)?;
                    if hover {
                        let end = if worker.closed() {
                            worker.state.lock().unwrap().position_ms
                        } else {
                            info.duration_ms.min(HOVER_MS)
                        };
                        worker.publish_at(end, false, None);
                    }
                    Ok(())
                });
                if let Err(err) = result {
                    let mut state = worker.state.lock().unwrap();
                    state.playing = false;
                    state.error = Some(format!("{err:#}"));
                    drop(state);
                    let _ = worker.notify.try_send(());
                }
            });
        if let Err(err) = result {
            player.state.lock().unwrap().error = Some(err.to_string());
            let _ = notify.try_send(());
        }
        player
    }

    /// Await changes without holding a reference to the player. A notification
    /// means `poll()` can read the latest state, regardless of how many updates
    /// happened since the last poll.
    pub fn notifications(&self) -> async_channel::Receiver<()> {
        self.changed.clone()
    }

    /// Stop decoding before a file operation. Keeping this player alive
    /// lets the caller wait for the worker's notification sender to close,
    /// after all backend handles are released. Dropping a player normally
    /// remains asynchronous.
    pub fn stop(&self) -> async_channel::Receiver<()> {
        self.close();
        self.notifications()
    }

    pub fn poll(&self) -> Snapshot {
        let mut state = self.state.lock().unwrap();
        Snapshot {
            info: state.info.clone(),
            position_ms: state.position_ms,
            playing: state.playing,
            playback_pending: state.playback_pending && state.error.is_none(),
            frame: state.frame.take(),
            error: state.error.clone(),
        }
    }

    fn request(&self, update: impl FnOnce(&mut Requests)) {
        if self.hover {
            return;
        }
        update(&mut self.pending.lock().unwrap());
        let _ = self.wake.try_send(());
    }

    fn close(&self) {
        let mut pending = self.pending.lock().unwrap();
        pending.closed = true;
        #[cfg(not(windows))]
        if let Some(decoder) = &mut pending.hover_decoder {
            // Wake a worker blocked reading the first frame. Only the
            // background thread waits for the decoder to exit.
            decoder.interrupt();
        }
        drop(pending);
        let _ = self.wake.try_send(());
    }

    pub fn seek(&self, ms: u64) {
        self.request(|r| r.seek_ms = Some(ms));
    }

    /// Resize the presentation surface only. The clip, trim and decoder
    /// clock stay on the original timeline.
    pub fn set_preview_width(&self, max_width: u32) {
        self.request(|r| r.preview_width = Some(max_width));
    }

    pub fn set_playing(&self, playing: bool) {
        if self.hover {
            return;
        }
        // Keep the flag and the queued request atomic with respect to
        // publish_at. Both paths lock the snapshot before the request queue.
        let mut state = self.state.lock().unwrap();
        state.playback_pending = true;
        self.request(|r| r.playing = Some(playing));
    }

    pub fn set_muted(&self, muted: bool) {
        self.request(|r| r.muted = Some(muted));
    }

    pub fn set_volume(&self, volume: f32) {
        if volume.is_finite() {
            self.request(|r| r.volume = Some(volume.clamp(0.0, 1.0)));
        }
    }

    pub fn set_range(&self, start_ms: u64, end_ms: u64, looping: bool) {
        self.request(|r| r.range = Some((start_ms, end_ms, looping)));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.close();
        // Hover callers sequence replacement decoders on sender closure,
        // including when they only keep the receiver returned by stop().
        if !self.hover {
            self.changed.close();
        }
    }
}

pub(super) struct Worker {
    pub hover: bool,
    pending: Arc<Mutex<Requests>>,
    #[cfg(windows)]
    pub wake: mpsc::SyncSender<()>,
    work: mpsc::Receiver<()>,
    state: Arc<Mutex<Snapshot>>,
    notify: async_channel::Sender<()>,
}

impl Worker {
    #[cfg(not(windows))]
    pub fn watch_hover_decoder(&self, decoder: backend::Process) -> impl Drop + '_ {
        struct Guard<'a>(&'a Worker);
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                let decoder = self.0.pending.lock().unwrap().hover_decoder.take();
                // Reap outside the mailbox lock, before closing notifications.
                drop(decoder);
            }
        }
        self.pending.lock().unwrap().hover_decoder = Some(Box::new(decoder));
        Guard(self)
    }

    pub fn closed(&self) -> bool {
        self.pending.lock().unwrap().closed
    }

    pub fn take(&self) -> Requests {
        std::mem::take(&mut self.pending.lock().unwrap())
    }

    pub fn wait(&self, timeout: Option<Duration>) {
        match timeout {
            Some(duration) => {
                let _ = self.work.recv_timeout(duration);
            }
            None => {
                let _ = self.work.recv();
            }
        }
    }

    #[cfg(any(windows, test))]
    pub fn frame_pending(&self) -> bool {
        self.state.lock().unwrap().frame.is_some()
    }

    pub fn publish(&self, playback: &Playback, frame: Option<Frame>) {
        self.publish_at(playback.position, playback.playing, frame);
    }

    pub fn publish_at(&self, position: u64, playing: bool, frame: Option<Frame>) {
        let mut state = self.state.lock().unwrap();
        // One worker takes requests and publishes in order. A newer play
        // command still in the queue means this frame predates that command.
        // Wake the UI even when several toggles coalesce to the same state.
        if state.playback_pending && self.pending.lock().unwrap().playing.is_none() {
            state.playback_pending = false;
        } else if state.position_ms == position && state.playing == playing && frame.is_none() {
            return;
        }
        state.position_ms = position;
        state.playing = playing;
        // Free superseded pixel buffers and wake the UI outside the lock.
        let discarded = frame.and_then(|new| state.frame.replace(new));
        drop(state);
        let _ = self.notify.try_send(());
        drop(discarded);
    }
}

/// One transport model for all backends. Paused scrubbing may inspect either
/// side of a trim boundary. Playback is always inside the selection.
#[derive(Clone, Copy, Debug)]
pub(super) struct Playback {
    pub position: u64,
    pub playing: bool,
    pub muted: bool,
    pub volume: f32,
    pub end: u64,
    start: u64,
    duration: u64,
    looping: bool,
}

impl Playback {
    pub fn new(duration: u64) -> Self {
        Self {
            position: 0,
            playing: false,
            muted: false,
            volume: 1.0,
            start: 0,
            end: duration,
            duration,
            looping: false,
        }
    }

    /// Return true when the decoder must reposition.
    pub fn apply(&mut self, changes: Requests) -> bool {
        if let Some((start, end, looping)) = changes.range {
            self.start = start.min(self.duration - 1);
            self.end = end.clamp(self.start + 1, self.duration);
            self.looping = looping;
        }
        self.playing = changes.playing.unwrap_or(self.playing);
        self.muted = changes.muted.unwrap_or(self.muted);
        self.volume = changes.volume.unwrap_or(self.volume);
        let previous = self.position;
        if let Some(position) = changes.seek_ms {
            self.position = position.min(self.duration);
        }
        if self.playing && !(self.start..self.end).contains(&self.position) {
            self.position = self.start;
        }
        self.position != previous
    }

    /// Advance a running clock. Return true when reaching the trim boundary or
    /// a decoder's end of stream, so the backend can pause or restart.
    pub fn advance(&mut self, position: u64, ended: bool) -> bool {
        if !self.playing {
            return false;
        }
        if !ended && position < self.end {
            self.position = position.max(self.start);
            return false;
        }
        self.playing = self.looping;
        self.position = if self.looping { self.start } else { self.end };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_ignores_editor_controls_and_closes_only_when_the_worker_exits() {
        let (player, worker) = Player::mailbox(true);
        player.set_muted(false);
        player.set_volume(1.0);
        player.set_range(500, 800, true);
        player.set_playing(false);
        player.seek(10_000);
        player.set_preview_width(1920);
        assert!(worker.work.try_recv().is_err());
        assert!(!player.poll().playback_pending);
        assert!(!worker.closed());
        let stopped = player.stop();
        drop(player);
        assert!(worker.closed());
        assert!(worker.work.try_recv().is_ok());
        assert!(!stopped.is_closed());
        drop(worker);
        assert!(stopped.is_closed());
    }

    #[test]
    fn an_older_frame_cannot_acknowledge_a_newer_playback_request() {
        let (player, worker) = Player::mailbox(false);
        let changes = player.notifications();
        let mut cursor = Playback::new(1_000);
        player.set_playing(true);
        cursor.apply(worker.take());

        // Pause while the first playing frame is still being decoded.
        player.set_playing(false);
        worker.publish(&cursor, None);
        changes.try_recv().unwrap();
        let stale = player.poll();
        assert!(stale.playing && stale.playback_pending);

        // Resume before the worker sees the pause. The new result has the
        // same position and state but the editor still needs confirmation.
        player.set_playing(true);
        cursor.apply(worker.take());
        assert!(player.poll().playback_pending);
        worker.publish(&cursor, None);
        changes.try_recv().unwrap();
        let resumed = player.poll();
        assert!(resumed.playing && !resumed.playback_pending);

        cursor.advance(1_000, false);
        worker.publish(&cursor, None);
        let ended = player.poll();
        assert!(!ended.playing && !ended.playback_pending);
        assert_eq!(ended.position_ms, 1_000);
    }

    #[test]
    fn a_resize_keeps_only_the_last_size_and_does_not_seek() {
        let (player, worker) = Player::mailbox(false);
        let mut cursor = Playback::new(10_000);
        cursor.playing = true;
        cursor.position = 5143;
        player.set_preview_width(512);
        player.set_preview_width(896);
        let request = worker.take();
        assert_eq!(request.preview_width, Some(896));
        assert!(!cursor.apply(request));
        assert!(cursor.playing);
        assert_eq!(cursor.position, 5143);
        assert!(!worker.frame_pending());
        worker.publish(
            &cursor,
            Some(Frame {
                width: 1,
                height: 1,
                bgra: vec![255; 4],
            }),
        );
        assert!(worker.frame_pending());
        assert!(player.poll().frame.is_some());
        assert!(!worker.frame_pending());
    }

    #[test]
    fn bursty_seeks_and_slow_ui_only_retain_the_latest_update() {
        let (player, worker) = Player::mailbox(false);
        let changes = player.notifications();
        for ms in 1..=1000 {
            player.seek(ms);
        }
        player.set_volume(2.0);
        player.set_volume(f32::NAN);
        assert_eq!(worker.work.try_iter().count(), 1);
        let request = worker.take();
        assert_eq!(request.seek_ms, Some(1000));
        assert_eq!(request.volume, Some(1.0));

        let mut playback = Playback::new(20_000);
        for i in 1..=100 {
            playback.position = i;
            worker.publish(
                &playback,
                Some(Frame {
                    width: 1,
                    height: 1,
                    bgra: vec![0, i as u8, 0, 255],
                }),
            );
        }
        assert_eq!(changes.len(), 1);
        let update = player.poll();
        assert_eq!(update.position_ms, 100);
        assert_eq!(update.frame.unwrap().bgra, [0, 100, 0, 255]);
        assert!(player.poll().frame.is_none());
        drop(player);
        assert!(worker.closed());
        assert!(changes.is_closed());
    }

    #[test]
    fn missing_clip_reports_an_error_and_closes_the_notification_stream() {
        let dir = tempfile::tempdir().unwrap();
        let player = Player::open(dir.path().join("missing.mp4"), 400);
        let changed = player.notifications();
        changed.recv_blocking().unwrap();
        let snapshot = player.poll();
        assert!(snapshot.error.is_some());
        assert!(snapshot.info.is_none() && snapshot.frame.is_none());
        assert!(!snapshot.playing);
        assert!(changed.recv_blocking().is_err());
    }

    #[test]
    fn seeks_outside_the_trim_while_paused_then_restarts_inside() {
        let mut p = Playback::new(10_000);
        assert!(p.apply(Requests {
            seek_ms: Some(6_000),
            range: Some((3_000, 5_000, false)),
            ..Default::default()
        }));
        assert_eq!(p.position, 6_000);
        assert!(p.apply(Requests {
            playing: Some(true),
            ..Default::default()
        }));
        assert_eq!(p.position, 3_000);
        assert!(!p.advance(4_999, false));
        assert!(p.advance(5_003, false));
        assert_eq!(p.position, 5_000);
        assert!(!p.playing);
        assert!(p.apply(Requests {
            playing: Some(true),
            ..Default::default()
        }));
        assert_eq!(p.position, 3_000);
    }

    #[test]
    fn selection_loops_even_when_decoder_reaches_eof_a_frame_early() {
        let mut p = Playback::new(8_000);
        p.apply(Requests {
            range: Some((100, u64::MAX, true)),
            playing: Some(true),
            ..Default::default()
        });
        assert!(p.advance(7_967, true));
        assert!(p.playing);
        assert_eq!(p.position, 100);
        assert!(p.advance(8_000, false));
        assert_eq!(p.position, 100);
    }

    #[test]
    fn coalesced_range_and_seek_stay_within_media() {
        let mut p = Playback::new(10_000);
        p.apply(Requests {
            range: Some((12_000, 1_000, true)),
            seek_ms: Some(9_000),
            playing: Some(true),
            ..Default::default()
        });
        assert_eq!(p.position, 9_999);
        assert_eq!(p.end, 10_000);
    }
}
