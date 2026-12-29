//! Place the selected file on the Windows clipboard like Explorer's Copy.
//! Never put an unexported selection or an automatic save on the clipboard.
use gpui::Context;
use std::{
    path::{Path, PathBuf},
    thread,
};
use windows::{
    Win32::{
        System::{
            Com::IDataObject,
            Ole::{OleFlushClipboard, OleInitialize, OleSetClipboard, OleUninitialize},
        },
        UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
    },
    core::{HSTRING, Result},
};

use crate::Gallery;

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Paired with successful OleInitialize on this same worker.
        unsafe { OleUninitialize() }
    }
}

pub fn sequence() -> u32 {
    // SAFETY: This just reads the window station's clipboard change counter.
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

fn copy(path: &Path, expected: Option<u32>) -> Result<bool> {
    // SAFETY: This is a dedicated STA. The shell object and the source path
    // live through the flush, so paste still works after this thread exits.
    unsafe {
        OleInitialize(None)?;
        let _apartment = Apartment;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        // A long render can outlive the user's next Copy. Check just before
        // the write. Windows does not offer an atomic compare-and-set here.
        if expected.is_some_and(|old| sequence() != old) {
            return Ok(false);
        }
        OleSetClipboard(&data)?;
        OleFlushClipboard()?;
        Ok(true)
    }
}

pub async fn copy_path(path: PathBuf, expected: Option<u32>) -> std::result::Result<(), String> {
    let (tx, rx) = async_channel::bounded(1);
    thread::Builder::new()
        .name("copy-clip".into())
        .spawn(move || {
            let result = if path.is_file() {
                match copy(&path, expected) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err("Clipboard changed. Use Copy file to replace it.".into()),
                    Err(err) => Err(format!("Can't copy this file. {err}")),
                }
            } else {
                Err("This file is unavailable. Refresh the gallery and try again.".to_owned())
            };
            let _ = tx.try_send(result);
        })
        .map_err(|err| format!("Can't start the clipboard worker. {err}"))?;
    rx.recv()
        .await
        .map_err(|_| "The clipboard worker stopped.")?
}

impl Gallery {
    pub(super) fn copy_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.copying {
            return;
        }
        self.copying = true;
        cx.spawn(async move |view, cx| {
            let result = copy_path(path, None).await;
            let _ = view.update(cx, |app, cx| {
                app.copying = false;
                match result {
                    Ok(()) => app.show("MP4 copied. Paste it with Ctrl+V.", None, false, cx),
                    Err(reason) => app.show(reason, None, true, cx),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{
        System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            Ole::CF_HDROP,
        },
        UI::Shell::{DragQueryFileW, HDROP},
    };

    #[test]
    #[ignore = "replaces the interactive Windows clipboard. Use an isolated desktop"]
    fn copied_file_survives_worker_exit() {
        let file = std::env::current_exe().unwrap();
        let target = file.clone();
        let before = sequence();
        assert!(
            thread::spawn(move || copy(&target, Some(before)))
                .join()
                .unwrap()
                .unwrap()
        );
        // A second, delayed export must leave the newer clipboard intact.
        let changed = sequence();
        assert_ne!(changed, before);
        let target = file.clone();
        assert!(
            !thread::spawn(move || copy(&target, Some(before)))
                .join()
                .unwrap()
                .unwrap()
        );
        assert_eq!(sequence(), changed);
        // SAFETY: Only read the shell-owned handle while the clipboard is open.
        let name = unsafe {
            OpenClipboard(None).unwrap();
            let drop = HDROP(GetClipboardData(u32::from(CF_HDROP.0)).unwrap().0);
            let mut name = vec![0; DragQueryFileW(drop, 0, None) as usize + 1];
            let len = DragQueryFileW(drop, 0, Some(&mut name));
            CloseClipboard().unwrap();
            OsString::from_wide(&name[..len as usize])
        };
        assert_eq!(
            PathBuf::from(name).canonicalize().unwrap(),
            file.canonicalize().unwrap()
        );
    }
}
