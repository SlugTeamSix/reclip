//! One directory of local MP4 files. A partially written export is never indexed.
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub path: PathBuf,
    pub name: String,
    pub modified: SystemTime,
    pub bytes: u64,
}

impl Clip {
    /// Check that the file still matches the gallery entry. Keep this handle
    /// alive during export so Windows also blocks writes and replacement
    /// between a metadata read, the render, and any size-limit retry.
    pub fn open_for_export(&self) -> io::Result<fs::File> {
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            options.share_mode(FILE_SHARE_READ);
        }
        let file = options.open(&self.path)?;
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.len() != self.bytes
            || meta.modified().unwrap_or(SystemTime::UNIX_EPOCH) != self.modified
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The clip changed since it was opened",
            ));
        }
        Ok(file)
    }
}

pub fn scan(folder: &Path) -> io::Result<Vec<Clip>> {
    let mut clips = Vec::new();
    for entry in fs::read_dir(folder)?.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
            || entry.file_name().to_string_lossy().starts_with('.')
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        clips.push(Clip {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path,
            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            bytes: meta.len(),
        });
    }
    clips.sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then(b.name.cmp(&a.name)));
    Ok(clips)
}

pub fn open_folder(folder: &Path) -> io::Result<()> {
    if !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Folder is unavailable",
        ));
    }
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    #[cfg(not(windows))]
    let mut command = Command::new("xdg-open");
    spawn(command.arg(folder))
}

pub fn reveal(path: &Path) -> io::Result<()> {
    if !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Clip is unavailable",
        ));
    }
    #[cfg(windows)]
    {
        spawn(Command::new("explorer.exe").arg("/select,").arg(path))
    }
    #[cfg(not(windows))]
    {
        open_folder(path.parent().unwrap_or(Path::new(".")))
    }
}

fn spawn(command: &mut Command) -> io::Result<()> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exporting_a_changed_clip_requires_a_refresh() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("fixture.mp4");
        fs::write(&path, b"old video").unwrap();
        let clip = scan(folder.path()).unwrap().pop().unwrap();
        let lock = clip.open_for_export().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"old video");
        #[cfg(windows)]
        {
            assert!(fs::write(&path, b"modified").is_err());
            assert!(fs::remove_file(&path).is_err());
        }
        drop(lock);
        let mut stale = clip.clone();
        stale.modified = SystemTime::UNIX_EPOCH;
        assert!(stale.open_for_export().is_err());
        fs::write(&path, b"different video").unwrap();
        assert!(clip.open_for_export().is_err());
        assert!(scan(folder.path()).unwrap()[0].open_for_export().is_ok());
    }

    #[test]
    fn gallery_ignores_unpublished_and_empty_files() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "saved.MP4",
            "Reclip 午後.mp4",
            ".work.mp4",
            "tmp.mp4.part",
            "notes.txt",
        ] {
            fs::write(temp.path().join(name), b"clip").unwrap();
        }
        fs::write(temp.path().join("empty.mp4"), []).unwrap();
        fs::create_dir(temp.path().join("folder.mp4")).unwrap();
        let clips = scan(temp.path()).unwrap();
        assert_eq!(clips.len(), 2);
        assert!(
            clips
                .iter()
                .any(|c| c.name == "Reclip 午後" && c.bytes == 4)
        );
        assert!(clips.iter().any(|c| c.name == "saved"));
        assert!(clips[0].modified >= clips[1].modified);
    }
}
