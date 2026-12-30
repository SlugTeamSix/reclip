//! A confirmation owns the exact scanned file. Hotkey saves can reorder
//! either list while it is open, so no row index survives a user gesture.
use std::{
    io, thread,
    time::{Duration, Instant},
};

use gpui::{Context, CursorStyle, Div, Role, Window, div, prelude::*, px, rgb, rgba};
use reclip_core::library::{self, Clip};

use crate::{Gallery, Panel, theme::*, timeline::file_size};

const BIN: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

pub struct Deletion {
    clip: Clip,
    library: bool,
    phase: Phase,
    _preflight: gpui::Task<()>,
}

enum Phase {
    Checking,
    Ready(library::RecycleTarget),
    Moving,
    Failed(String),
}

impl Gallery {
    pub fn deleting(&self) -> bool {
        self.deletion
            .as_ref()
            .is_some_and(|d| matches!(d.phase, Phase::Moving))
    }

    pub fn delete_button(&self, clip: &Clip, library: bool, cx: &mut Context<Self>) -> Button {
        let id = clip_id(if library { "trash-file" } else { "trash" }, &clip.path);
        if self.exporting.is_some() {
            return small(
                id,
                "Wait for the export to finish before deleting clips",
                Icon::Trash,
            )
            .opacity(0.45)
            .tab_stop(false)
            .cursor(CursorStyle::Arrow);
        }
        let target = clip.clone();
        small(
            id,
            if library {
                "Delete clip"
            } else {
                "Delete clip (Delete)"
            },
            Icon::Trash,
        )
        .on_click(cx.listener(move |app, _, w, cx| app.ask_delete(target.clone(), w, cx)))
    }

