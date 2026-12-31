//! Per-user Windows startup and the optional save confirmation.
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    io,
    mem::size_of_val,
    os::windows::ffi::OsStrExt,
    path::Path,
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT, SND_NOSTOP, SND_SYNC},
        System::Registry::{
            HKEY_CURRENT_USER, REG_SZ, RRF_NOEXPAND, RRF_RT_ANY, RRF_RT_REG_BINARY,
            RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
        },
    },
    core::{PCWSTR, w},
};

const RUN: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
/// Where Task Manager and Windows Settings keep their own switch for an entry.
const APPROVED: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const ENTRY: PCWSTR = w!("Reclip");
const COMMAND_LIMIT: usize = 260;

fn command(exe: &Path) -> Result<Vec<u16>> {
    let mut line = OsString::from("\"");
    line.push(exe);
    line.push("\" --tray");
    let mut units: Vec<_> = line.encode_wide().collect();
    ensure!(
        units.len() <= COMMAND_LIMIT,
        "Windows startup commands are limited to 260 characters. Move Reclip to a shorter path."
    );
    units.push(0);
    Ok(units)
}

fn current_command() -> Result<Vec<u16>> {
    command(&std::env::current_exe().context("Can't locate reclip.exe")?)
}

/// Compare the entire command before changing anything. Another copy might own
/// the same name. Moving or deleting that copy leaves an entry which only
/// fails at sign-in, so it's ours to replace.
fn owns(entry: &[u16], command: &[u16]) -> bool {
    let text = |units: &[u16]| {
        let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        String::from_utf16(&units[..end]).ok()
    };
    let (Some(entry), Some(command)) = (text(entry), text(command)) else {
        return false;
    };
    entry.to_lowercase() == command.to_lowercase()
}

fn abandoned(entry: &[u16]) -> bool {
    let end = entry.iter().position(|&c| c == 0).unwrap_or(entry.len());
    let Ok(text) = String::from_utf16(&entry[..end]) else {
        return false;
    };
    let Some(exe) = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix("\" --tray"))
        .map(Path::new)
    else {
        return false;
    };
    let ours = exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("reclip.exe"));
    // A missing drive could come back. Only trust a folder we can look into.
    let reachable = exe.components().next().is_some_and(|root| {
        let mut root = std::path::PathBuf::from(root.as_os_str());
        root.push("\\");
        root.is_dir()
    });
    ours && reachable && matches!(exe.try_exists(), Ok(false))
}

fn registered(command: &[u16]) -> Result<bool> {
    let mut value = [0_u16; COMMAND_LIMIT + 1];
    let mut bytes = size_of_val(&value) as u32;
    let mut kind = 0;
    // SAFETY: All strings are static and terminated. The output buffer is
    // writable for exactly the byte count passed in.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            ENTRY,
            RRF_RT_ANY | RRF_NOEXPAND,
            &mut kind,
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    match result {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
        ERROR_SUCCESS if kind == REG_SZ && owns(&value, command) => Ok(true),
        ERROR_SUCCESS if kind == REG_SZ && abandoned(&value) => Ok(false),
        ERROR_SUCCESS | ERROR_MORE_DATA => bail!(
            "Another startup entry uses the name Reclip. Turn off startup in the old copy first."
        ),
        code => Err(io::Error::from_raw_os_error(code as i32))
            .context("Can't read the Windows startup entry"),
    }
}

/// Whether the user turned the entry off in Task Manager or Windows Settings.
/// Windows sets the lowest bit of the first byte, and has no value by default.
fn turned_off(entry: PCWSTR) -> bool {
    let mut value = [0_u8; 32];
    let mut bytes = size_of_val(&value) as u32;
    // SAFETY: The strings are static and terminated. The output buffer is
    // writable for exactly the byte count passed in.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED,
            entry,
            RRF_RT_REG_BINARY,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    result == ERROR_SUCCESS && bytes != 0 && value[0] & 1 != 0
}

/// Go back to the default, which is on.
fn turn_back_on(entry: PCWSTR) -> Result<()> {
    if !turned_off(entry) {
        return Ok(());
    }
    // SAFETY: Removes one named value from the current user's hive.
    let result = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, entry) };
    ensure!(
        result == ERROR_SUCCESS,
        "Windows has turned off this startup entry. Turn Reclip on in Task Manager → Startup apps."
    );
    Ok(())
}

pub fn start_on_login() -> bool {
    current_command()
        .and_then(|cmd| registered(&cmd))
        .is_ok_and(|registered| registered && !turned_off(ENTRY))
}

pub fn set_start_on_login(enabled: bool) -> Result<()> {
    let cmd = current_command()?;
    let registered = registered(&cmd)?;
    if enabled {
        turn_back_on(ENTRY)?;
    }
    if registered == enabled {
        return Ok(());
    }
    // SAFETY: The REG_SZ data is quoted, NUL terminated and valid for
    // this synchronous call. Only our named value in the current user hive
    // is ever created or removed.
    let result = unsafe {
        if enabled {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                ENTRY,
                REG_SZ,
                cmd.as_ptr().cast(),
                size_of_val(cmd.as_slice()) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, ENTRY)
        }
    };
    if result != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(result as i32))
            .context("Can't change the Windows startup entry");
    }
    Ok(())
}

