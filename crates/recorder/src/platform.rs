#[cfg(windows)]
mod audio;
#[cfg(any(windows, test))]
mod audio_clock;
mod audio_route;
pub use audio_route::AudioSource;
#[cfg(windows)]
mod buttons;
#[cfg(windows)]
mod desktop;
#[cfg(windows)]
mod feedback;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
mod tray;

#[cfg(windows)]
pub(crate) use feedback::play_tone;
#[cfg(windows)]
pub use {
    audio::{capture_audio, devices, sound_apps},
    desktop::{desktop, focus_gallery, processes, unchanged},
    feedback::{save_sound, set_start_on_login, start_on_login},
    icon::window_icon,
    tray::{Tray, show_error},
};

/// Validate a delay-loaded Windows DLL before any call to its imports.
/// A missing entry point would otherwise raise a loader exception.
#[cfg(windows)]
pub(crate) fn require_system_library(
    dll: &'static str,
    exports: &[&std::ffi::CStr],
) -> anyhow::Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    let wide: Vec<_> = dll.encode_utf16().chain([0]).collect();
    // SAFETY: Only fixed system DLL names are passed here. Retain one
    // reference for the process lifetime so the delay loader uses this DLL.
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        anyhow::bail!("{dll} · {}", std::io::Error::last_os_error());
    }
    for name in exports {
        // SAFETY: The handle is live and names are NUL terminated. Windows
        // bindings supply the ABIs. We only check that each export exists.
        if unsafe { GetProcAddress(module, name.as_ptr().cast()) }.is_none() {
            anyhow::bail!("{dll} is missing {}", name.to_string_lossy());
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn require_media() -> anyhow::Result<()> {
    const HELP: &str = "Reclip needs Windows media components to record and play clips.\n\nOn Windows 11 N, open Settings, search for Optional features, then add Media Feature Pack and restart your PC.\n\nOn other editions, check that Windows media features are enabled.";
    require_system_library(
        "mfplat.dll",
        &[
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
        ],
    )
    .map_err(|error| anyhow::anyhow!("{HELP}\n\n{error}"))
}

#[cfg(windows)]
pub fn writer_priority() {
    use windows_sys::Win32::System::Threading::*;
    // Keep the game's input and render threads ahead of CPU work on a save.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// Bytes this user can still write to the drive of a folder that may not exist.
#[cfg(windows)]
pub fn free_space(folder: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    folder.ancestors().find_map(|path| {
        let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0;
        // SAFETY: the path ends in NUL and the unused outputs may be null.
        let found = unsafe {
            GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (found != 0).then_some(free)
    })
}

#[cfg(not(windows))]
pub use development::*;

// Allows UI and file editing tests on a development machine without pretending
// to capture its screen. Production Windows builds never include this module.
#[cfg(not(windows))]
mod development {
    use crate::{Input, replay::Sound, selection::Desktop};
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
        pub fn publish(
            &mut self,
            _: &reclip_core::Snapshot,
            _: usize,
            _: bool,
            _: bool,
        ) -> Vec<reclip_core::Trigger> {
            Vec::new()
        }
        pub fn overlay(&self, _: (u64, u32), _: crate::Notice, _: Option<u32>) -> bool {
            false
        }
        pub fn notify(&self, text: &str, _: bool) {
            eprintln!("{text}");
        }
    }
    pub fn focus_gallery(_: u32) {}
    pub fn capture_audio(
        _: super::AudioSource,
        _: Option<&str>,
        _: &AtomicBool,
        _: impl FnOnce(),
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
    pub fn processes() -> std::io::Result<Vec<crate::apps::Process>> {
        Ok(Vec::new())
    }
    pub fn sound_apps() -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }
    pub fn devices() -> anyhow::Result<Vec<reclip_core::MicrophoneDevice>> {
        Ok(Vec::new())
    }
    pub fn start_on_login() -> bool {
        false
    }
    pub fn set_start_on_login(_: bool) -> anyhow::Result<()> {
        anyhow::bail!("Startup registration requires Windows")
    }
    pub fn window_icon(_: u64) -> Option<reclip_core::icons::GameIcon> {
        None
    }
    pub fn save_sound() {}
    pub fn free_space(_: &std::path::Path) -> Option<u64> {
        None
    }
    pub fn writer_priority() {}
    pub fn show_error(error: &str) {
        eprintln!("Reclip: {error}");
    }
}
