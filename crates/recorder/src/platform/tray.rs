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

use crate::Input;
use anyhow::{Context as _, Result, bail};
use parking_lot::Mutex;
use reclip_core::{Command, State};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const CLASS: *const u16 = w!("Reclip.Tray.Window.v1");
const ICON_CLICK: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
const EXIT: u32 = WM_APP + 3;
const CLOSE: u32 = WM_APP + 4;
const ARM_HOTKEY: u32 = WM_APP + 5;
const HOTKEY: i32 = 1;

#[derive(Default, Clone, PartialEq, Eq)]
struct Status {
    tip: String,
    paused: bool,
    active: bool,
    savable: bool,
}

struct Context {
    tx: Sender<Input>,
    taskbar_created: u32,
    status: Arc<Mutex<Status>>,
}

static CONTEXT: OnceLock<Context> = OnceLock::new();

pub struct Tray {
    instance: HANDLE,
    hwnd: HWND,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
    registered: bool,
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
            registered: false,
        }))
    }

    pub fn publish(&mut self, state: &State, savable: bool, saving: bool) -> bool {
        let active = matches!(state, State::Starting { .. } | State::Recording { .. });
        // Register on the window's owning thread. Release F8 when not in a game.
        if self.registered != active {
            self.registered =
                unsafe { SendMessageW(self.hwnd, ARM_HOTKEY, active as usize, 0) } == 1;
        }
        let tip = match state {
            State::Suspended { game } => format!("Reclip · {game} minimized"),
            State::Paused => "Reclip · Paused".into(),
            State::Idle => "Reclip · Idle".into(),
            State::Starting { game } => format!("Reclip · Starting {game}"),
            State::Recording { game, .. } => format!("Reclip · Recording {game}"),
            State::Error { message } => format!("Reclip · {message}"),
        };
        let status = Status {
            tip: if saving {
                format!("{tip} · Saving")
            } else {
                tip
            },
            paused: matches!(state, State::Paused),
            active,
            savable,
        };
        let mut old = self.status.lock();
        if *old != status {
            *old = status;
            drop(old);
            update_icon(self.hwnd, NIM_MODIFY);
        }
        self.registered
    }

    pub fn notify(&self, text: &str, warning: bool) {
        let mut data = icon(self.hwnd);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO } | NIIF_NOSOUND;
        wide_text(&mut data.szInfoTitle, "Reclip");
        wide_text(&mut data.szInfo, text);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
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
        AppendMenuW(popup, MF_STRING, 1, w!("Open Reclip"));
        let flags = if status.savable { MF_STRING } else { MF_GRAYED };
        AppendMenuW(popup, flags, 2, w!("Save replay\tF8"));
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
            WM_HOTKEY if wp == HOTKEY as usize => Input::Command(Command::Save),
            ICON_CLICK => match lp as u32 {
                WM_LBUTTONUP | NIN_BALLOONUSERCLICK => Input::Open,
                WM_RBUTTONUP => {
                    menu(hwnd, context);
                    return 0;
                }
                _ => return 0,
            },
            ARM_HOTKEY => {
                if wp == 0 {
                    UnregisterHotKey(hwnd, HOTKEY);
                    return 0;
                }
                return (RegisterHotKey(hwnd, HOTKEY, MOD_NOREPEAT, VK_F8 as u32) != 0) as isize;
            }
            CLOSE => {
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                UnregisterHotKey(hwnd, HOTKEY);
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
    #[ignore = "uses a real tray icon and F8. Quit Reclip and free F8 first"]
    fn tray_hotkey_lifecycle() {
        let (tx, rx) = channel();
        let mut tray = Tray::start(tx.clone(), false, true)
            .unwrap()
            .expect("another Reclip instance is running");
        assert!(Tray::start(tx, false, true).unwrap().is_none());
        let active = State::Starting {
            game: "Test".into(),
        };
        assert!(!tray.publish(&State::Idle, false, false));

        // A second owner on this thread simulates a shortcut conflict.
        unsafe {
            assert_ne!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            let conflict = tray.publish(&active, false, false);
            assert_ne!(UnregisterHotKey(null_mut(), 2), 0);
            assert!(!conflict);
        }
        assert!(tray.publish(&active, true, false));
        unsafe {
            assert_eq!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            // Exercise this process's own hidden window without synthesizing
            // a system keypress or sending input to the foreground app.
            SendMessageW(tray.hwnd, WM_HOTKEY, HOTKEY as usize, 0);
        }
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(1)),
            Ok(Input::Command(Command::Save))
        ));
        assert!(!tray.publish(&State::Paused, false, false));
        unsafe {
            assert_ne!(RegisterHotKey(null_mut(), 2, MOD_NOREPEAT, VK_F8 as u32), 0);
            assert_ne!(UnregisterHotKey(null_mut(), 2), 0);
        }
        assert!(tray.publish(&active, true, false));
        assert!(!tray.publish(&State::Idle, false, true));
    }
}
