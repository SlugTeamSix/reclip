//! Bounded channels keep pipe writes, video decoding and file I/O off the UI thread.
use std::{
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
                    eprintln!("Reclip received an invalid recorder update");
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
    // GPUI expects BGRA pixels in image's nominal RGBA container. Keep the
    // decoder allocation and hand it directly to the renderer.
    let pixels = image::RgbaImage::from_raw(frame.width, frame.height, frame.bgra)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(pixels)])))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Card(Clip),
    Strip(Clip, u64),
}

impl Request {
    pub fn clip(&self) -> &Clip {
        match self {
            Self::Card(clip) | Self::Strip(clip, _) => clip,
        }
    }
}

fn cell_time(duration: u64, slot: usize) -> u64 {
    duration.saturating_mul(2 * slot as u64 + 1) / (2 * CELLS)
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
                let (info, image) = card(&clip.path, 416).ok()?;
                Some((picture(image)?, info.duration_ms))
            }
            Request::Strip(clip, duration) => {
                let reader = ThumbnailReader::open(&clip.path, 176).ok()?;
                self.fill(
                    *duration,
                    |ms| reader.frame(ms).ok().and_then(picture),
                    post,
                );
                None
            }
        }
    }

    fn fill(
        &self,
        duration: u64,
        mut frame: impl FnMut(u64) -> Option<Picture>,
        post: &Sender<Response>,
    ) {
        for index in 0..CELLS as usize {
            if self.cancelled() {
                break;
            }
            // Leave a gap on a failed seek. Later frames still belong at
            // their original time, even when some earlier cells are empty.
            if let Some(image) = frame(cell_time(duration, index))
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

struct Cached {
    request: Request,
    duration: u64,
    images: Vec<Option<Picture>>,
}

impl Cached {
    fn release(&mut self, drop_image: impl FnMut(Picture)) {
        self.images.drain(..).flatten().for_each(drop_image);
    }
}

/// Keep only the visible cards and current filmstrip. Dispatch one decode at
/// a time so scrolling cannot queue stale files or duplicate in-flight work.
pub struct Previews {
    wanted: Vec<Request>,
    cache: Vec<Cached>,
    active: Option<Arc<Job>>,
    partial: Vec<Option<Picture>>,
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
            cache: vec![],
            active: None,
            partial: vec![],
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

    fn update_wanted(&mut self, wanted: Vec<Request>, mut drop_image: impl FnMut(Picture)) {
        if self.wanted == wanted {
            return;
        }
        self.cache.retain_mut(|item| {
            if wanted.contains(&item.request) {
                return true;
            }
            item.release(&mut drop_image);
            false
        });
        self.wanted = wanted;
        if self
            .active
            .as_ref()
            .is_some_and(|job| !self.wanted.contains(&job.request))
        {
            self.cancel_strip(drop_image);
        }
        self.schedule();
    }

    // Retry on explicit refresh only. An unchanged file can become readable
    // after a temporary lock, and a permanently bad file must not loop.
    pub fn retry_failed(&mut self, mut drop_image: impl FnMut(Picture)) {
        self.cache.retain_mut(|item| {
            if item.images.iter().all(Option::is_some) {
                return true;
            }
            item.release(&mut drop_image);
            false
        });
        self.schedule();
    }

    fn cancel_strip(&mut self, drop_image: impl FnMut(Picture)) {
        if let Some(job) = &self.active
            && matches!(job.request, Request::Strip(..))
        {
            job.cancelled.store(true, Ordering::Relaxed);
            self.partial.drain(..).flatten().for_each(drop_image);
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
            && let Some(request) = self
                .wanted
                .iter()
                .find(|item| !self.cache.iter().any(|cached| cached.request == **item))
        {
            let job = Arc::new(Job::new(request.clone()));
            if self.requests.try_send(job.clone()).is_ok() {
                if matches!(request, Request::Strip(..)) {
                    self.partial.resize(CELLS as usize, None);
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

    pub fn accept(&mut self, response: Response) {
        match response {
            Response::Cell(index, image) => {
                if let Some(slot) = self.partial.get_mut(index) {
                    *slot = Some(image);
                }
            }
            Response::Finished(card) => {
                self.on_finish = None;
                if let Some(job) = self.active.take()
                    && !job.cancelled()
                    && self.wanted.contains(&job.request)
                {
                    let (images, duration) = match &job.request {
                        Request::Strip(_, duration) => {
                            (std::mem::take(&mut self.partial), *duration)
                        }
                        Request::Card(_) => match card {
                            Some((image, duration)) => (vec![Some(image)], duration),
                            None => (vec![None], 0),
                        },
                    };
                    self.cache.push(Cached {
                        request: job.request.clone(),
                        duration,
                        images,
                    });
                }
                self.schedule();
            }
        }
    }

    pub fn card(&self, clip: &Clip) -> Option<(Picture, u64)> {
        self.cache.iter().find_map(|item| {
            if matches!(&item.request, Request::Card(c) if c == clip) {
                Some((item.images.first()?.clone()?, item.duration))
            } else {
                None
            }
        })
    }

    pub fn card_failed(&self, clip: &Clip) -> bool {
        self.cache.iter().any(|item| {
            matches!(&item.request, Request::Card(c) if c == clip)
                && item.images.iter().all(Option::is_none)
        })
    }

    pub fn strip(&self) -> &[Option<Picture>] {
        if !self.partial.is_empty() {
            return &self.partial;
        }
        self.cache
            .iter()
            .find(|r| matches!(r.request, Request::Strip(..)))
            .map_or(&[], |r| &r.images)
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
    fn refresh_only_retries_missing_images_once() {
        let (mut previews, queue) = previews();
        previews.update_wanted(vec![request("ok"), request("failed")], drop);
        assert_eq!(queue.try_recv().unwrap().request, request("ok"));
        previews.accept(Response::Finished(Some((tiny(0), 500))));
        assert_eq!(queue.try_recv().unwrap().request, request("failed"));
        previews.accept(Response::Finished(None));
        assert!(queue.is_empty());
        previews.retry_failed(drop);
        assert_eq!(queue.try_recv().unwrap().request, request("failed"));
        assert!(previews.card(request("ok").clip()).is_some());
        previews.retry_failed(drop);
        previews.accept(Response::Finished(None));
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
        previews.accept(Response::Finished(None));
        assert!(released.is_closed());
        assert!(queue.is_empty());
        previews.set_searching(true);
        previews.set_visible(true, drop);
        previews.update_wanted(vec![request("active"), request("final query")], drop);
        previews.set_searching(false);
        assert_eq!(queue.try_recv().unwrap().request, request("final query"));
        previews.update_wanted(vec![request("active")], drop);
        previews.accept(Response::Finished(None));
        assert!(queue.is_empty());
        assert_eq!(previews.cache.len(), 1);
        assert!(previews.active.is_none());
    }

    fn strip(name: &str) -> Request {
        Request::Strip(request(name).clip().clone(), 30_920)
    }

    #[test]
    fn precise_cells_arrive_before_completion_and_a_failed_seek_leaves_its_slot_empty() {
        let (mut previews, queue) = previews();
        previews.update_wanted(vec![strip("game")], drop);
        let job = queue.try_recv().unwrap();
        let (send, images) = bounded(12);
        let mut times = Vec::new();
        job.fill(
            30_920,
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
        previews.accept(images.try_recv().unwrap());
        assert!(previews.strip()[0].is_some());
        assert!(previews.strip()[1].is_none());
        while let Ok(image) = images.try_recv() {
            previews.accept(image);
        }
        previews.accept(Response::Finished(None));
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
            30_920,
            |_| {
                read += 1;
                if read == 2 {
                    previews.accept(frames.try_recv().unwrap());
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
        previews.accept(frames.try_recv().unwrap());
        assert!(previews.strip().is_empty());
        assert!(!released.is_closed() && queue.is_empty());
        previews.accept(Response::Finished(None));
        assert!(released.is_closed());
        assert_eq!(queue.try_recv().unwrap().request, strip("new"));
        assert!(previews.strip().iter().all(Option::is_none));
        previews.set_visible(false, drop);
        previews.accept(Response::Finished(None));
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
