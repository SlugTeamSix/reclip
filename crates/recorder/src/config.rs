use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use directories::BaseDirs;
use reclip_core::{MAX_SECONDS, MIN_SECONDS, Settings};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub paused: bool,
    #[serde(flatten)]
    pub settings: Settings,
}

pub fn location() -> Result<PathBuf> {
    let dirs = BaseDirs::new().context("Cannot find the current user's settings folder")?;
    Ok(dirs.data_local_dir().join("Reclip").join("settings.json"))
}

pub fn load(path: &Path) -> Result<Preferences> {
    let bytes = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Preferences::default()),
        Err(e) => return Err(e).context("Cannot read Reclip settings"),
    };
    let mut config: Preferences =
        serde_json::from_slice(&bytes).context("Invalid Reclip settings")?;
    let settings = &mut config.settings;
    settings.buffer_seconds = settings.buffer_seconds.clamp(MIN_SECONDS, MAX_SECONDS);
    ensure!(
        settings.folder.is_absolute(),
        "The clips folder must be an absolute path"
    );
    let mut games: Vec<String> = Vec::new();
    for entry in &settings.games {
        let name = executable(entry)?;
        if !games.iter().any(|g| g.eq_ignore_ascii_case(&name)) {
            games.push(name);
        }
    }
    settings.games = games;
    Ok(config)
}

pub fn store(path: &Path, config: &Preferences) -> Result<()> {
    store_json(path, config)
}

pub fn store_json(path: &Path, config: &impl Serialize) -> Result<()> {
    let dir = path.parent().context("Cannot find settings folder")?;
    fs::create_dir_all(dir).context("Cannot create settings folder")?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, config)?;
    file.as_file().sync_all()?;
    file.persist(path).context("Cannot replace settings file")?;
    Ok(())
}

pub fn check_folder(folder: &Path) -> Result<()> {
    ensure!(folder.is_absolute(), "Choose an absolute path for clips");
    fs::create_dir_all(folder).with_context(|| format!("Cannot open {}", folder.display()))?;
    // Test creation on the chosen volume. Do not move/delete existing clips.
    let probe = tempfile::Builder::new()
        .prefix(".reclip-check-")
        .tempfile_in(folder)
        .with_context(|| format!("Cannot write to {}", folder.display()))?;
    probe.close()?;
    Ok(())
}

pub fn executable(input: &str) -> Result<String> {
    let value = input.trim();
    ensure!(
        value.len() > 4
            && value.encode_utf16().count() <= 255
            && value.to_ascii_lowercase().ends_with(".exe")
            && !value
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
            && !value.eq_ignore_ascii_case("reclip.exe")
            && !value.eq_ignore_ascii_case("reclip-gallery.exe"),
        "Enter a game filename such as cs2.exe"
    );
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_pause_and_empty_watch_list_without_touching_old_clips() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings/settings.json");
        let mut pref = load(&path).unwrap();
        assert_eq!(pref.settings.buffer_seconds, 30);
        pref.settings.folder = root.path().join("My clips 🎮");
        check_folder(&pref.settings.folder).unwrap();
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        let clip = pref.settings.folder.join("round.mp4");
        fs::write(&clip, b"old clip").unwrap();
        pref.paused = true;
        pref.settings.games.clear();
        pref.settings.folder = root.path().join("new");
        check_folder(&pref.settings.folder).unwrap();
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        assert_eq!(fs::read(&clip).unwrap(), b"old clip");
    }

    #[test]
    fn manually_edited_settings_are_validated() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            r#"{"buffer_seconds":250,"games":["GAME.Exe","game.exe"]}"#,
        )
        .unwrap();
        let mut pref = load(&path).unwrap();
        assert_eq!(pref.settings.save_key, reclip_core::SaveKey::F8);
        assert!(!pref.settings.hide_capture_border);
        // Settings saved by builds before update reminders still load.
        assert!(pref.settings.update_reminders);
        assert!(pref.settings.mic_enabled());
        pref.settings.microphone = false;
        pref.settings.update_reminders = false;
        pref.settings.hide_capture_border = true;
        for key in reclip_core::SaveKey::ALL {
            pref.settings.save_key = key;
            store(&path, &pref).unwrap();
            assert_eq!(load(&path).unwrap(), pref);
        }
        fs::write(&path, r#"{"save_key":"F12"}"#).unwrap();
        assert!(load(&path).is_err());
        assert_eq!(pref.settings.buffer_seconds, 120);
        assert_eq!(pref.settings.games, ["GAME.Exe"]);
        for name in [
            "*.exe",
            ".exe",
            "game",
            "dir/game.exe",
            r"C:\game.exe",
            "Reclip.exe",
        ] {
            assert!(executable(name).is_err());
        }
    }
}
