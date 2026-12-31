//! Bounded channels keep pipe writes, video decoding and file I/O off the UI thread.
use std::{
    collections::HashMap,
    ffi::OsString,
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use async_channel::{Receiver, Sender, bounded};
use gpui::{App, RenderImage};
use reclip_core::{Command, Snapshot, library::Clip};
use reclip_media::{ExportControl, ExportOptions, ExportProgress, Frame, ThumbnailReader, card};

use crate::timeline::View;

pub const CELLS: u64 = 12;
pub type Picture = Arc<RenderImage>;

pub enum Update {
    State(Box<Snapshot>),
    Levels(reclip_core::AudioLevels),
}

pub fn connect() -> io::Result<(Receiver<Update>, Sender<Command>)> {
    let (publish, snapshots) = bounded(8);
    let (send, commands) = bounded::<Command>(32);
    thread::Builder::new()
        .name("recorder-updates".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                let message = if let Some(levels) = line.strip_prefix('@') {
                    serde_json::from_str(levels).map(Update::Levels)
                } else {
                    serde_json::from_str(&line).map(Update::State)
                };
                let Ok(state) = message else {
                    reclip_core::log::write("Received an invalid recorder update");
                    continue;
                };
                if publish.send_blocking(state).is_err() {
                    break;
                }
            }
        })?;
    thread::Builder::new()
        .name("recorder-commands".into())
        .spawn(move || {
            while let Ok(command) = commands.recv_blocking() {
                let Ok(mut line) = serde_json::to_vec(&command) else {
                    continue;
                };
                line.push(b'\n');
                let mut stdout = io::stdout().lock();
                if stdout
                    .write_all(&line)
                    .and_then(|_| stdout.flush())
                    .is_err()
                {
                    break;
                }
            }
        })?;
    Ok((snapshots, send))
}

pub fn picture(frame: Frame) -> Option<Picture> {
    let bytes = (frame.width as usize)
        .checked_mul(frame.height as usize)?
        .checked_mul(4)?;
    if bytes == 0 || bytes != frame.bgra.len() {
        return None;
    }
    pixels(frame.width, frame.height, frame.bgra)
}

pub fn pixels(width: u32, height: u32, bgra: Vec<u8>) -> Option<Picture> {
    // GPUI expects BGRA pixels in image's nominal RGBA container. Keep the
    // decoder allocation and hand it directly to the renderer.
    let pixels = image::RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Card(Clip),
    /// Pictures along the part of the clip that the timeline shows.
    Strip(Clip, View),
}

impl Request {
    pub fn clip(&self) -> &Clip {
        match self {
            Self::Card(clip) | Self::Strip(clip, _) => clip,
        }
    }
}

fn cell_time(view: View, slot: usize) -> u64 {
    view.from + view.span().saturating_mul(2 * slot as u64 + 1) / (2 * CELLS)
}

struct Job {
    request: Request,
    cancelled: AtomicBool,
}

impl Job {
    fn new(request: Request) -> Self {
        Self {
            request,
            cancelled: AtomicBool::new(false),
        }
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn decode(&self, post: &Sender<Response>) -> Option<(Picture, u64)> {
        if self.cancelled() {
            return None;
        }
        match &self.request {
            Request::Card(clip) => {
                let (info, mut image) = card(&clip.path, 416).ok()?;
                // Backends reading from a pipe can over-allocate. Keep the
                // retained allocation at the pixel size charged to the cache.
                image.bgra.shrink_to_fit();
                Some((picture(image)?, info.duration_ms))
            }
            Request::Strip(clip, view) => {
                let reader = ThumbnailReader::open(&clip.path, 176).ok()?;
                self.fill(*view, |ms| reader.frame(ms).ok().and_then(picture), post);
                None
            }
        }
    }

    fn fill(
        &self,
        view: View,
        mut frame: impl FnMut(u64) -> Option<Picture>,
        post: &Sender<Response>,
    ) {
        for index in 0..CELLS as usize {
            if self.cancelled() {
                break;
            }
            // Leave a gap on a failed seek. Later frames still belong at
            // their original time, even when some earlier cells are empty.
            if let Some(image) = frame(cell_time(view, index))
                && post.send_blocking(Response::Cell(index, image)).is_err()
            {
                break;
            }
        }
    }
}

// One outstanding job and a bounded FIFO. Finished is sent only after the
// reader drops, so rename/delete can wait for the file to be released.
pub enum Response {
    Cell(usize, Picture),
    Finished(Option<(Picture, u64)>),
}

// All cards share this budget, including visible cards. A larger viewport
// can exceed it only while every remaining card is on screen. Evicting
// visible images would immediately put them back in the decode queue.
const MAX_CARDS: usize = 40;
const MAX_CARD_BYTES: usize = 16 * 1024 * 1024;

struct CachedCard {
    clip: Clip,
    image: Option<(Picture, u64)>,
    last_visible: u64,
}

impl CachedCard {
    fn bytes(&self) -> usize {
        self.image
            .as_ref()
            .and_then(|(image, _)| image.as_bytes(0))
            .map_or(0, <[u8]>::len)
    }

