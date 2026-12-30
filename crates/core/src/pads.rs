//! Read Xbox-compatible controllers. Windows has no message for their buttons,
//! so ask only while a controller shortcut is in use or being chosen.

/// Controllers that Windows reports at once.
const SLOTS: usize = 4;

#[cfg(windows)]
pub use windows_impl::Pads;

#[cfg(windows)]
mod windows_impl {
    use super::SLOTS;
    use std::time::{Duration, Instant};
    use windows::{
        Win32::{
            System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            UI::Input::XboxController::XINPUT_STATE,
        },
        core::{s, w},
    };

    type GetState = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;

    /// Asking about an empty slot is slow, so look for new controllers rarely.
    const RESCAN: Duration = Duration::from_secs(4);

    pub struct Pads {
        get_state: Option<GetState>,
        connected: [bool; SLOTS],
        scan_at: Instant,
    }

    impl Default for Pads {
        fn default() -> Self {
            // SAFETY: The name is a fixed system library. It stays loaded for
            // the process lifetime, and the type matches XInputGetState.
            let get_state = unsafe {
                LoadLibraryExW(w!("xinput1_4.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                    .ok()
                    .and_then(|module| GetProcAddress(module, s!("XInputGetState")))
                    .map(|function| std::mem::transmute::<_, GetState>(function))
            };
            Self {
                get_state,
                connected: [false; SLOTS],
                scan_at: Instant::now(),
            }
        }
    }

    impl Pads {
        /// The buttons held on each controller, as XInput bits.
        pub fn held(&mut self) -> [u16; SLOTS] {
            let mut held = [0; SLOTS];
            let Some(get_state) = self.get_state else {
                return held;
            };
            let scan = Instant::now() >= self.scan_at;
            if scan {
                self.scan_at = Instant::now() + RESCAN;
            }
            for (slot, connected) in self.connected.iter_mut().enumerate() {
                if !*connected && !scan {
                    continue;
                }
                let mut state = XINPUT_STATE::default();
                // SAFETY: The slot is in range and the output outlives the call.
                *connected = unsafe { get_state(slot as u32, &mut state) } == 0;
                if *connected {
                    held[slot] = state.Gamepad.wButtons.0;
                }
            }
            held
        }
    }
}

#[cfg(not(windows))]
#[derive(Default)]
pub struct Pads;

#[cfg(not(windows))]
impl Pads {
    pub fn held(&mut self) -> [u16; SLOTS] {
        [0; SLOTS]
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn windows_provides_the_controller_library() {
        // Works with or without a controller attached.
        let mut pads = Pads::default();
        for _ in 0..3 {
            assert_eq!(pads.held().len(), SLOTS);
        }
    }
}