// A single quiet 100 ms chirp, with a 4 ms attack and a soft tail.
fn confirmation() -> impl ExactSizeIterator<Item = i16> {
    (0..4800).map(|i| {
        let t = i as f32 / 4799.;
        let envelope = (i as f32 / 192.).min(1.) * (1. - t).powi(2);
        let phase = std::f32::consts::TAU * i as f32 / 48000. * (700. + 300. * t);
        (phase.sin() * envelope * 4200.) as i16
    })
}

pub fn save_sound() {
    // Opening an output device can block. Keep it off the recorder thread
    // and skip overlapping requests, even if a driver stops responding.
    static PLAYING: AtomicBool = AtomicBool::new(false);
    if PLAYING.swap(true, Ordering::Relaxed) {
        return;
    }
    let worker = thread::Builder::new().name("save-sound".into()).spawn(|| {
        play_tone(confirmation());
        PLAYING.store(false, Ordering::Relaxed);
    });
    if worker.is_err() {
        PLAYING.store(false, Ordering::Relaxed);
    }
}

/// Play a short 48 kHz mono sound on the calling worker.
pub(crate) fn play_tone(samples: impl ExactSizeIterator<Item = i16>) -> bool {
    if !(1..=48000).contains(&samples.len()) {
        return false;
    }
    let length = samples.len() as u32 * 2;
    let mut wave = Vec::with_capacity(44 + length as usize);
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + length).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wave.extend_from_slice(&48000u32.to_le_bytes());
    wave.extend_from_slice(&96000u32.to_le_bytes());
    wave.extend_from_slice(b"\x02\0\x10\0data");
    wave.extend_from_slice(&length.to_le_bytes());
    for sample in samples {
        wave.extend_from_slice(&sample.to_le_bytes());
    }
    // An iterator's length hint alone cannot establish the bounds of
    // the buffer passed to the Win32 API.
    if wave.len() != 44 + length as usize {
        return false;
    }
    // SAFETY: SND_SYNC keeps the WAV allocation alive throughout playback.
    unsafe {
        PlaySoundW(
            wave.as_ptr().cast(),
            null_mut(),
            SND_SYNC | SND_MEMORY | SND_NODEFAULT | SND_NOSTOP,
        ) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_command_quotes_the_path_and_limits_utf16_units() {
        let cmd = command(Path::new(r"C:\Test 🎙\reclip.exe")).unwrap();
        assert_eq!(
            String::from_utf16(&cmd).unwrap(),
            "\"C:\\Test 🎙\\reclip.exe\" --tray\0"
        );
        let path = format!(r"C:\{}\reclip.exe", "a".repeat(237));
        assert_eq!(command(Path::new(&path)).unwrap().len(), 261);
        assert!(command(Path::new(&path.replace('a', "🎙"))).is_err());
    }

    // Uses its own name, so the real entry and its switch stay as they are.
    #[test]
    #[ignore = "writes a temporary value to the current user's registry"]
    fn the_task_manager_switch_is_read_and_cleared() {
        use windows_sys::Win32::System::Registry::REG_BINARY;
        let name: Vec<_> = format!("Reclip test {}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect();
        let entry = name.as_ptr();
        let set = |first: u8| {
            let mut value = [0_u8; 12];
            value[0] = first;
            // SAFETY: The name is terminated and the data outlives the call.
            let result = unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    APPROVED,
                    entry,
                    REG_BINARY,
                    value.as_ptr().cast(),
                    12,
                )
            };
            assert_eq!(result, ERROR_SUCCESS);
        };
        assert!(!turned_off(entry));
        for (first, off) in [(2, false), (3, true), (6, false), (7, true)] {
            set(first);
            assert_eq!(turned_off(entry), off, "{first}");
        }
        turn_back_on(entry).unwrap();
        assert!(!turned_off(entry));
        // SAFETY: The value is gone, so there is nothing left to delete.
        let left = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, entry) };
        assert_eq!(left, ERROR_FILE_NOT_FOUND);
    }

    #[test]
    fn a_startup_entry_is_only_replaced_once_its_copy_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("reclip.exe");
        let entry = command(&exe).unwrap();
        assert!(owns(&entry, &entry));
        let shouted = command(Path::new(&exe.to_str().unwrap().to_uppercase())).unwrap();
        assert!(owns(&shouted, &entry));
        assert!(!owns(
            &command(&dir.path().join("b/reclip.exe")).unwrap(),
            &entry
        ));
        assert!(abandoned(&entry));
        std::fs::write(&exe, b"copy").unwrap();
        assert!(!abandoned(&entry));
        // Another program's entry, or a copy on a drive that isn't connected.
        assert!(!abandoned(&command(&dir.path().join("other.exe")).unwrap()));
        let units = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<_>>();
        assert!(!abandoned(&units("reclip.exe --tray")));
        let free = (b'D'..=b'Z')
            .map(|letter| format!("{}:\\", letter as char))
            .find(|root| !Path::new(root).exists());
        if let Some(root) = free {
            assert!(!abandoned(&units(&format!("\"{root}reclip.exe\" --tray"))));
        }
    }

    #[test]
    fn confirmation_is_short_and_fades_at_both_ends() {
        let samples: Vec<_> = confirmation().collect();
        assert_eq!(samples.len(), 4800);
        assert_eq!(samples.first(), Some(&0));
        assert_eq!(samples.last(), Some(&0));
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((3500..=4200).contains(&peak));
    }
}
