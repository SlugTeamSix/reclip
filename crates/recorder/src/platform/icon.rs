//! Ask a window for the icon it shows on the taskbar. This never opens the
//! game's process or reads its files.
use reclip_core::icons::GameIcon;
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{Foundation::HWND, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

pub fn window_icon(hwnd: u64) -> Option<GameIcon> {
    let hwnd = hwnd as HWND;
    // SAFETY: Every call accepts a window or icon that has since been destroyed.
    // The timeout stops a busy game from holding up this background thread.
    unsafe {
        let ask = |size: u32| {
            let mut icon = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                size as usize,
                0,
                SMTO_ABORTIFHUNG,
                500,
                &mut icon,
            );
            if sent == 0 { 0 } else { icon }
        };
        [ICON_BIG, ICON_SMALL2]
            .into_iter()
            .map(ask)
            .chain([GCLP_HICON, GCLP_HICONSM].map(|index| GetClassLongPtrW(hwnd, index)))
            .find_map(|icon| pixels(icon as HICON))
    }
}

/// The game owns the icon. Free only the bitmap copies made here.
unsafe fn pixels(icon: HICON) -> Option<GameIcon> {
    if icon.is_null() {
        return None;
    }
    unsafe {
        let mut info = ICONINFO::default();
        if GetIconInfo(icon, &mut info) == 0 {
            return None;
        }
        let result = read(&info);
        DeleteObject(info.hbmMask);
        if !info.hbmColor.is_null() {
            DeleteObject(info.hbmColor);
        }
        result
    }
}

unsafe fn read(info: &ICONINFO) -> Option<GameIcon> {
    unsafe {
        let mut bitmap = BITMAP::default();
        if info.hbmColor.is_null()
            || GetObjectW(
                info.hbmColor,
                size_of::<BITMAP>() as i32,
                (&raw mut bitmap).cast(),
            ) == 0
            || !(1..=256).contains(&bitmap.bmWidth)
            || !(1..=256).contains(&bitmap.bmHeight)
        {
            return None;
        }
        let (width, height) = (bitmap.bmWidth, bitmap.bmHeight);
        let copy = |source| {
            let mut data = vec![0_u8; (width * height * 4) as usize];
            let mut header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // Top row first
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = GetDC(null_mut());
            let lines = GetDIBits(
                dc,
                source,
                0,
                height as u32,
                data.as_mut_ptr().cast(),
                &mut header,
                DIB_RGB_COLORS,
            );
            ReleaseDC(null_mut(), dc);
            (lines == height).then_some(data)
        };
        let mut color = copy(info.hbmColor)?;
        if color.iter().skip(3).step_by(4).all(|alpha| *alpha == 0) {
            // Older icons keep transparency in a separate black and white mask.
            let mask = copy(info.hbmMask)?;
            for (pixel, mask) in color
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(mask.as_chunks::<4>().0)
            {
                pixel[3] = if mask[0] == 0 { 255 } else { 0 };
            }
        }
        GameIcon::new(width as u32, height as u32, color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::core::w;

    #[test]
    fn reads_standard_icons_and_survives_missing_windows() {
        assert!(window_icon(0).is_none());
        // SAFETY: These shared system icons are never destroyed. The window is
        // hidden and owned by this thread.
        unsafe {
            assert!(pixels(null_mut()).is_none());
            for id in [IDI_APPLICATION, IDI_WARNING] {
                let icon = pixels(LoadIconW(null_mut(), id)).unwrap();
                assert_eq!(icon.bgra.len() as u32, icon.width * icon.height * 4);
                assert!(icon.bgra.iter().skip(3).step_by(4).any(|a| *a == 255));
            }
            let hwnd = CreateWindowExW(
                0,
                w!("STATIC"),
                w!("Icon test"),
                0,
                0,
                0,
                10,
                10,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            let icon = LoadIconW(null_mut(), IDI_WARNING);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
            assert_eq!(window_icon(hwnd as u64), pixels(icon));
            DestroyWindow(hwnd);
        }
    }
}
