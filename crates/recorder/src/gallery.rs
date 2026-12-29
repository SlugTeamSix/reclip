//! The editor is a disposable child. Pipes are private to this process pair.
//! One replaceable state snapshot prevents a busy editor blocking recording.
use crate::{Input, platform};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use reclip_core::Snapshot;
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        mpsc::{Sender, SyncSender, sync_channel},
    },
    thread,
};

pub struct Gallery {
    child: Child,
    latest: Arc<Mutex<Option<Snapshot>>>,
    wake: SyncSender<()>,
}

impl Gallery {
    pub fn open(tx: Sender<Input>) -> Result<Self> {
        let name = if cfg!(windows) {
            "reclip-gallery.exe"
        } else {
            "reclip-gallery"
        };
        let exe = std::env::current_exe()?.with_file_name(name);
        let mut child = Command::new(&exe)
            .arg("--linked")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| {
                format!(
                    "Cannot open {}. Keep both Reclip programs in one folder.",
                    exe.display()
                )
            })?;
        let pid = child.id();
        let input = child
            .stdout
            .take()
            .context("Gallery command pipe was unavailable")?;
        let mut output = child
            .stdin
            .take()
            .context("Gallery state pipe was unavailable")?;
        thread::Builder::new()
            .name("gallery-commands".into())
            .spawn(move || {
                for line in BufReader::new(input).lines().map_while(Result::ok) {
                    if let Ok(command) = serde_json::from_str(&line)
                        && tx.send(Input::GalleryCommand(pid, command)).is_err()
                    {
                        return;
                    }
                }
                let _ = tx.send(Input::Closed(pid));
            })?;

        let latest = Arc::new(Mutex::new(None));
        let shared = latest.clone();
        let (wake, receiver) = sync_channel(1);
        thread::Builder::new()
            .name("gallery-state".into())
            .spawn(move || {
                while receiver.recv().is_ok() {
                    let Some(state) = shared.lock().take() else {
                        continue;
                    };
                    let Ok(mut line) = serde_json::to_vec(&state) else {
                        continue;
                    };
                    line.push(b'\n');
                    if output
                        .write_all(&line)
                        .and_then(|_| output.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(Self {
            child,
            latest,
            wake,
        })
    }

    pub fn send(&self, state: &Snapshot) {
        *self.latest.lock() = Some(state.clone());
        let _ = self.wake.try_send(());
    }
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn activate(&mut self) -> bool {
        if matches!(self.child.try_wait(), Ok(None)) {
            platform::focus_gallery(self.pid());
            true
        } else {
            false
        }
    }

    pub fn close(self) {
        let Self {
            mut child, wake, ..
        } = self;
        // Signal EOF. The editor can shut its media workers down on the UI thread.
        drop(wake);
        thread::spawn(move || {
            if let Ok(status) = child.wait()
                && !status.success()
            {
                platform::show_error(&format!(
                    "The Reclip gallery exited unexpectedly ({status}). The recorder is still in the tray."
                ));
            }
        });
    }
}
