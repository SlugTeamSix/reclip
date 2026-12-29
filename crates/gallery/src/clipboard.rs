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

fn copy(path: &Path) -> Result<()> {
    // SAFETY: This is a dedicated STA. The shell object and the source path
    // live through the flush, so paste still works after this thread exits.
    unsafe {
        OleInitialize(None)?;
        let _apartment = Apartment;
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        OleSetClipboard(&data)?;
        OleFlushClipboard()
    }
}

impl Gallery {
    pub(super) fn copy_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.copying {
            return;
        }
        let (tx, rx) = async_channel::bounded(1);
        let worker = thread::Builder::new()
            .name("copy-clip".into())
            .spawn(move || {
                let result = if path.is_file() {
                    copy(&path).map_err(|error| format!("Can't copy this file. {error}"))
                } else {
                    Err("This file is unavailable. Refresh the gallery and try again.".to_owned())
                };
                let _ = tx.try_send(result);
            });
        if let Err(err) = worker {
            self.show(
                format!("Can't start the clipboard worker. {err}"),
                None,
                true,
                cx,
            );
            return;
        }
        self.copying = true;
        cx.spawn(async move |view, cx| {
            let result = rx.recv().await;
            let _ = view.update(cx, |app, cx| {
                app.copying = false;
                match result {
                    Ok(Ok(())) => app.show("MP4 copied. Paste it with Ctrl+V.", None, false, cx),
                    Ok(Err(reason)) => app.show(reason, None, true, cx),
                    Err(_) => app.show("The clipboard worker stopped.", None, true, cx),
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
        thread::spawn(move || copy(&target))
            .join()
            .unwrap()
            .unwrap();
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
