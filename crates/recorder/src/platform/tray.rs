//! One hidden top-level window receives Explorer, taskbar and hotkey messages.
//! No keyboard hook, injected code or always-open gallery window is needed.
use std::{
    io,
    mem::size_of,
    ptr::{null, null_mut},
    sync::{
        Arc, OnceLock,
        mpsc::{Sender, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use crate::{Input, controller::MAX_PENDING_SAVES};
use anyhow::{Context as _, Result, bail};
use parking_lot::Mutex;
use reclip_core::{Audio, Command, MicStatus, SaveKey, Snapshot, State};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

mod overlay;

const CLASS: *const u16 = w!("Reclip.Tray.Window.v1");
const ICON_CLICK: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
const EXIT: u32 = WM_APP + 3;
const CLOSE: u32 = WM_APP + 4;
const ARM_HOTKEY: u32 = WM_APP + 5;
const SHOW_SAVED: u32 = WM_APP + 6;
fn virtual_key(key: SaveKey) -> usize {
    (match key {
        SaveKey::F6 => VK_F6,
        SaveKey::F7 => VK_F7,
        SaveKey::F8 => VK_F8,
        SaveKey::F9 => VK_F9,
        SaveKey::F10 => VK_F10,
        SaveKey::F11 => VK_F11,
        SaveKey::Off => 0,
    }) as usize
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Status {
    tip: String,
    paused: bool,
    active: bool,
    savable: bool,
    update: bool,
    key: Option<SaveKey>,
    mic: Option<bool>,
}

struct Context {
    tx: Sender<Input>,
    taskbar_created: u32,
    status: Arc<Mutex<Status>>,
    pending: Mutex<Option<overlay::Notice>>,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

pub struct Tray {
    instance: HANDLE,
    hwnd: HWND,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
    registered: Option<SaveKey>,
}

impl Tray {
    pub fn start(tx: Sender<Input>, exit: bool, background: bool) -> Result<Option<Self>> {
        // Local namespace limits single-instance behavior to this login session.
        let instance = unsafe { CreateMutexW(null(), 0, w!("Local\\Reclip.Desktop.v1")) };
        let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        if instance.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        if already_running || exit {
            unsafe {
                CloseHandle(instance);
            }
            if already_running && (!background || exit) {
                for _ in 0..30 {
                    unsafe {
                        let hwnd = FindWindowW(CLASS, null());
                        if !hwnd.is_null() {
                            let mut pid = 0;
                            GetWindowThreadProcessId(hwnd, &mut pid);
                            AllowSetForegroundWindow(pid);
                            PostMessageW(hwnd, if exit { EXIT } else { OPEN }, 0, 0);
                            return Ok(None);
                        }
                    }
                    thread::sleep(Duration::from_millis(50));
                }
                bail!("Reclip is starting. Please try opening it again.");
            }
            return Ok(None);
        }

        let status = Arc::new(Mutex::new(Status {
            tip: "Reclip".into(),
            ..Default::default()
        }));
        let shared = status.clone();
        let (ready, receive) = sync_channel(1);
        let thread = thread::Builder::new()
            .name("taskbar".into())
            .spawn(move || {
                let _ = CONTEXT.set(Context {
                    tx: tx.clone(),
                    taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
                    status: shared,
                    pending: Mutex::default(),
                });
                let hwnd = match create_window() {
                    Ok(value) => value,
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                unsafe {
                    update_icon(hwnd, NIM_ADD);
                    let _ = ready.send(Ok(hwnd as usize));
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                let _ = tx.send(Input::Quit);
            })?;
        let hwnd = receive.recv().context("Cannot create the tray icon")?? as HWND;
        Ok(Some(Self {
            instance,
            hwnd,
            status,
            thread: Some(thread),
            registered: None,
        }))
    }

    pub fn publish(&mut self, snapshot: &Snapshot, saves: usize, update: bool) -> bool {
        let state = &snapshot.state;
        let key = snapshot.settings.save_key;
        let savable = snapshot.buffered_ms > 0 && *state != State::Paused;
        let mic = (snapshot.settings.audio != Audio::Off).then_some(snapshot.settings.microphone);
        let active = matches!(state, State::Starting { .. } | State::Recording { .. });
        // Register on the window's owning thread. A busy key is retried at
        // the next publication. Never leave the old key active after a change.
        // Footage from an ended capture still needs the key.
        let requested = ((active || savable) && key != SaveKey::Off).then_some(key);
        if self.registered != requested {
            let vk = requested.map_or(0, virtual_key);
            let registered = unsafe { SendMessageW(self.hwnd, ARM_HOTKEY, vk, 0) } == 1;
            self.registered = requested.filter(|_| registered);
        }
        let mut tip = match state {
            State::Suspended { game } => format!("Reclip · {game} minimized"),
            State::Paused => "Reclip · Paused".into(),
            State::Idle => "Reclip · Idle".into(),
            State::Starting { game } => format!("Reclip · Starting {game}"),
            State::Recording { game, .. } if !savable || snapshot.held => {
                format!("Reclip · Waiting for frames · {game}")
            }
            State::Recording { game, .. } => format!("Reclip · Recording {game}"),
            State::Error { message } => format!("Reclip · {message}"),
        };
        if active {
            tip.push_str(match (&snapshot.microphone, mic) {
                (_, None) => " · Audio off",
                (_, Some(false)) => " · Mic off",
                (MicStatus::Live, _) => " · Mic live",
                (MicStatus::Unavailable(_), _) => " · Mic unavailable",
                _ => " · Mic starting",
            });
        }
        if savable && snapshot.held {
            tip.push_str(" · Last replay ready");
        }
        if saves >= MAX_PENDING_SAVES {
            tip.push_str(" · Saving two replays");
        } else if saves > 0 {
            tip.push_str(" · Saving");
        }
        if update {
            tip.push_str(" · Update available");
        }
        let status = Status {
            tip,
            mic,
            update,
            paused: matches!(state, State::Paused),
            active,
            savable: savable && saves < MAX_PENDING_SAVES,
            key: self.registered,
        };
        let mut old = self.status.lock();
        if *old != status {
            *old = status;
            drop(old);
            update_icon(self.hwnd, NIM_MODIFY);
        }
        self.registered.is_some()
    }

    /// The taskbar thread owns the popup. Only the latest completed save
    /// needs a confirmation if Explorer is still processing a tray click.
    pub fn overlay(&self, source: (u64, u32), duration_ms: u64, gallery: Option<u32>) -> bool {
        let Some(context) = CONTEXT.get() else {
            return false;
        };
        if gallery.is_some_and(overlay::foreground) {
            return false;
        }
        let mut pending = context.pending.lock();
        *pending = Some(overlay::Notice {
            source,
            duration_ms,
        });
        if unsafe { PostMessageW(self.hwnd, SHOW_SAVED, 0, 0) } == 0 {
            *pending = None;
            return false;
        }
        true
    }

    pub fn notify(&self, text: &str, warning: bool) {
        balloon(self.hwnd, text, warning);
    }
}

fn balloon(hwnd: HWND, text: &str, warning: bool) {
    let mut data = icon(hwnd);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO } | NIIF_NOSOUND;
    wide_text(&mut data.szInfoTitle, "Reclip");
    wide_text(&mut data.szInfo, text);
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            PostMessageW(self.hwnd, CLOSE, 0, 0);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        unsafe {
            CloseHandle(self.instance);
        }
    }
}

fn create_window() -> io::Result<HWND> {
    unsafe {
        let module = GetModuleHandleW(null());
        let class = WNDCLASSW {
            hInstance: module,
            lpszClassName: CLASS,
            lpfnWndProc: Some(window_proc),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("Reclip"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(hwnd)
    }
}

fn wide_text(buffer: &mut [u16], text: &str) {
    let mut end = 0;
    for ch in text.chars() {
        if end + ch.len_utf16() >= buffer.len() {
            break;
        }
        ch.encode_utf16(&mut buffer[end..]);
        end += ch.len_utf16();
    }
    buffer[end] = 0;
}

fn icon(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn update_icon(hwnd: HWND, op: NOTIFY_ICON_MESSAGE) {
    let Some(context) = CONTEXT.get() else { return };
    let status = context.status.lock().clone();
    let mut data = icon(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = ICON_CLICK;
    wide_text(&mut data.szTip, &status.tip);
    unsafe {
        let resource = if status.active { 2usize } else { 1usize };
        data.hIcon = LoadIconW(GetModuleHandleW(null()), resource as *const u16);
        if data.hIcon.is_null() {
            data.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        if Shell_NotifyIconW(op, &data) == 0 && op == NIM_MODIFY {
            Shell_NotifyIconW(NIM_ADD, &data);
        }
    }
}

fn menu(hwnd: HWND, context: &Context) {
    let status = context.status.lock().clone();
    unsafe {
        let popup = CreatePopupMenu();
        if popup.is_null() {
            return;
        }
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        // Keep update notifications out of games. Clicking this item always
        // opens the gallery, where the user can choose to visit GitHub.
        let mut open = [0u16; 128];
        let label = if status.update {
            "Open Reclip\tUpdate available".into()
        } else {
            format!("Open Reclip\tv{}", reclip_core::VERSION)
        };
        wide_text(&mut open, &label);
        AppendMenuW(popup, MF_STRING, 1, open.as_ptr());
        let flags = if status.savable { MF_STRING } else { MF_GRAYED };
        let mut save = [0u16; 24];
        let label = match status.key {
            Some(key) => format!("Save replay\t{}", key.label()),
            None => "Save replay".into(),
        };
        wide_text(&mut save, &label);
        AppendMenuW(popup, flags, 2, save.as_ptr());
        let mic_flags = if status.mic.is_some() {
            MF_STRING
        } else {
            MF_GRAYED
        };
        AppendMenuW(
            popup,
            mic_flags,
            6,
            match status.mic {
                Some(true) => w!("Turn microphone off"),
                Some(false) => w!("Turn microphone on"),
                None => w!("Microphone (audio off)"),
            },
        );
        AppendMenuW(
            popup,
            MF_STRING,
            3,
            if status.paused {
                w!("Resume")
            } else {
                w!("Pause")
            },
        );
        AppendMenuW(popup, MF_STRING, 4, w!("Open clips folder"));
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        AppendMenuW(popup, MF_STRING, 5, w!("Quit Reclip"));
        SetForegroundWindow(hwnd);
        let action = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(popup);
        let input = match action {
            1 => Input::Open,
            2 => Input::Command(Command::Save),
            3 => Input::TogglePause,
            4 => Input::Folder,
            5 => Input::Quit,
            6 => Input::Command(Command::SetMicrophone(!status.mic.unwrap_or_default())),
            _ => return,
        };
        let _ = context.tx.send(input);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let Some(context) = CONTEXT.get() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        let input = match msg {
            OPEN => Input::Open,
            EXIT | WM_CLOSE => Input::Quit,
            // Use VK as the registration ID to recognize stale posted
            // messages from before a rebind, pause, or capture stop.
            WM_HOTKEY
                if context
                    .status
                    .lock()
                    .key
                    .is_some_and(|key| virtual_key(key) == wp) =>
            {
                Input::Command(Command::Save)
            }
            ICON_CLICK => match lp as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => Input::Open,
                WM_RBUTTONUP => {
                    menu(hwnd, context);
                    return 0;
                }
                _ => return 0,
            },
            ARM_HOTKEY => {
                if let Some(key) = context.status.lock().key.take() {
                    UnregisterHotKey(hwnd, virtual_key(key) as i32);
                }
                if !(VK_F6 as usize..=VK_F11 as usize).contains(&wp) {
                    return 0;
                }
                return (RegisterHotKey(hwnd, wp as i32, MOD_NOREPEAT, wp as u32) != 0) as isize;
            }
            SHOW_SAVED => {
                let pending = context.pending.lock().take();
                if let Some(notice) = pending
                    && !overlay::show(hwnd, notice)
                {
                    balloon(hwnd, "Clip saved", false);
                }
                return 0;
            }
            CLOSE => {
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                if let Some(key) = context.status.lock().key.take() {
                    UnregisterHotKey(hwnd, virtual_key(key) as i32);
                }
                Shell_NotifyIconW(NIM_DELETE, &icon(hwnd));
                PostQuitMessage(0);
                return 0;
            }
            _ if msg != 0 && msg == context.taskbar_created => {
                update_icon(hwnd, NIM_ADD);
                return 0;
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        };
        let _ = context.tx.send(input);
        0
    }
}

pub fn show_error(error: &str) {
    let message: Vec<u16> = error.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            w!("Reclip"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    #[test]
    fn tray_tooltips_preserve_utf16_boundaries_and_termination() {
        let mut buffer = [9u16; 5];
        wide_text(&mut buffer, "Hi 🕹");
        assert_eq!(&buffer[..4], &[72, 105, 32, 0]);
        wide_text(&mut buffer, "Hi🕹!");
        assert_eq!(String::from_utf16(&buffer[..4]).unwrap(), "Hi🕹");
        assert_eq!(buffer[4], 0);
    }

    #[test]
    #[ignore = "uses a real tray icon, F8 and F9. Quit Reclip and free both keys first"]
    fn tray_hotkey_lifecycle() {
        let (tx, rx) = channel();
        let mut tray = Tray::start(tx.clone(), false, true)
            .unwrap()
            .expect("another Reclip instance is running");
        assert!(Tray::start(tx, false, true).unwrap().is_none());
        let active = State::Starting {
            game: "Test".into(),
        };
        fn publish(
            tray: &mut Tray,
            state: &State,
            key: SaveKey,
            savable: bool,
            saves: usize,
            update: bool,
        ) -> bool {
            let mut snapshot = Snapshot {
                state: state.clone(),
                buffered_ms: u64::from(savable),
                ..Default::default()
            };
            snapshot.settings.save_key = key;
            tray.publish(&snapshot, saves, update)
        }
        assert!(!publish(
            &mut tray,
            &State::Idle,
            SaveKey::F8,
            false,
            0,
            false
        ));
        let mut audio = Snapshot {
            state: active.clone(),
            microphone: MicStatus::Live,
            ..Default::default()
        };
        tray.publish(&audio, 0, false);
        assert!(tray.status.lock().tip.contains("Mic live"));
        assert_eq!(tray.status.lock().mic, Some(true));
        audio.settings.microphone = false;
        tray.publish(&audio, 0, false);
        assert_eq!(tray.status.lock().mic, Some(false));
        audio.settings.audio = Audio::Off;
        tray.publish(&audio, 0, false);
        assert_eq!(tray.status.lock().mic, None);
        tray.publish(&Snapshot::default(), 0, false);

        // A second owner on this thread simulates a shortcut conflict.
        unsafe {
            assert_ne!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            let conflict = publish(&mut tray, &active, SaveKey::F8, false, 0, false);
            assert_ne!(UnregisterHotKey(null_mut(), 2), 0);
            assert!(!conflict);
        }
        assert!(publish(&mut tray, &active, SaveKey::F8, true, 1, true));
        assert!(tray.status.lock().tip.contains("Update available"));
        assert!(tray.status.lock().savable);
        assert!(publish(&mut tray, &active, SaveKey::F8, true, 2, false));
        assert!(!tray.status.lock().savable);
        assert!(!tray.status.lock().tip.contains("Update available"));
        assert!(publish(&mut tray, &active, SaveKey::F8, true, 0, false));
        assert!(tray.status.lock().savable);
        unsafe {
            assert_eq!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            // Exercise this process's own hidden window without synthesizing
            // a system keypress or sending input to the foreground app.
            SendMessageW(tray.hwnd, WM_HOTKEY, VK_F8 as usize, 0);
        }
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(Input::Command(Command::Save))
        ));
        assert!(publish(&mut tray, &active, SaveKey::F9, true, 0, false));
        unsafe {
            assert_ne!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            assert_eq!(RegisterHotKey(null_mut(), 3, MOD_NOREPEAT, VK_F9 as u32), 0);
            SendMessageW(tray.hwnd, WM_HOTKEY, VK_F8 as usize, 0);
            assert!(rx.try_recv().is_err());
            SendMessageW(tray.hwnd, WM_HOTKEY, VK_F9 as usize, 0);
            assert!(matches!(rx.try_recv(), Ok(Input::Command(Command::Save))));
            // A requested key may be busy. Release the old key anyway.
            assert!(!publish(&mut tray, &active, SaveKey::F8, true, 0, false));
            assert_ne!(RegisterHotKey(null_mut(), 3, MOD_NOREPEAT, VK_F9 as u32), 0);
            assert_ne!(UnregisterHotKey(null_mut(), 2), 0);
            assert_ne!(UnregisterHotKey(null_mut(), 3), 0);
            assert!(publish(&mut tray, &active, SaveKey::F8, true, 0, false));
            assert!(!publish(&mut tray, &active, SaveKey::Off, true, 0, false));
            SendMessageW(tray.hwnd, WM_HOTKEY, VK_F8 as usize, 0);
            assert!(rx.try_recv().is_err());
            assert_ne!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            assert_ne!(UnregisterHotKey(null_mut(), 2), 0);
        }
        // The key stays armed while a minimized game's footage can be saved.
        let minimized = State::Suspended {
            game: "Test".into(),
        };
        assert!(publish(&mut tray, &minimized, SaveKey::F8, true, 0, false));
        assert!(tray.status.lock().savable);
        assert!(!publish(
            &mut tray,
            &minimized,
            SaveKey::F8,
            false,
            0,
            false
        ));
        assert!(publish(&mut tray, &active, SaveKey::F8, true, 0, false));
        assert!(!publish(
            &mut tray,
            &State::Paused,
            SaveKey::F8,
            false,
            0,
            false
        ));
        unsafe {
            assert_ne!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            assert_ne!(UnregisterHotKey(null_mut(), 2), 0);
        }
        assert!(publish(&mut tray, &active, SaveKey::F8, true, 0, false));
        assert!(!publish(
            &mut tray,
            &State::Idle,
            SaveKey::F8,
            false,
            1,
            false
        ));
    }
}
