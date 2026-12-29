#[cfg(windows)]
mod audio;
#[cfg(any(windows, test))]
mod audio_clock;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
pub use {
    audio::capture_audio,
    desktop::{desktop, focus_gallery, unchanged},
    tray::{Tray, show_error},
};

#[cfg(windows)]
pub fn writer_priority() {
    use windows_sys::Win32::System::Threading::*;
    // Keep the game's input and render threads ahead of CPU work on a save.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(windows))]
pub use development::*;

// Allows UI and file editing tests on a development machine without pretending
// to capture its screen. Production Windows builds never include this module.
#[cfg(not(windows))]
mod development {
    use crate::{Input, replay::Sound, selection::Desktop};
    use reclip_core::{Audio, State};
    use std::sync::{atomic::AtomicBool, mpsc::Sender};

    pub struct Tray;
    impl Tray {
        pub fn start(
            _: Sender<Input>,
            exit: bool,
            background: bool,
        ) -> anyhow::Result<Option<Self>> {
            anyhow::ensure!(!background, "Tray mode requires Windows");
            Ok((!exit).then_some(Self))
        }
        pub fn publish(&mut self, _: &State, _: bool, _: bool) -> bool {
            false
        }
        pub fn notify(&self, text: &str, _: bool) {
            eprintln!("{text}");
        }
    }
    pub fn focus_gallery(_: u32) {}
    pub fn capture_audio(
        _: u32,
        _: Audio,
        _: &AtomicBool,
        _: impl FnMut(Sound),
    ) -> anyhow::Result<()> {
        anyhow::bail!("Audio capture requires Windows")
    }
    pub fn unchanged(_: u64, _: Option<&reclip_core::GameWindow>) -> bool {
        true
    }
    pub fn desktop(_: Option<&[String]>) -> std::io::Result<Desktop> {
        Ok(Desktop::default())
    }
    pub fn writer_priority() {}
    pub fn show_error(error: &str) {
        eprintln!("Reclip: {error}");
    }
}
