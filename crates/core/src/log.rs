//! A small troubleshooting log in the system temp folder, where Windows can
//! clean it up. It stays on this PC. A failed write never affects recording.
use std::{
    fmt::Display,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

// Keep the current file and one earlier one per program.
const LIMIT: u64 = 512 * 1024;

struct Log {
    path: PathBuf,
    file: File,
    bytes: u64,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);

pub fn folder() -> PathBuf {
    std::env::temp_dir().join("Reclip")
}

/// Start logging to `<name>.log` and include panics from every thread. Until
/// this is called, as in tests, `write` does nothing.
pub fn start(name: &str) {
    let Ok(log) = Log::open(folder().join(name).with_extension("log")) else {
        return;
    };
    *LOG.lock().unwrap_or_else(PoisonError::into_inner) = Some(log);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        write(format_args!(
            "PANIC in {}: {info}",
            thread.name().unwrap_or("unnamed thread")
        ));
        previous(info);
    }));
}

/// For occasional events and errors. Never call this for each frame.
pub fn write(message: impl Display) {
    let text = message.to_string();
    if let Some(log) = &mut *LOG.lock().unwrap_or_else(PoisonError::into_inner) {
        let _ = log.append(&text);
    }
}

impl Log {
    fn open(path: PathBuf) -> io::Result<Self> {
        fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
        let file = File::options().create(true).append(true).open(&path)?;
        let bytes = file.metadata()?.len();
        Ok(Self { path, file, bytes })
    }

    fn append(&mut self, text: &str) -> io::Result<()> {
        if self.bytes >= LIMIT {
            // On failure keep appending rather than losing the event.
            if fs::rename(&self.path, self.path.with_extension("old.log")).is_ok() {
                *self = Self::open(self.path.clone())?;
            } else {
                self.bytes = 0;
            }
        }
        // One event per line. Indent the rest of a multi-line error.
        let line = format!(
            "{} {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"),
            text.trim_end().replace('\n', "\n    ")
        );
        self.file.write_all(line.as_bytes())?;
        self.bytes += line.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_append_across_launches_and_old_files_stay_bounded() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("recorder.log");
        Log::open(path.clone()).unwrap().append("first").unwrap();
        let mut log = Log::open(path.clone()).unwrap();
        log.append("second\ndetail\n").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 3);
        assert!(text.contains(" first\n") && text.ends_with(" second\n    detail\n"));
        let long = "x".repeat(64 * 1024);
        for _ in 0..40 {
            log.append(&long).unwrap();
        }
        let files: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .collect();
        assert_eq!(files.len(), 2);
        assert!(files.iter().all(|bytes| *bytes < LIMIT + 70 * 1024));
    }
}
