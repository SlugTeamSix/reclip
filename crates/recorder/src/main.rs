#![cfg_attr(windows, windows_subsystem = "windows")]

mod apps;
mod audio_panel;
#[cfg(windows)]
mod check;
#[cfg(any(windows, test))]
mod check_stats;
mod config;
mod controller;
mod gallery;
mod leftovers;
mod mic_filter;
mod mux;
mod platform;
mod replay;
mod selection;
mod session;
mod storage;
mod updates;

use anyhow::Result;
use reclip_core::{Command, State};
use std::{path::PathBuf, sync::mpsc};

struct SavedClip {
    path: PathBuf,
    source: (u64, u32),
    duration_ms: u64,
}

#[cfg_attr(not(windows), allow(dead_code))]
enum Input {
    Open,
    Closed(u32),
    TogglePause,
    Folder,
    Quit,
    Command(Command),
    GalleryCommand(u32, Command),
    Started(u64, State),
    BorderAccess(reclip_video::BorderAccess),
    UpdateChecked(u64, updates::Outcome),
    BorderChanged(u64, bool, bool),
    Audio(u64, Option<String>),
    Microphone(
        u64,
        std::sync::Arc<std::sync::atomic::AtomicBool>,
        reclip_core::MicStatus,
    ),
    Ended(u64, Result<()>),
    /// Names the earlier footage this save used, if capture had ended.
    Saved(Option<u64>, Result<SavedClip>),
    Indexed(PathBuf, std::io::Result<bool>),
    Cleaned(std::io::Result<usize>),
    Inputs(Result<Vec<reclip_core::MicrophoneDevice>>),
    /// Running apps for the picker.
    SoundApps(Result<Vec<String>>),
    /// The state of one app's capture, by session and process.
    AppAudio(u64, u32, Option<String>),
    TestEnded(u64, Result<()>),
}

fn run() -> Result<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("Reclip {}", reclip_core::VERSION);
        return Ok(());
    }
    let exit = args.iter().any(|a| a == "--exit");
    #[cfg(windows)]
    {
        if args.first().is_some_and(|arg| arg == updates::query::FLAG) {
            updates::query::serve(args.get(1).and_then(|s| s.to_str()));
            return Ok(());
        }
        reclip_core::log::start("recorder");
        let test = args.iter().any(|arg| arg == "--check");
        if test || !exit {
            platform::require_media()?;
        }
        if test {
            return check::run(args.iter().any(|arg| arg == "--with-mic"));
        }
    }
    let background = args.iter().any(|a| a == "--tray");
    let (tx, rx) = mpsc::channel();
    let Some(tray) = platform::Tray::start(tx.clone(), exit, background)? else {
        return Ok(());
    };
    controller::run(tx, rx, tray, background)
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        reclip_core::log::write(format_args!("Reclip stopped: {error:#}"));
        platform::show_error(&format!("{error:#}"));
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
