//! List apps worth recording beside the game. This reads names only and never
//! opens an app's audio.
use std::collections::HashMap;

use anyhow::Result;
use wasapi::{DeviceEnumerator, DeviceState, Direction, SessionState};

use super::Apartment;
use crate::apps::Process;

/// Voice chat and music often sit in the tray without a window, and may not
/// have opened the sound device yet.
const COMMON: &[&str] = &[
    "Discord.exe",
    "DiscordPTB.exe",
    "DiscordCanary.exe",
    "Vesktop.exe",
    "TeamSpeak.exe",
    "ts3client_win64.exe",
    "mumble.exe",
    "Spotify.exe",
    "steamwebhelper.exe",
];

/// Process IDs with an open sound session. The ones playing now come first.
fn sessions() -> Result<Vec<u32>> {
    let _apartment = Apartment::enter()?;
    let outputs = DeviceEnumerator::new()?.get_device_collection(Direction::Render)?;
    let (mut playing, mut quiet) = (Vec::new(), Vec::new());
    for index in 0..outputs.get_nbr_devices()? {
        // A device or session can disappear while it is being read.
        let Ok(device) = outputs.get_device_at_index(index) else {
            continue;
        };
        if !matches!(device.get_state(), Ok(DeviceState::Active)) {
            continue;
        }
        let Ok(sessions) = device
            .get_iaudiosessionmanager()
            .and_then(|manager| manager.get_audiosessionenumerator())
        else {
            continue;
        };
        for index in 0..sessions.get_count().unwrap_or(0) {
            let Ok(session) = sessions.get_session(index) else {
                continue;
            };
            if let Ok(pid) = session.get_process_id()
                && pid != 0
            {
                match session.get_state() {
                    Ok(SessionState::Active) => playing.push(pid),
                    _ => quiet.push(pid),
                }
            }
        }
    }
    playing.append(&mut quiet);
    Ok(playing)
}

fn names(processes: &[Process], sessions: &[u32], windows: &[String]) -> Vec<String> {
    let by_pid: HashMap<u32, &Process> = processes.iter().map(|p| (p.pid, p)).collect();
    // Many apps play sound through a shared web component. Name the app.
    let owner = |pid: u32| {
        let mut process = by_pid.get(&pid)?;
        for _ in 0..8 {
            if !process.exe.eq_ignore_ascii_case("msedgewebview2.exe") {
                break;
            }
            process = by_pid.get(&process.parent)?;
        }
        Some(process.exe.as_str())
    };
    let running = |name: &&&str| processes.iter().any(|p| p.exe.eq_ignore_ascii_case(name));
    let mut list: Vec<String> = Vec::new();
    for exe in sessions
        .iter()
        .filter_map(|&pid| owner(pid))
        .chain(COMMON.iter().filter(running).copied())
        .chain(windows.iter().map(String::as_str))
    {
        let known = |other: &str| other.eq_ignore_ascii_case(exe);
        if !crate::apps::part_of_windows(exe) && !list.iter().any(|name| known(name)) {
            list.push(exe.to_owned());
        }
    }
    list.truncate(64);
    list
}

pub fn sound_apps() -> Result<Vec<String>> {
    let windows = crate::platform::desktop(None)?.windows;
    let windows: Vec<String> = windows.into_iter().map(|w| w.exe).collect();
    Ok(names(
        &crate::platform::processes()?,
        &sessions()?,
        &windows,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_playing_sound_come_first_without_windows_parts_or_repeats() {
        let processes: Vec<_> = [
            (1, 0, "explorer.exe"),
            (2, 1, "Discord.exe"),
            (3, 1, "ms-teams.exe"),
            (4, 3, "msedgewebview2.exe"),
            (5, 4, "msedgewebview2.exe"),
            (6, 1, "chrome.exe"),
            (7, 99, "msedgewebview2.exe"),
            (8, 1, "audiodg.exe"),
        ]
        .into_iter()
        .map(|(pid, parent, exe)| Process {
            pid,
            parent,
            exe: exe.into(),
        })
        .collect();
        let windows = ["Chrome.exe", "notepad.exe", "reclip-gallery.exe"].map(String::from);
        assert_eq!(
            names(&processes, &[5, 6, 7, 8, 1000], &windows),
            ["ms-teams.exe", "chrome.exe", "Discord.exe", "notepad.exe"]
        );
    }

    #[test]
    #[ignore = "reads the running apps on a Windows desktop"]
    fn lists_running_apps() {
        let apps = sound_apps().unwrap();
        println!("{} apps", apps.len());
        assert!(apps.iter().all(|exe| crate::config::sound_app(exe).is_ok()));
    }
}
