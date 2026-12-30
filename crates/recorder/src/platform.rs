#[cfg(windows)]
mod audio;
#[cfg(any(windows, test))]
mod audio_clock;
#[cfg(any(windows, test))]
mod audio_route;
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

// MSVC and LLVM delay-load mfplat.dll. This check must run before the
// first capture or test can enter a delay-load thunk.
#[cfg(windows)]
pub fn require_media() -> anyhow::Result<()> {
    use windows_sys::{
        Win32::System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
        core::w,
    };

    const HELP: &str = "Reclip needs Windows media components to record and play clips.\n\nOn Windows 11 N, open Settings, search for Optional features, then add Media Feature Pack and restart your PC.\n\nOn other editions, check that Windows media features are enabled.";
    // SAFETY: Load only from System32. Retain the module for the process
    // lifetime so the delay loader resolves these functions in the same DLL.
    let module = unsafe {
        LoadLibraryExW(
            w!("mfplat.dll"),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        anyhow::bail!("{HELP}\n\nmfplat.dll · {}", std::io::Error::last_os_error());
    }
    // Check for incomplete installations too. The delay-load helper would
    // otherwise throw an exception on the first call to an absent export.
    for name in [
        c"MFStartup",
        c"MFShutdown",
        c"MFCreateSample",
        c"MFCreateMediaType",
        c"MFCreateAttributes",
        c"MFCreateAlignedMemoryBuffer",
        c"MFCreateMemoryBuffer",
        c"MFCreateVideoSampleAllocatorEx",
        c"MFCreateDXGIDeviceManager",
        c"MFTEnum2",
        c"MFTEnumEx",
    ] {
        // SAFETY: The handle is live, name is NUL terminated and the pointer
        // is tested for presence only. Windows bindings supply all call ABIs.
        if unsafe { GetProcAddress(module, name.as_ptr().cast()) }.is_none() {
            anyhow::bail!(
                "{HELP}\n\nmfplat.dll is missing {}.",
                name.to_string_lossy()
            );
        }
    }
    Ok(())
}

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
        pub fn publish(&mut self, _: &State, _: reclip_core::SaveKey, _: bool, _: usize) -> bool {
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
    pub fn unchanged(_: u64, _: Option<(&reclip_core::GameWindow, bool)>) -> bool {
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
