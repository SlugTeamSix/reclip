//! Transient, click-through save confirmation on the existing taskbar thread.
//! The hidden tray owns the popup. No window, paint timer or video device
//! remains allocated between confirmations.
use std::{mem::size_of, ptr::null};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
    core::w,
};

const CLASS: *const u16 = w!("Reclip.Saved");
const LIFETIME_MS: u32 = 2_700;
const WIDTH: i32 = 192;
const HEIGHT: i32 = 68;
const FONT: &[u8] = include_bytes!("../../../../../assets/fonts/ReclipOverlay.ttf");

pub(super) struct Notice {
    pub source: (u64, u32),
    pub duration_ms: u64,
}

fn process(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

pub(super) fn foreground(pid: u32) -> bool {
    pid == process(unsafe { GetForegroundWindow() })
}

// Use the original game's client origin, even when the window is not
// maximized. A closed or minimized game falls back to the active monitor.
fn anchor((window, pid): (u64, u32)) -> Option<(POINT, RECT)> {
    let game = window as HWND;
    let mut point = POINT::default();
    unsafe {
        let visible = pid != 0
            && process(game) == pid
            && IsWindowVisible(game) != 0
            && IsIconic(game) == 0
            && ClientToScreen(game, &mut point) != 0;
        let target = if visible { game } else { GetForegroundWindow() };
        let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let bounds = if visible { info.rcMonitor } else { info.rcWork };
        if !visible {
            point.x = bounds.left;
            point.y = bounds.top;
        }
        Some((point, bounds))
    }
}

fn inset(origin: i32, low: i32, high: i32, size: i32, gap: i32) -> i32 {
    let start = low + gap;
    (origin + gap).clamp(start, (high - gap - size).max(start))
}

fn pixels(hwnd: HWND) -> impl Fn(i32) -> i32 {
    // Query our own PerMonitorV2 window. A game's DPI awareness can differ.
    let dpi = unsafe { GetDpiForWindow(hwnd) }.clamp(96, 768) as i32;
    move |value| (value * dpi + 48) / 96
}

pub(super) fn show(owner: HWND, notice: Notice) -> bool {
    let Some((origin, bounds)) = anchor(notice.source) else {
        return false;
    };
    // SAFETY: Called only on the owner's thread. We never pass a pointer
    // through a posted message. Each window's user data holds one integer.
    unsafe {
        let class = WNDCLASSW {
            lpfnWndProc: Some(popup_proc),
            hInstance: GetModuleHandleW(null()),
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return false;
        }
        // A new HWND gets its own timer. A queued expiry for an earlier
        // save cannot dismiss its replacement.
        let old = SetWindowLongPtrW(owner, GWLP_USERDATA, 0) as HWND;
        if !old.is_null() {
            DestroyWindow(old);
        }
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            CLASS,
            w!("Reclip · Clip saved"),
            WS_POPUP,
            bounds.left,
            bounds.top,
            1,
            1,
            owner,
            std::ptr::null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            return false;
        }
        SetWindowLongPtrW(owner, GWLP_USERDATA, hwnd as isize);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, notice.duration_ms as isize);
        let px = pixels(hwnd);
        let (width, height, gap) = (px(WIDTH), px(HEIGHT), px(18));
        let x = inset(origin.x, bounds.left, bounds.right, width, gap);
        let y = inset(origin.y, bounds.top, bounds.bottom, height, gap);
        // Window capture already targets the game alone. Ask DWM to omit
        // the separate popup from compatible desktop captures as well.
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let corners = CreateRoundRectRgn(0, 0, width + 1, height + 1, px(18), px(18));
        if !corners.is_null() && SetWindowRgn(hwnd, corners, 0) == 0 {
            // The system owns the region only if SetWindowRgn succeeded.
            DeleteObject(corners);
        }
        if SetLayeredWindowAttributes(hwnd, 0, 245, LWA_ALPHA) == 0
            || SetTimer(hwnd, 1, LIFETIME_MS, None) == 0
            || SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            ) == 0
        {
            DestroyWindow(hwnd);
            return false;
        }
        UpdateWindow(hwnd);
        true
    }
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                if !dc.is_null() {
                    draw(hwnd, dc);
                    EndPaint(hwnd, &ps);
                }
                0
            }
            WM_NCHITTEST => HTTRANSPARENT as isize,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_TIMER => {
                DestroyWindow(hwnd);
                0
            }
            WM_NCDESTROY => {
                let owner = GetWindow(hwnd, GW_OWNER);
                if !owner.is_null() && GetWindowLongPtrW(owner, GWLP_USERDATA) == hwnd as isize {
                    SetWindowLongPtrW(owner, GWLP_USERDATA, 0);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn duration_label(ms: u64) -> String {
    let tenths = ms.saturating_add(50) / 100;
    match tenths {
        0 => "<0.1 s".into(),
        n if n.is_multiple_of(10) => format!("{} s", n / 10),
        n => format!("{}.{} s", n / 10, n % 10),
    }
}

fn draw(hwnd: HWND, dc: HDC) {
    let px = pixels(hwnd);
    // The paint DC is private to this call. Restore selected objects before
    // releasing the fonts. The window region already clips the corners.
    unsafe {
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let fill = CreateSolidBrush(0x181818);
        FillRect(dc, &area, fill);
        DeleteObject(fill);
        let outline = CreateRectRgn(0, 0, 0, 0);
        if GetWindowRgn(hwnd, outline) > 0 {
            let border = CreateSolidBrush(0x494949);
            FrameRgn(dc, outline, border, px(1), px(1));
            DeleteObject(border);
        }
        DeleteObject(outline);

        let size = px(32);
        let logo = LoadImageW(
            GetModuleHandleW(null()),
            // MAKEINTRESOURCEW(1) selects the embedded Reclip icon.
            std::ptr::without_provenance(1),
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        );
        if !logo.is_null() {
            DrawIconEx(
                dc,
                px(15),
                (area.bottom - size) / 2,
                logo,
                size,
                size,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
            DestroyIcon(logo);
        }
        // Register only the overlay's glyphs, privately, for this paint.
        // Windows can disallow embedded fonts. Keep a system fallback.
        let mut count = 0;
        let resource = AddFontMemResourceEx(
            FONT.as_ptr().cast(),
            FONT.len() as u32,
            null(),
            &raw mut count,
        );
        let face = if resource.is_null() {
            w!("Segoe UI Semibold")
        } else {
            w!("Reclip Overlay")
        };
        SetBkMode(dc, TRANSPARENT as i32);
        let text = |s: &str, top, bottom, size, color| {
            let font = CreateFontW(
                -px(size),
                0,
                0,
                0,
                FW_SEMIBOLD as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_TT_ONLY_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                ANTIALIASED_QUALITY as u32,
                DEFAULT_PITCH as u32,
                face,
            );
            let old = SelectObject(dc, font);
            SetTextColor(dc, color);
            let mut rect = RECT {
                left: px(60),
                top: px(top),
                right: area.right - px(12),
                bottom: px(bottom),
            };
            let label: Vec<_> = s.encode_utf16().collect();
            DrawTextW(
                dc,
                label.as_ptr(),
                label.len() as i32,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_LEFT,
            );
            SelectObject(dc, old);
            DeleteObject(font);
        };
        let ms = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u64;
        text("Clip saved", 8, 36, 18, 0xffffff);
        text(
            &format!("Reclip  ·  {}", duration_label(ms)),
            33,
            57,
            14,
            0xd2d2d2,
        );
        if !resource.is_null() {
            RemoveFontMemResourceEx(resource);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_follows_window_and_clamps_at_either_side_of_secondary_monitor() {
        assert_eq!(inset(-1450, -1920, 0, WIDTH, 18), -1432);
        assert_eq!(inset(-2020, -1920, 0, WIDTH, 18), -1902);
        assert_eq!(inset(-15, -1920, 0, WIDTH, 18), -210);
        assert_eq!(inset(0, 0, 1920, WIDTH * 3 / 2, 27), 27);
    }

    #[test]
    fn saved_length_preserves_short_and_fractional_clips() {
        assert_eq!(duration_label(17), "<0.1 s");
        assert_eq!(duration_label(901), "0.9 s");
        assert_eq!(duration_label(30_000), "30 s");
        assert_eq!(duration_label(30_920), "30.9 s");
        assert_eq!(duration_label(120_995), "121 s");
    }

    #[test]
    #[ignore = "displays two brief confirmations on an interactive Windows desktop"]
    fn save_overlay_replaces_the_previous_popup_and_expires() {
        // A hidden stand-in for the tray owns the popup on this thread.
        unsafe {
            let owner = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!owner.is_null());
            let popup = || GetWindowLongPtrW(owner, GWLP_USERDATA) as HWND;
            let notice = |duration_ms| Notice {
                source: (0, 0),
                duration_ms,
            };
            assert!(show(owner, notice(9_500)));
            let initial = popup();
            let styles = GetWindowLongW(initial, GWL_EXSTYLE) as u32;
            let required = WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST;
            assert_eq!(styles & required, required);
            assert_ne!(IsWindowVisible(initial), 0);
            assert_ne!(GetForegroundWindow(), initial);
            assert!(show(owner, notice(30_900)));
            assert_eq!(IsWindow(initial), 0);
            assert_eq!(GetWindowLongPtrW(popup(), GWLP_USERDATA), 30_900);
            SendMessageW(popup(), WM_TIMER, 1, 0);
            assert!(popup().is_null());
            DestroyWindow(owner);
        }
    }
}
