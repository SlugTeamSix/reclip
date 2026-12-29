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