    fn release(&mut self, mut drop_image: impl FnMut(Picture)) {
        if let Some((image, _)) = self.image.take() {
            drop_image(image);
        }
    }
}

/// A viewport switches all at once when the user changes filters. Reuse
/// recent cards, but only keep the current editor's strip. One decode at a
/// time prevents scrolling from queuing stale files or duplicate work.
pub struct Previews {
    wanted: Vec<Request>,
    cache: HashMap<OsString, CachedCard>,
    view: u64,
    completed_strip: Option<Request>,
    active: Option<Arc<Job>>,
    strip_frames: Vec<Option<Picture>>,
    on_finish: Option<Sender<()>>,
    visible: bool,
    searching: bool,
    requests: Sender<Arc<Job>>,
    pub results: Receiver<Response>,
}

impl Previews {
    pub fn start() -> io::Result<Self> {
        let (requests, queue) = bounded::<Arc<Job>>(1);
        let (post, results) = bounded(1);
        thread::Builder::new()
            .name("clip-thumbnails".into())
            .spawn(move || {
                while let Ok(job) = queue.recv_blocking() {
                    let card = job.decode(&post);
                    if post.send_blocking(Response::Finished(card)).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self::new(requests, results))
    }

    fn new(requests: Sender<Arc<Job>>, results: Receiver<Response>) -> Self {
        Self {
            wanted: vec![],
            cache: HashMap::new(),
            view: 0,
            completed_strip: None,
            active: None,
            strip_frames: vec![],
            on_finish: None,
            visible: true,
            searching: false,
            requests,
            results,
        }
    }

    pub fn request(&mut self, wanted: Vec<Request>, cx: &mut App) {
        self.update_wanted(wanted, |image| cx.drop_image(image, None));
    }

    /// Match the unfiltered scan once. Keep the lookup proportional to the
    /// thumbnail set, not to the number of files in the user's folder.
    pub fn retain_clips(&mut self, files: &[Clip], cx: &mut App) {
        self.prune(files, |image| cx.drop_image(image, None));
    }

    fn prune(&mut self, files: &[Clip], mut drop_image: impl FnMut(Picture)) {
        let mut current: HashMap<_, _> = self
            .cache
            .keys()
            .cloned()
            .chain(
                self.wanted
                    .iter()
                    .chain(self.active.iter().map(|job| &job.request))
                    .map(|request| request.clip().path.clone().into_os_string()),
            )
            .map(|key| (key, None))
            .collect();
        if current.is_empty() {
            return;
        }
        let mut missing = current.len();
        for clip in files {
            if let Some(slot) = current.get_mut(clip.path.as_os_str())
                && slot.replace(clip).is_none()
            {
                missing -= 1;
                if missing == 0 {
                    break;
                }
            }
        }
        let present = |clip: &Clip| current[clip.path.as_os_str()] == Some(clip);
        self.wanted.retain(|request| present(request.clip()));
        self.cache.retain(|_, card| {
            if present(&card.clip) {
                return true;
            }
            card.release(&mut drop_image);
            false
        });
        if let Some(job) = &self.active
            && !present(job.request.clip())
        {
            // Ignore late responses even if the user returns to this folder.
            job.cancelled.store(true, Ordering::Relaxed);
        }
        self.release_old_strip(drop_image);
    }

    fn evict(&mut self, mut drop_image: impl FnMut(Picture)) {
        let mut bytes: usize = self.cache.values().map(CachedCard::bytes).sum();
        if self.cache.len() <= MAX_CARDS && bytes <= MAX_CARD_BYTES {
            return;
        }
        let mut hidden: Vec<_> = self
            .cache
            .iter()
            .filter(|(_, card)| card.last_visible != self.view)
            .map(|(key, card)| (card.last_visible, key.clone()))
            .collect();
        hidden.sort_unstable();
        for (_, key) in hidden {
            if self.cache.len() <= MAX_CARDS && bytes <= MAX_CARD_BYTES {
                break;
            }
            if let Some(mut entry) = self.cache.remove(&key) {
                bytes -= entry.bytes();
                entry.release(&mut drop_image);
            }
        }
    }

    fn update_wanted(&mut self, wanted: Vec<Request>, mut drop_image: impl FnMut(Picture)) {
        if self.wanted == wanted {
            return;
        }
        self.view = self.view.wrapping_add(1);
        for request in &wanted {
            if let Request::Card(clip) = request
                && let Some(card) = self.cache.get_mut(clip.path.as_os_str())
                && card.clip == *clip
            {
                card.last_visible = self.view;
            }
        }
        // A failed read is only a placeholder for this viewport. Returning
        // to a clip after another app unlocks it should try again.
        self.cache
            .retain(|_, card| card.last_visible == self.view || card.image.is_some());
        self.wanted = wanted;
        self.release_old_strip(&mut drop_image);
        self.evict(drop_image);
        self.schedule();
    }

    // An explicit refresh can retry a file that was temporarily locked.
    pub fn retry_failed(&mut self, drop_image: impl FnMut(Picture)) {
        self.cache.retain(|_, card| card.image.is_some());
        if self.completed_strip.is_some() && self.strip_frames.iter().any(Option::is_none) {
            self.clear_strip(drop_image);
        }
        self.schedule();
    }

    fn release_old_strip(&mut self, drop_image: impl FnMut(Picture)) {
        if self
            .completed_strip
            .as_ref()
            .is_some_and(|r| !self.wanted.contains(r))
        {
            self.clear_strip(drop_image);
        } else if self
            .active
            .as_ref()
            .is_some_and(|job| !self.wanted.contains(&job.request))
        {
            self.cancel_strip(drop_image);
        }
    }

    fn clear_strip(&mut self, drop_image: impl FnMut(Picture)) {
        self.completed_strip = None;
        self.strip_frames.drain(..).flatten().for_each(drop_image);
    }

    fn cancel_strip(&mut self, drop_image: impl FnMut(Picture)) {
        if let Some(job) = &self.active
            && matches!(job.request, Request::Strip(..))
        {
            job.cancelled.store(true, Ordering::Relaxed);
            self.clear_strip(drop_image);
        }
    }

    /// Keep completed images warm, but stop expensive per-frame seeks while hidden.
    pub fn set_visible(&mut self, visible: bool, drop_image: impl FnMut(Picture)) {
        self.visible = visible;
        if !visible {
            self.cancel_strip(drop_image);
        }
        self.schedule();
    }

    // Keep matching cards warm as the query changes. Wait for a short
    // pause in typing before sending new work to the decoder.
    pub fn set_searching(&mut self, searching: bool) {
        self.searching = searching;
        self.schedule();
    }

    fn schedule(&mut self) {
        if self.visible
            && !self.searching
            && self.active.is_none()
            && let Some(request) = self.wanted.iter().find(|item| match item {
                Request::Card(clip) => self.entry(clip).is_none(),
                Request::Strip(..) => self.completed_strip.as_ref() != Some(*item),
            })
        {
            let job = Arc::new(Job::new(request.clone()));
            if self.requests.try_send(job.clone()).is_ok() {
                if matches!(request, Request::Strip(..)) {
                    self.strip_frames.resize(CELLS as usize, None);
                }
                self.active = Some(job);
            }
        }
    }

    pub fn wait_for_clip(&mut self, clip: &Clip) -> Option<Receiver<()>> {
        let job = self.active.as_ref()?;
        (job.request.clip() == clip).then(|| {
            let (send, receive) = bounded(1);
            self.on_finish = Some(send);
            receive
        })
    }

    pub fn accept(&mut self, response: Response, mut drop_image: impl FnMut(Picture)) {
        match response {
            Response::Cell(index, image) => {
                if let Some(slot) = self.strip_frames.get_mut(index) {
                    *slot = Some(image);
                }
            }
            Response::Finished(card) => {
                self.on_finish = None;
                if let Some(job) = self.active.take()
                    && !job.cancelled()
                {
                    let visible = self.wanted.contains(&job.request);
                    match &job.request {
                        Request::Strip(..) if visible => {
                            self.completed_strip = Some(job.request.clone());
                        }
                        Request::Card(clip) if visible || card.is_some() => {
                            // A filter may hide a card while its one pending
                            // decode finishes. Keep it if there is room.
                            let entry = CachedCard {
                                clip: clip.clone(),
                                image: card,
                                last_visible: if visible {
                                    self.view
                                } else {
                                    self.view.wrapping_sub(1)
                                },
                            };
                            if let Some(mut old) =
                                self.cache.insert(clip.path.clone().into_os_string(), entry)
                            {
                                old.release(&mut drop_image);
                            }
                            self.evict(drop_image);
                        }
                        _ => {}
                    }
                }
                self.schedule();
            }
        }
    }

    fn entry(&self, clip: &Clip) -> Option<&CachedCard> {
        self.cache
            .get(clip.path.as_os_str())
            .filter(|item| item.clip == *clip)
    }

    pub fn card(&self, clip: &Clip) -> Option<(Picture, u64)> {
        self.entry(clip)?.image.clone()
    }

    pub fn card_failed(&self, clip: &Clip) -> bool {
        self.entry(clip).is_some_and(|item| item.image.is_none())
    }

    pub fn strip(&self) -> &[Option<Picture>] {
        &self.strip_frames
    }

    /// The times those pictures cover. The timeline may have moved since.
    pub fn strip_view(&self) -> Option<View> {
        let wanted = self.wanted.iter();
        wanted
            .filter_map(|request| match request {
                Request::Strip(_, view) => Some(*view),
                Request::Card(_) => None,
            })
            .next()
    }
}

pub struct Output {
    pub path: PathBuf,
    pub bytes: Option<u64>,
    pub label_failed: bool,
}

pub enum Export {
    Progress(ExportProgress),
    Cancelled,
    Done(Result<Output, String>),
}

pub fn export_clip(
    source: Clip,
    folder: PathBuf,
    start: u64,
    end: u64,
    options: ExportOptions,
    control: Arc<ExportControl>,
    inherit_label: bool,
) -> io::Result<Receiver<Export>> {
    let (post, receive) = bounded(1);
    thread::Builder::new()
        .name("mp4-export".into())
        .spawn(move || {
            let _source_guard = match source.open_for_export() {
                Ok(file) => file,
                Err(err) => {
                    let _ = post.force_send(Export::Done(Err(format!(
                        "Can't export this clip. Refresh with F5 and try again. {err}"
                    ))));
                    return;
                }
            };
            let result =
                control.export_with_progress(&source.path, &folder, start, end, options, |step| {
                    let _ = post.force_send(Export::Progress(step));
                });
            if control.cancelled() {
                let _ = post.force_send(Export::Cancelled);
                return;
            }
            // Metadata may live on a slow or network-mounted clips folder.
            // A failed size lookup should not turn a finished export into an error.
            let done = result.map(|path| {
                let bytes = path.metadata().ok().map(|m| m.len());
                let label_failed = inherit_label
                    && reclip_core::library::catalog::Store::for_folder(&folder)
                        .and_then(|store| store.label_export(&source, &path))
                        .is_err();
                Output {
                    path,
                    bytes,
                    label_failed,
                }
            });
            let _ = post.force_send(Export::Done(done.map_err(|err| format!("{err:#}"))));
        })?;
    Ok(receive)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str) -> Request {
        Request::Card(Clip {
            path: name.into(),
            name: name.into(),
            modified: std::time::SystemTime::UNIX_EPOCH,
            bytes: 500,
            identity: None,
        })
    }

    fn tiny(color: u8) -> Picture {
        picture(Frame {
            width: 1,
            height: 1,
            bgra: vec![color; 4],
        })
        .unwrap()
    }

    fn previews() -> (Previews, Receiver<Arc<Job>>) {
        let (send, jobs) = bounded(1);
        (Previews::new(send, bounded(1).1), jobs)
    }

    #[test]
    fn favorites_and_empty_search_reuse_all_eight_uploaded_cards() {
        let (mut previews, queue) = previews();
        let all: Vec<_> = (0..8).map(|i| request(&format!("clip {i}"))).collect();
        let pictures: Vec<_> = (0..8).map(tiny).collect();
        let never_drop = |_| panic!("A recent thumbnail left the atlas");
        previews.update_wanted(all.clone(), never_drop);
        for (clip, image) in all.iter().zip(&pictures) {
            assert_eq!(queue.try_recv().unwrap().request, *clip);
            previews.accept(Response::Finished(Some((image.clone(), 1250))), never_drop);
        }
        for _ in 0..100 {
            previews.update_wanted(vec![all[4].clone()], never_drop);
            previews.update_wanted(vec![], never_drop);
            previews.update_wanted(all.clone(), never_drop);
            assert!(queue.is_empty());
            for (clip, image) in all.iter().zip(&pictures) {
                let (cached, duration) = previews.card(clip.clip()).unwrap();
                assert!(Arc::ptr_eq(&cached, image));
                assert_eq!(duration, 1250);
            }
        }
    }

    #[test]
    fn least_recently_visible_card_leaves_the_atlas_first() {
        let (mut previews, queue) = previews();
        let mut evicted = Vec::new();
        let mut release = |image: Picture| evicted.push(image.as_bytes(0).unwrap()[0]);
        for i in 0..MAX_CARDS {
            previews.update_wanted(vec![request(&i.to_string())], &mut release);
            queue.try_recv().unwrap();
            previews.accept(Response::Finished(Some((tiny(i as u8), 500))), &mut release);
        }
        // Visiting the oldest card protects it when a new thumbnail arrives.
        previews.update_wanted(vec![request("0")], &mut release);
        assert!(queue.is_empty());
        previews.update_wanted(vec![request("next")], &mut release);
        queue.try_recv().unwrap();
        previews.accept(Response::Finished(Some((tiny(200), 500))), &mut release);
        assert_eq!(previews.cache.len(), MAX_CARDS);
        assert_eq!(evicted, [1]);
        assert!(previews.card(request("0").clip()).is_some());
        assert!(previews.card(request("1").clip()).is_none());
    }

    #[test]
    fn tall_cards_charge_real_pixel_bytes_without_evicting_visible_tiles() {
        let (mut previews, queue) = previews();
        let (width, height) = (416, 1080);
        let bytes = (width * height * 4) as usize;
        let fitting = MAX_CARD_BYTES / bytes;
        let all: Vec<_> = (0..=fitting).map(|i| request(&i.to_string())).collect();
        assert!(all.len() < MAX_CARDS);
        previews.update_wanted(all.clone(), drop);
        for card in &all {
            assert_eq!(queue.try_recv().unwrap().request, *card);
            let image = picture(Frame {
                width,
                height,
                bgra: vec![127; bytes],
            })
            .unwrap();
            previews.accept(Response::Finished(Some((image, 1))), |_| panic!("visible"));
        }
        assert!(queue.is_empty());
        assert_eq!(previews.cache.len(), all.len());
        let mut freed = 0;
        previews.update_wanted(vec![all[0].clone()], |_| freed += 1);
        assert_eq!(freed, 1);
        assert_eq!(previews.cache.len(), fitting);
        assert!(previews.card(all[0].clip()).is_some());
        assert!(queue.is_empty());
    }

    #[test]
    fn late_cards_survive_filters_but_cannot_return_after_a_folder_change() {
        let (mut previews, queue) = previews();
        let first = request("saved");
        let next = request("new");
        previews.update_wanted(vec![first.clone(), next.clone()], drop);
        queue.try_recv().unwrap();
        previews.update_wanted(vec![next.clone()], drop);
        previews.accept(Response::Finished(Some((tiny(3), 40))), drop);
        assert!(previews.card(first.clip()).is_some());
        let pending = queue.try_recv().unwrap();
        let released = previews.wait_for_clip(next.clip()).unwrap();
        let mut removed = 0;
        previews.prune(&[], |_| removed += 1);
        assert_eq!(removed, 1);
        assert!(pending.cancelled());
        assert!(!released.is_closed());
        // Return to the first folder before the old response is delivered.
        previews.update_wanted(vec![next.clone()], drop);
        previews.accept(Response::Finished(Some((tiny(4), 40))), drop);
        assert!(released.is_closed());
        assert!(previews.card(next.clip()).is_none());
        assert_eq!(queue.try_recv().unwrap().request, next);
    }

    #[test]
    fn unfiltered_scan_discards_changed_and_removed_files_only() {
        let (mut previews, queue) = previews();
        let cards = vec![request("edited"), request("gone"), request("same")];
        previews.update_wanted(cards.clone(), drop);
        for _ in &cards {
            queue.try_recv().unwrap();
            previews.accept(Response::Finished(Some((tiny(1), 200))), drop);
        }
        previews.update_wanted(vec![], drop);
        let mut changed = cards[0].clip().clone();
        changed.bytes += 1;
        let mut released = 0;
        previews.prune(&[changed.clone(), cards[2].clip().clone()], |_| {
            released += 1
        });
        assert_eq!(released, 2);
        assert!(previews.card(&changed).is_none());
        assert!(previews.card(cards[0].clip()).is_none());
        assert!(previews.card(cards[1].clip()).is_none());
        assert!(previews.card(cards[2].clip()).is_some());
        assert!(queue.is_empty());
        previews.update_wanted(vec![cards[2].clone(), Request::Card(changed.clone())], drop);
        assert_eq!(queue.try_recv().unwrap().request, Request::Card(changed));
    }

    #[test]
    fn refresh_only_retries_missing_images_once() {
        let (mut previews, queue) = previews();
        previews.update_wanted(vec![request("ok"), request("failed")], drop);
        assert_eq!(queue.try_recv().unwrap().request, request("ok"));
        previews.accept(Response::Finished(Some((tiny(0), 500))), drop);
        assert_eq!(queue.try_recv().unwrap().request, request("failed"));
        previews.accept(Response::Finished(None), drop);
        assert!(queue.is_empty());
        previews.retry_failed(drop);
        assert_eq!(queue.try_recv().unwrap().request, request("failed"));
        assert!(previews.card(request("ok").clip()).is_some());
        previews.retry_failed(drop);
        previews.accept(Response::Finished(None), drop);
        assert!(queue.is_empty());
    }

    #[test]
    fn scrolling_skips_queued_files_and_uses_an_active_decode_only_once() {
        let (mut previews, queue) = previews();
        previews.update_wanted(vec![request("active"), request("old")], drop);
        assert_eq!(queue.try_recv().unwrap().request, request("active"));
        let released = previews.wait_for_clip(request("active").clip()).unwrap();
        assert!(!released.is_closed());
        assert!(previews.wait_for_clip(request("other").clip()).is_none());
        previews.update_wanted(vec![request("active"), request("new")], drop);
        assert!(queue.is_empty());
        previews.set_visible(false, drop);
        previews.accept(Response::Finished(None), drop);
        assert!(released.is_closed());
        assert!(queue.is_empty());
        previews.set_searching(true);
        previews.set_visible(true, drop);
        previews.update_wanted(vec![request("active"), request("final query")], drop);
        previews.set_searching(false);
        assert_eq!(queue.try_recv().unwrap().request, request("final query"));
        previews.update_wanted(vec![request("active")], drop);
        previews.accept(Response::Finished(None), drop);
        assert!(queue.is_empty());
        assert_eq!(previews.cache.len(), 1);
        assert!(previews.active.is_none());
    }

    fn strip(name: &str) -> Request {
        Request::Strip(request(name).clip().clone(), View::whole(30_920))
    }

    #[test]
    fn precise_cells_arrive_before_completion_and_a_failed_seek_leaves_its_slot_empty() {
        let (mut previews, queue) = previews();
        previews.update_wanted(vec![strip("game")], drop);
        let job = queue.try_recv().unwrap();
        let (send, images) = bounded(12);
        let mut times = Vec::new();
        job.fill(
            View::whole(30_920),
            |ms| {
                times.push(ms);
                // A stationary scene is allowed. Only one cell fails to decode.
                (times.len() != 3).then(|| tiny(if times.len() < 6 { 10 } else { 20 }))
            },
            &send,
        );
        assert_eq!(times.len(), 12);
        assert_eq!(times[0], 1_288);
        assert_eq!(times[11], 29_631);
        assert!(times.windows(2).all(|ms| ms[1] > ms[0]));
        previews.accept(images.try_recv().unwrap(), drop);
        assert!(previews.strip()[0].is_some());
        assert!(previews.strip()[1].is_none());
        while let Ok(image) = images.try_recv() {
            previews.accept(image, drop);
        }
        previews.accept(Response::Finished(None), drop);
        let colors: Vec<_> = previews
            .strip()
            .iter()
            .map(|c| c.as_ref().map(|p| p.as_bytes(0).unwrap()[0]))
            .collect();
        assert_eq!(colors.len(), 12);
        assert_eq!(colors[2], None);
        assert_eq!(colors[4], Some(10));
        assert!(colors[5..].iter().all(|value| *value == Some(20)));
        assert!(queue.is_empty());
        let mut drops = 0;
        previews.retry_failed(|_| drops += 1);
        assert_eq!(drops, 11);
        assert_eq!(queue.try_recv().unwrap().request, strip("game"));
    }

    #[test]
    fn cancelled_seeks_stop_and_release_the_file_before_starting_another_strip() {
        let (mut previews, queue) = previews();
        previews.update_wanted(vec![strip("old")], drop);
        let job = queue.try_recv().unwrap();
        let released = previews.wait_for_clip(job.request.clip()).unwrap();
        let (send, frames) = bounded(12);
        let mut read = 0;
        job.fill(
            View::whole(30_920),
            |_| {
                read += 1;
                if read == 2 {
                    previews.accept(frames.try_recv().unwrap(), drop);
                    let mut drops = 0;
                    previews.update_wanted(vec![strip("new")], |_| drops += 1);
                    assert_eq!(drops, 1);
                }
                Some(tiny(9))
            },
            &send,
        );
        assert_eq!(read, 2);
        // The second frame was already decoding as the editor switched.
        previews.accept(frames.try_recv().unwrap(), drop);
        assert!(previews.strip().is_empty());
        assert!(!released.is_closed() && queue.is_empty());
        previews.accept(Response::Finished(None), drop);
        assert!(released.is_closed());
        assert_eq!(queue.try_recv().unwrap().request, strip("new"));
        assert!(previews.strip().iter().all(Option::is_none));
        previews.set_visible(false, drop);
        previews.accept(Response::Finished(None), drop);
        assert!(queue.is_empty());
        previews.set_visible(true, drop);
        assert_eq!(queue.try_recv().unwrap().request, strip("new"));
    }

    #[test]
    fn image_adoption_validates_length_and_keeps_pixel_order() {
        let image = picture(Frame {
            width: 1,
            height: 1,
            bgra: vec![2, 5, 9, 255],
        })
        .unwrap();
        assert_eq!(image.as_bytes(0).unwrap(), &[2, 5, 9, 255]);
        assert!(
            picture(Frame {
                width: 2,
                height: 1,
                bgra: vec![0; 4]
            })
            .is_none()
        );
        assert!(
            picture(Frame {
                width: 0,
                height: 0,
                bgra: vec![]
            })
            .is_none()
        );
    }
}