    pub fn ask_delete(&mut self, clip: Clip, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() || self.deletion.is_some() {
            return;
        }
        if self.exporting.is_some() {
            self.show(
                "Finish or cancel the export before deleting a clip.",
                None,
                false,
                cx,
            );
            return;
        }
        self.toast = None;
        let folder = self.snapshot.settings.folder.clone();
        let target = clip.clone();
        let task = cx
            .background_executor()
            .spawn(async move { library::RecycleTarget::prepare(target, folder) });
        // Dropping the dialog cancels this listener, so a late result cannot
        // enable confirmation for a different clip.
        let preflight = cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |app, cx| {
                if let Some(d) = &mut app.deletion {
                    d.phase = match result {
                        Ok(target) => Phase::Ready(target),
                        Err(error) => Phase::Failed(error.to_string()),
                    };
                    cx.notify();
                }
            });
        });
        self.deletion = Some(Deletion {
            clip,
            library: self.panel == Some(Panel::Library),
            phase: Phase::Checking,
            _preflight: preflight,
        });
        self.change_panel(Some(Panel::Delete), window, cx);
    }

    pub fn delete_dialog(&self, cx: &mut Context<Self>) -> Div {
        let Some(request) = &self.deletion else {
            return div();
        };
        let busy = matches!(request.phase, Phase::Moving);
        let failed = matches!(request.phase, Phase::Failed(_));
        let clip = &request.clip;
        let filename = clip
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let target = format!("Move to {BIN}");
        let (title_text, description) = match &request.phase {
            Phase::Failed(reason) => ("Couldn’t delete clip", reason.clone()),
            Phase::Moving if self.close_when_idle => (
                "Deleting clip…",
                "Reclip will close when the move finishes.".to_owned(),
            ),
            Phase::Moving => ("Deleting clip…", format!("Moving the file to the {BIN}…")),
            Phase::Checking | Phase::Ready(_) => (
                "Delete clip?",
                format!(
                    "The entire MP4 will move to the {BIN}, including footage outside the trim. You can restore it there."
                ),
            ),
        };
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(
                div()
                    .id("delete-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x000000ae))
                    .when(!busy, |b| {
                        b.on_click(cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)))
                    }),
            )
            .child(
                column()
                    .id("confirm-delete")
                    .track_focus(&self.panel_focus)
                    .tab_group()
                    .role(Role::AlertDialog)
                    .aria_label("Delete clip")
                    .occlude()
                    .w(px(438.))
                    .p(px(22.))
                    .gap(px(13.))
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .rounded(px(9.))
                    .shadow_lg()
                    .child(title(title_text).text_size(px(19.)))
                    .child(
                        row()
                            .gap(px(10.))
                            .child(icon(Icon::Film, 17.).text_color(rgb(MUTED)))
                            .child(
                                div()
                                    .id("delete-name")
                                    .min_w(px(0.))
                                    .truncate()
                                    .child(filename)
                                    .tooltip(hint(clip.path.display().to_string())),
                            )
                            .child(
                                muted(file_size(clip.bytes))
                                    .whitespace_nowrap()
                                    .flex_shrink_0(),
                            ),
                    )
                    .child(muted(description))
                    .when(!busy, |dialog| {
                        dialog.child(
                            row()
                                .justify_end()
                                .mt(px(6.))
                                .gap(px(9.))
                                .child(
                                    action(
                                        "keep-clip",
                                        if failed { "Close" } else { "Cancel" },
                                        false,
                                    )
                                    .child(if failed { "Close" } else { "Cancel" })
                                    .on_click(
                                        cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)),
                                    ),
                                )
                                .child(match request.phase {
                                    Phase::Failed(_) => {
                                        action("open-recovery-folder", "Open clips folder", false)
                                            .child("Open clips folder")
                                            .on_click(cx.listener(|app, _, _, cx| {
                                                app.open_folder(None, cx)
                                            }))
                                    }
                                    Phase::Checking => {
                                        action("checking-file", "Checking file", false)
                                            .opacity(0.6)
                                            .tab_stop(false)
                                            .child("Checking file…")
                                    }
                                    _ => control("recycle-clip", target.clone())
                                        .h(px(32.))
                                        .px(px(12.))
                                        .bg(rgb(0x372525))
                                        .border_1()
                                        .border_color(rgb(0x633737))
                                        .child(target)
                                        .text_color(rgb(0xff9999))
                                        .hover(|s| s.bg(rgb(0x462727)).border_color(rgb(0x804343)))
                                        .on_click(
                                            cx.listener(|app, _, w, cx| app.confirm_delete(w, cx)),
                                        ),
                                }),
                        )
                    }),
            )
    }

    /// Escape and a click outside return to the screen that asked. After the
    /// operation starts there is no safe cancel point in the Windows shell.
    pub fn cancel_delete(&mut self) -> Option<Panel> {
        self.deletion
            .take()
            .filter(|d| d.library)
            .map(|_| Panel::Library)
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = &mut self.deletion else {
            return;
        };
        if !matches!(request.phase, Phase::Ready(_)) || self.exporting.is_some() {
            return;
        }
        let clip = request.clip.clone();
        let folder = self.snapshot.settings.folder.clone();
        if !self.clips.contains(&clip) || clip.path.parent() != Some(&folder) {
            self.change_panel(None, window, cx);
            self.show(
                "The clip changed. Select it again before deleting.",
                None,
                true,
                cx,
            );
            return;
        }
        let Phase::Ready(target) = std::mem::replace(&mut request.phase, Phase::Moving) else {
            unreachable!()
        };
        let owner = crate::titlebar::native_handle(window);
        let player = self
            .editor
            .as_mut()
            .filter(|e| e.clip == clip)
            .map(|e| e.stop_preview());
        self.request_previews(cx);
        let thumbnail = self.previews.wait_for_clip(&clip);
        let (send, receive) = async_channel::bounded(1);
        let worker = thread::Builder::new()
            .name("recycle-clip".into())
            .spawn(move || {
                let result =
                    wait_for_release([player, thumbnail]).and_then(|()| target.recycle(owner));
                let _ = send.try_send(result);
            });
        if let Err(err) = worker {
            self.finish_delete(Err(err), window, cx);
            return;
        }
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = receive.recv().await.unwrap_or_else(|_| {
                Err(io::Error::other("The file operation stopped unexpectedly"))
            });
            let _ = cx.update(|w, cx| {
                let _ = view.update(cx, |app, cx| app.finish_delete(result, w, cx));
            });
        })
        .detach();
    }

    fn finish_delete(
        &mut self,
        result: io::Result<()>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut request) = self.deletion.take() else {
            return;
        };
        if self.close_when_idle && (result.is_ok() || !self.connected) {
            if let Err(error) = result {
                crate::report(&format!("Could not move the clip to the {BIN}.\n\n{error}"));
            }
            cx.quit();
            return;
        }
        self.close_when_idle = false;
        let current = self.editor.as_ref().is_some_and(|e| e.clip == request.clip);
        match result {
            Ok(()) => {
                if let Some(row) = self.clips.iter().position(|c| *c == request.clip) {
                    self.clips.remove(row);
                    if current {
                        self.select(
                            self.clips.len().checked_sub(1).map(|last| row.min(last)),
                            cx,
                        );
                    }
                }
                self.show(format!("Clip moved to the {BIN}"), None, false, cx);
            }
            Err(err) => {
                if let Some(editor) = self.editor.as_mut().filter(|_| current) {
                    editor.reopen(self.volume, self.muted, cx);
                }
                // Recovery information must remain visible until dismissed.
                request.phase = Phase::Failed(err.to_string());
                self.deletion = Some(request);
                self.request_previews(cx);
                self.scan(cx);
                cx.notify();
                return;
            }
        }
        let panel = (request.library && !self.clips.is_empty()).then_some(Panel::Library);
        self.change_panel(panel, window, cx);
        if panel.is_none() {
            self.scan(cx);
        }
    }

    pub fn deletion_target(&self) -> Option<&Clip> {
        self.deletion
            .as_ref()
            .filter(|d| matches!(d.phase, Phase::Moving))
            .map(|d| &d.clip)
    }
}

fn wait_for_release(readers: [Option<async_channel::Receiver<()>>; 2]) -> io::Result<()> {
    let started = Instant::now();
    while readers.iter().flatten().any(|r| !r.is_closed()) {
        if started.elapsed() >= Duration::from_secs(5) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "The preview is still closing. Try again in a moment.",
            ));
        }
        thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}
