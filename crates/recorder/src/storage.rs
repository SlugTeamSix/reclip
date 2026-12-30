//! Automatic cleanup runs on demand and only in the tray. The MP4 writer
//! never waits for the shell or a pending recycle to finish.
use reclip_core::library::catalog::Store;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
};

use crate::{Input, platform};

#[derive(Default)]
pub struct Maintenance {
    pending: Vec<PathBuf>,
    active: Option<Cleanup>,
}

struct Cleanup {
    folder: PathBuf,
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Maintenance {
    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn request(&mut self, folder: &Path) {
        if !self.pending.iter().any(|p| p == folder) {
            self.pending.push(folder.to_path_buf());
        }
    }

    /// True while the gallery needs to wait for the current shell operation.
    pub fn pause(&mut self) -> bool {
        if let Some(worker) = &self.active {
            worker.cancel.store(true, Ordering::Release);
            let folder = worker.folder.clone();
            self.request(&folder);
            true
        } else {
            false
        }
    }

    pub fn start_next(&mut self, tx: &Sender<Input>) -> io::Result<()> {
        if self.active.is_some() {
            return Ok(());
        }
        let Some(folder) = self.pending.pop() else {
            return Ok(());
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let directory = folder.clone();
        let send = tx.clone();
        let thread = thread::Builder::new()
            .name("replay-storage".into())
            .spawn(move || {
                platform::writer_priority();
                let result = std::panic::catch_unwind(|| {
                    Store::for_folder(&directory)?.cleanup(|| stop.load(Ordering::Acquire))
                })
                .unwrap_or_else(|_| Err(io::Error::other("Storage cleanup stopped unexpectedly")));
                let _ = send.send(Input::Cleaned(result));
            })?;
        self.active = Some(Cleanup {
            folder,
            cancel,
            thread,
        });
        Ok(())
    }

    /// Returns the pending request to open the gallery after cancellation.
    pub fn finish(&mut self) -> bool {
        let Some(worker) = self.active.take() else {
            return false;
        };
        let _ = worker.thread.join();
        worker.cancel.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn storage_work_coalesces_and_requeues_on_gallery_open() {
        let mut work = Maintenance::default();
        let path = Path::new("game");
        work.request(path);
        work.request(path);
        assert_eq!(work.pending.len(), 1);
        let cancel = Arc::new(AtomicBool::new(false));
        work.active = Some(Cleanup {
            folder: work.pending.pop().unwrap(),
            cancel: cancel.clone(),
            thread: thread::spawn(|| {}),
        });
        assert!(work.pause());
        assert!(work.pause());
        assert!(cancel.load(Ordering::Acquire));
        assert!(work.finish());
        assert!(!work.finish());
        assert!(!work.pause());
        assert!(work.active.is_none());
        assert_eq!(work.pending, [path]);
    }
}
