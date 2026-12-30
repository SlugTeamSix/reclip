//! Small copies of game icons, taken from the game's own window while it was
//! recording. They are stored as plain pixels, so neither program needs an
//! image decoder and nothing is ever downloaded.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 4] = b"RICO";
const MAX_SIDE: u32 = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameIcon {
    pub width: u32,
    pub height: u32,
    /// Straight alpha, four bytes per pixel, top row first.
    pub bgra: Vec<u8>,
}

/// The gallery reads the folder the recorder writes beside its settings.
pub fn folder() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?;
    Some(base.data_local_dir().join("Reclip").join("icons"))
}

/// Labels come from executable names, which are already valid filenames. Reject
/// anything else, such as a hand-edited game name in a catalog.
fn file(folder: &Path, game: &str) -> Option<PathBuf> {
    let valid = !game.is_empty()
        && game.len() <= 240
        && !game
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c));
    valid.then(|| folder.join(format!("{}.icon", game.to_lowercase())))
}

impl GameIcon {
    pub fn new(width: u32, height: u32, bgra: Vec<u8>) -> Option<Self> {
        let sides = 1..=MAX_SIDE;
        (sides.contains(&width)
            && sides.contains(&height)
            && bgra.len() == (width * height * 4) as usize
            && bgra.iter().skip(3).step_by(4).any(|alpha| *alpha != 0))
        .then_some(Self {
            width,
            height,
            bgra,
        })
    }

    pub fn load(folder: &Path, game: &str) -> Option<Self> {
        let path = file(folder, game)?;
        let limit = u64::from(MAX_SIDE * MAX_SIDE * 4) + 8;
        if fs::metadata(&path).ok()?.len() > limit {
            return None;
        }
        let data = fs::read(path).ok()?;
        let (header, pixels) = data.split_at_checked(8)?;
        if header[..4] != *MAGIC {
            return None;
        }
        let side = |at: usize| u32::from(u16::from_le_bytes([header[at], header[at + 1]]));
        Self::new(side(4), side(6), pixels.to_vec())
    }

    /// Replace the stored copy only when a game's icon has changed.
    pub fn store(&self, folder: &Path, game: &str) -> io::Result<()> {
        let path = file(folder, game).ok_or(io::ErrorKind::InvalidInput)?;
        if Self::load(folder, game).as_ref() == Some(self) {
            return Ok(());
        }
        fs::create_dir_all(folder)?;
        let mut output = tempfile::NamedTempFile::new_in(folder)?;
        output.write_all(MAGIC)?;
        output.write_all(&(self.width as u16).to_le_bytes())?;
        output.write_all(&(self.height as u16).to_le_bytes())?;
        output.write_all(&self.bgra)?;
        output.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_round_trip_and_reject_damaged_or_unsafe_files() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("icons");
        assert!(GameIcon::load(&folder, "Squad").is_none());
        let icon = GameIcon::new(2, 1, vec![1, 2, 3, 255, 5, 6, 7, 0]).unwrap();
        icon.store(&folder, "Squad").unwrap();
        assert_eq!(GameIcon::load(&folder, "squad"), Some(icon.clone()));
        let other = GameIcon::new(1, 1, vec![9, 9, 9, 128]).unwrap();
        other.store(&folder, "Squad").unwrap();
        assert_eq!(GameIcon::load(&folder, "Squad"), Some(other));
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        for name in ["", "../Squad", "a:b", "a\\b", "FiveM_*"] {
            assert!(icon.store(&folder, name).is_err());
            assert!(GameIcon::load(&folder, name).is_none());
        }
        for data in [
            &b"RICO"[..],
            b"RICO\x02\0\x02\0abcd",
            b"PNG!\x01\0\x01\0abcd",
        ] {
            fs::write(folder.join("squad.icon"), data).unwrap();
            assert!(GameIcon::load(&folder, "Squad").is_none());
        }
        // Wrong size, no pixels and fully transparent.
        assert!(GameIcon::new(2, 2, vec![255; 4]).is_none());
        assert!(GameIcon::new(0, 1, vec![]).is_none());
        assert!(GameIcon::new(1, 1, vec![9, 9, 9, 0]).is_none());
        assert!(GameIcon::new(257, 1, vec![255; 257 * 4]).is_none());
    }
}
