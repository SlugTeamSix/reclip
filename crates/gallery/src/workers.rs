//! Bounded channels keep pipe writes, video decoding and file I/O off the UI thread.
use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::Arc,
    thread,
};

use async_channel::{Receiver, Sender, bounded};
use gpui::{App, RenderImage};
use reclip_core::{Command, Snapshot, library::Clip};
use reclip_media::{ExportControl, ExportOptions, ExportProgress, Frame, card, thumbnails};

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

pub struct Response {
    request: Request,
    duration: u64,
    images: Vec<Picture>,
}

impl Request {
    pub fn clip(&self) -> &Clip {
        match self {
            Self::Card(clip) | Self::Strip(clip, _) => clip,
        }
    }

    fn decode(self) -> Response {
        let (duration, frames) = match &self {
            Self::Card(clip) => match card(&clip.path, 416) {
                Ok((info, image)) => (info.duration_ms, Ok(vec![image])),
                Err(err) => (0, Err(err)),
            },
            Self::Strip(clip, duration) => {
                let times = (0..CELLS)
                    .map(|i| duration.saturating_mul(2 * i + 1) / (2 * CELLS))
                    .collect::<Vec<_>>();
                (*duration, thumbnails(&clip.path, &times, 176))
            }
        };
        let images = frames
            .unwrap_or_default()
            .into_iter()
            .filter_map(picture)
            .collect();
        Response {
            request: self,
            duration,
            images,
        }
    }
}

/// Keep only the visible cards and current filmstrip. Dispatch one decode at
/// a time so scrolling cannot queue stale files or duplicate in-flight work.
pub struct Previews {
    wanted: Vec<Request>,
    cache: Vec<Response>,
    active: Option<Clip>,
    on_finish: Option<Sender<()>>,
    visible: bool,
    searching: bool,
    requests: Sender<Request>,
    pub results: Receiver<Response>,
}

impl Previews {
    pub fn start() -> io::Result<Self> {
        let (requests, queue) = bounded::<Request>(1);
        let (post, results) = bounded(1);
        thread::Builder::new()
            .name("clip-thumbnails".into())
            .spawn(move || {
                while let Ok(request) = queue.recv_blocking() {
                    if post.send_blocking(request.decode()).is_err() {
                        return;
                    }
                }
            })?;
        Ok(Self {
            wanted: vec![],
            cache: vec![],
            active: None,
            on_finish: None,
            visible: true,
            searching: false,
            requests,
            results,
        })
    }

    pub fn request(&mut self, wanted: Vec<Request>, cx: &mut App) {
        if self.wanted == wanted {
            return;
        }
        self.cache.retain(|item| {
            if wanted.contains(&item.request) {
                return true;
            }
            for image in &item.images {
                cx.drop_image(image.clone(), None);
            }
            false
        });
        self.wanted = wanted;
        self.schedule();
    }

    // Retry on explicit refresh only. An unchanged file can become readable
    // after a temporary lock, and a permanently bad file must not loop.
    pub fn retry_failed(&mut self) {
        self.cache.retain(|response| !response.images.is_empty());
        self.schedule();
    }

    /// Let one in-flight request finish, then keep the cache warm until
    /// the window is visible again. New saves can still change the wanted set.
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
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
            && self.requests.try_send(request.clone()).is_ok()
        {
            self.active = Some(request.clip().clone());
        }
    }

    // Once removed from the wanted set, the only remaining file handle
    // can belong to a single in-flight decode. Signal its completion.
    pub fn wait_for_clip(&mut self, clip: &Clip) -> Option<Receiver<()>> {
        (self.active.as_ref() == Some(clip)).then(|| {
            let (send, receive) = bounded(1);
            self.on_finish = Some(send);
            receive
        })
    }

    pub fn accept(&mut self, response: Response) {
        self.active = None;
        self.on_finish = None;
        if self.wanted.contains(&response.request) {
            self.cache.push(response);
        }
        self.schedule();
    }

    pub fn card(&self, clip: &Clip) -> Option<(Picture, u64)> {
        self.cache.iter().find_map(|item| {
            if matches!(&item.request, Request::Card(c) if c == clip) {
                Some((item.images.first()?.clone(), item.duration))
            } else {
                None
            }
        })
    }

    pub fn card_failed(&self, clip: &Clip) -> bool {
        self.cache.iter().any(|item| {
            matches!(&item.request, Request::Card(c) if c == clip) && item.images.is_empty()
        })
    }

    pub fn strip(&self) -> &[Picture] {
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

    #[test]
    fn refresh_only_retries_missing_images_once() {
        let (requests, queue) = bounded(1);
        let mut previews = Previews {
            wanted: vec![request("ok"), request("failed")],
            cache: vec![Response {
                request: request("ok"),
                duration: 500,
                images: vec![
                    picture(Frame {
                        width: 1,
                        height: 1,
                        bgra: vec![0; 4],
                    })
                    .unwrap(),
                ],
            }],
            active: Some(request("failed").clip().clone()),
            on_finish: None,
            visible: true,
            searching: false,
            requests,
            results: bounded(1).1,
        };
        let failure = || Response {
            request: request("failed"),
            duration: 0,
            images: vec![],
        };
        previews.accept(failure());
        assert!(queue.is_empty());
        previews.retry_failed();
        assert_eq!(queue.try_recv().unwrap(), request("failed"));
        assert!(previews.card(request("ok").clip()).is_some());
        previews.retry_failed();
        previews.accept(failure());
        assert!(queue.is_empty());
    }

    #[test]
    fn scrolling_skips_queued_files_and_uses_an_active_decode_only_once() {
        let done = |name| Response {
            request: request(name),
            duration: 500,
            images: vec![],
        };
        let (requests, queue) = bounded(1);
        let mut previews = Previews {
            wanted: vec![request("active"), request("old")],
            cache: vec![],
            active: None,
            on_finish: None,
            visible: true,
            searching: false,
            requests,
            results: bounded(1).1,
        };
        previews.schedule();
        assert_eq!(queue.try_recv().unwrap(), request("active"));
        let released = previews.wait_for_clip(request("active").clip()).unwrap();
        assert!(!released.is_closed());
        assert!(previews.wait_for_clip(request("other").clip()).is_none());
        previews.wanted = vec![request("active"), request("new")];
        previews.schedule();
        assert!(queue.is_empty());
        previews.set_visible(false);
        previews.accept(done("active"));
        assert!(released.is_closed());
        assert!(queue.is_empty());
        previews.set_searching(true);
        previews.set_visible(true);
        assert!(queue.is_empty());
        previews.wanted = vec![request("active"), request("final query")];
        previews.set_searching(false);
        assert_eq!(queue.try_recv().unwrap(), request("final query"));
        previews.wanted.clear();
        previews.accept(done("final query"));
        assert!(queue.is_empty());
        assert_eq!(previews.cache.len(), 1);
        assert!(previews.active.is_none());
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
