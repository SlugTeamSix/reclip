use std::{collections::HashMap, io, mem::size_of};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, LPARAM, RECT},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    System::Diagnostics::ToolHelp::*,
    UI::WindowsAndMessaging::*,
};

use crate::selection::Desktop;
use reclip_core::GameWindow;

struct Inventory {
    processes: HashMap<u32, String>,
    windows: Vec<GameWindow>,
    minimized: Vec<u64>,
}

fn process_names() -> io::Result<HashMap<u32, String>> {
    // A single snapshot avoids opening process handles to games.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let mut names = HashMap::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry) == 0 {
            let error = io::Error::last_os_error();
            CloseHandle(snapshot);
            return Err(error);
        }
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            names.insert(entry.th32ProcessID, name);
            if Process32NextW(snapshot, &mut entry) == 0 {
                break;
            }
        }
        CloseHandle(snapshot);
        Ok(names)
    }
}

unsafe extern "system" fn collect(hwnd: HWND, context: LPARAM) -> i32 {
    // EnumWindows is synchronous. context points to inventory until it returns.
    unsafe {
        let inventory = &mut *(context as *mut Inventory);
        if IsWindowVisible(hwnd) == 0
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
        {
            return 1;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let Some(exe) = inventory.processes.get(&pid) else {
            return 1;
        };
        if pid == std::process::id()
            || exe.eq_ignore_ascii_case("reclip.exe")
            || exe.eq_ignore_ascii_case("reclip-gallery.exe")
        {
            return 1;
        }
        let mut title = [0u16; 512];
        let len = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
        if len <= 0 {
            return 1;
        }
        let mut bounds = RECT::default();
        let minimized = IsIconic(hwnd) != 0;
        if !minimized
            && (GetClientRect(hwnd, &mut bounds) == 0 || bounds.right < 160 || bounds.bottom < 90)
        {
            return 1;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        );
        if cloaked != 0 {
            return 1;
        }
        if minimized {
            inventory.minimized.push(hwnd as u64);
        }
        inventory.windows.push(GameWindow {
            hwnd: hwnd as u64,
            pid,
            title: String::from_utf16_lossy(&title[..len as usize]),
            exe: exe.clone(),
        });
        1
    }
}

pub fn desktop(filter: Option<&[String]>) -> io::Result<Desktop> {
    let mut processes = process_names()?;
    if let Some(games) = filter {
        // A hidden gallery doesn't need other applications' window titles.
        processes.retain(|_, image| games.iter().any(|game| game.eq_ignore_ascii_case(image)));
    }
    let mut inventory = Inventory {
        processes,
        windows: Vec::new(),
        minimized: Vec::new(),
    };
    unsafe {
        if EnumWindows(Some(collect), (&raw mut inventory) as LPARAM) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Desktop {
            windows: inventory.windows,
            minimized: inventory.minimized,
            foreground: GetForegroundWindow() as u64,
        })
    }
}

pub fn unchanged(foreground: u64, active: Option<&GameWindow>) -> bool {
    unsafe {
        if GetForegroundWindow() as u64 != foreground {
            return false;
        }
        if let Some(window) = active {
            let hwnd = window.hwnd as HWND;
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            return pid == window.pid && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
        }
    }
    true
}

pub fn focus_gallery(pid: u32) {
    unsafe extern "system" fn focus(hwnd: HWND, target: LPARAM) -> i32 {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == target as u32
                && IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
            {
                if IsIconic(hwnd) != 0 {
                    ShowWindowAsync(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
                return 0;
            }
            1
        }
    }
    unsafe {
        EnumWindows(Some(focus), pid as LPARAM);
    }
}
