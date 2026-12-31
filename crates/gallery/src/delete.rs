//! A confirmation owns the exact scanned files. Hotkey saves can reorder
//! either list while it is open, so no row index survives a user gesture.
use std::{
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use gpui::{Context, CursorStyle, Div, Role, Window, div, prelude::*, px, rgb, rgba};
use reclip_core::{
    Command,
    library::{Clip, DeleteTarget, catalog::Store},
};

use crate::{Gallery, Panel, theme::*, timeline::file_size};

const BIN: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

/// Names shown in the dialog before it only counts them.
const LISTED: usize = 4;

pub struct Deletion {
    clips: Vec<Clip>,
    phase: Phase,
    _preflight: gpui::Task<()>,
}

/// A clip that has to stay, and why.
type Kept = (Clip, String);

#[derive(Default)]
struct Outcome {
    deleted: Vec<Clip>,
    kept: Vec<Kept>,
    metadata_failed: bool,
}

/// What the check found: files we can delete and ones we already know we can't.
struct Checked {
    targets: Vec<(Clip, DeleteTarget)>,
    kept: Vec<Kept>,
}

fn check_files(clips: Vec<Clip>, folder: PathBuf) -> Checked {
    let mut checked = Checked {
        targets: Vec::with_capacity(clips.len()),
        kept: vec![],
    };
    for clip in clips {
        match DeleteTarget::prepare(clip.clone(), folder.clone()) {
            Ok(target) => checked.targets.push((clip, target)),
            Err(error) => checked.kept.push((clip, error.to_string())),
        }
    }
    checked
}

fn plural(count: usize) -> String {
    match count {
        1 => "1 clip".into(),
        _ => format!("{count} clips"),
    }
}

/// One reason in full. With several clips, say which one it is about.
fn reasons(kept: &[Kept], single: bool) -> String {
    let Some((clip, reason)) = kept.first() else {
        return String::new();
    };
    if single {
        return reason.clone();
    }
    let more = match kept.len() - 1 {
        0 => String::new(),
        1 => " 1 other clip had problems too.".into(),
        n => format!(" {n} other clips had problems too."),
    };
    format!("{}: {reason}{more}", clip.name)
}

enum Phase {
    Checking,
    Ready(Checked),
    Deleting,
    Failed(String),
}

impl Gallery {
    pub fn deleting(&self) -> bool {
        self.deletion
            .as_ref()
            .is_some_and(|d| matches!(d.phase, Phase::Deleting))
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
                "Permanently delete clip"
            } else {
                "Permanently delete clip (Delete)"
            },
            Icon::Trash,
        )
        .on_click(cx.listener(move |app, _, w, cx| app.ask_delete(vec![target.clone()], w, cx)))
    }

    pub fn ask_delete(&mut self, clips: Vec<Clip>, window: &mut Window, cx: &mut Context<Self>) {
        if clips.is_empty() || self.drag.is_some() || self.deletion.is_some() || self.saving_library
        {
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
        let targets = clips.clone();
        let single = clips.len() == 1;
        let task = cx
            .background_executor()
            .spawn(async move { check_files(targets, folder) });
        // Dropping the dialog cancels this listener, so a late result cannot
        // enable confirmation for a different clip.
        let preflight = cx.spawn(async move |view, cx| {
            let checked = task.await;
            let _ = view.update(cx, |app, cx| {
                if let Some(d) = &mut app.deletion {
                    d.phase = if checked.targets.is_empty() {
                        Phase::Failed(reasons(&checked.kept, single))
                    } else {
                        Phase::Ready(checked)
                    };
                    cx.notify();
                }
            });
        });
        self.deletion = Some(Deletion {
            clips,
            phase: Phase::Checking,
            _preflight: preflight,
        });
        self.change_panel(Some(Panel::Delete), window, cx);
    }

    pub fn delete_dialog(&self, cx: &mut Context<Self>) -> Div {
        let Some(request) = &self.deletion else {
            return div();
        };
        let busy = matches!(request.phase, Phase::Deleting);
        let failed = matches!(request.phase, Phase::Failed(_));
        let count = request.clips.len();
        let single = count == 1;
        let clips = if single {
            "clip".to_owned()
        } else {
            plural(count)
        };
        let target = "Delete permanently";
        let (title_text, description) = match &request.phase {
            Phase::Failed(reason) if single => ("Couldn’t delete clip".to_owned(), reason.clone()),
            Phase::Failed(reason) => (format!("Couldn’t delete {clips}"), reason.clone()),
            Phase::Deleting => (
                format!("Deleting {clips}…"),
                if self.close_when_idle {
                    "Reclip will close when deletion finishes."
                } else if single {
                    "Permanently deleting the MP4…"
                } else {
                    "Permanently deleting the MP4s…"
                }
                .to_owned(),
            ),
            Phase::Checking | Phase::Ready(_) => (
                format!("Permanently delete {clips}?"),
                if single {
                    format!(
                        "This deletes the entire MP4, including footage outside the trim. It skips the {BIN} and can’t be undone."
                    )
                } else {
                    format!(
                        "This deletes every MP4 completely. It skips the {BIN} and can’t be undone."
                    )
                },
            ),
        };
        let confirming = matches!(request.phase, Phase::Checking | Phase::Ready(_));
        let favorites = request.clips.iter().filter(|c| self.starred(c)).count();
        let favorites = (confirming && !single && favorites != 0).then(|| match favorites {
            1 => "1 of them is a favorite.".to_owned(),
            n if n == count => "They are all favorites.".to_owned(),
            n => format!("{n} of them are favorites."),
        });
        let blocked = match &request.phase {
            Phase::Ready(checked) if !checked.kept.is_empty() => Some(format!(
                "{} can’t be deleted and will stay. {}",
                plural(checked.kept.len()),
                reasons(&checked.kept, false)
            )),
            _ => None,
        };
        let bytes: u64 = request.clips.iter().map(|clip| clip.bytes).sum();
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
                    .bg(rgba(SCRIM))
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
                    .aria_label("Permanently delete clips")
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
                        column()
                            .gap(px(5.))
                            .children(request.clips.iter().take(LISTED).enumerate().map(
                                |(i, clip)| {
                                    let name = clip.path.file_name().unwrap_or_default();
                                    row()
                                        .gap(px(10.))
                                        .child(icon(Icon::Film, 17.).text_color(rgb(MUTED)))
                                        .child(
                                            div()
                                                .id(("delete-name", i))
                                                .min_w(px(0.))
                                                .truncate()
                                                .child(name.to_string_lossy().into_owned())
                                                .tooltip(hint(clip.path.display().to_string())),
                                        )
                                        .child(
                                            muted(file_size(clip.bytes))
                                                .whitespace_nowrap()
                                                .flex_shrink_0(),
                                        )
                                },
                            ))
                            .when(!single, |list| {
                                let total = file_size(bytes);
                                list.child(muted(match count.saturating_sub(LISTED) {
                                    0 => format!("{total} in total"),
                                    more => format!("and {more} more, {total} in total"),
                                }))
                            }),
                    )
                    .children(
                        favorites
                            .into_iter()
                            .chain(blocked)
                            .map(|text| div().text_color(rgb(ALERT)).child(text)),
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
                                        action("open-clips-folder", "Open clips folder", false)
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
                                    _ => control("delete-permanently", target)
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

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(request) = &mut self.deletion else {
            return;
        };
        if !matches!(request.phase, Phase::Ready(_)) || self.exporting.is_some() {
            return;
        }
        let clips = request.clips.clone();
        let folder = self.snapshot.settings.folder.clone();
        if !self.clips.contains_all(&clips)
            || clips.iter().any(|clip| clip.path.parent() != Some(&folder))
        {
            self.change_panel(None, window, cx);
            let message = if clips.len() == 1 {
                "The clip changed. Select it again before deleting."
            } else {
                "Some clips changed. Check your selection before deleting."
            };
            self.show(message, None, true, cx);
            return;
        }
        let Phase::Ready(checked) = std::mem::replace(&mut request.phase, Phase::Deleting) else {
            unreachable!()
        };
        let player = self
            .editor
            .as_mut()
            .filter(|e| clips.contains(&e.clip))
            .map(|e| e.stop_preview());
        self.request_previews(cx);
        // Each reader works on one clip at a time.
        let thumbnail = clips.iter().find_map(|c| self.previews.wait_for_clip(c));
        let waveform = clips.iter().find_map(|c| self.waveforms.closing(c));
        let hover = self.hover.closing();
        let (send, receive) = async_channel::bounded(1);
        let worker = thread::Builder::new()
            .name("delete-clip".into())
            .spawn(move || {
                let released = wait_for_release([player, thumbnail, waveform, hover]);
                let _ = send.try_send(delete_files(checked, released, &folder));
            });
        if let Err(err) = worker {
            self.finish_delete(failed(clips, &err), window, cx);
            return;
        }
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let outcome = receive.recv().await.unwrap_or_else(|_| {
                let error = io::Error::other("The file operation stopped unexpectedly");
                failed(clips, &error)
            });
            let _ = cx.update(|w, cx| {
                let _ = view.update(cx, |app, cx| app.finish_delete(outcome, w, cx));
            });
        })
        .detach();
    }

    fn finish_delete(&mut self, outcome: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut request) = self.deletion.take() else {
            return;
        };
        let Outcome {
            deleted,
            kept,
            metadata_failed,
        } = outcome;
        // The recorder only follows its latest save.
        let saved = self.snapshot.saved.clone();
        if let Some(path) = saved.filter(|path| deleted.iter().any(|clip| clip.path == *path)) {
            self.snapshot.saved = None;
            if self.connected {
                self.send(Command::ClipDeleted(path), cx);
            }
        }
        let single = request.clips.len() == 1;
        if self.close_when_idle && (kept.is_empty() || !self.connected) {
            if !kept.is_empty() {
                let reason = reasons(&kept, single);
                crate::report(&format!(
                    "Could not delete {}.\n\n{reason}",
                    plural(kept.len())
                ));
            }
            cx.quit();
            return;
        }
        self.close_when_idle = false;
        if !deleted.is_empty() {
            self.clips
                .remove(&deleted, &self.filter, self.browse.oldest_first);
            // Clips that couldn't be deleted stay selected.
            self.picks.retain(self.clips.iter());
            self.previews.retain_clips(&self.clips.files, cx);
            self.waveforms.retain_clips(&self.clips.files);
            self.browse.cursor = None;
            self.drafts.retain(|(clip, _)| !deleted.contains(clip));
            if self
                .editor
                .as_ref()
                .is_some_and(|e| deleted.contains(&e.clip))
            {
                self.select(None, cx);
            }
        }
        if !kept.is_empty() {
            if let Some(editor) = &mut self.editor
                && kept.iter().any(|(clip, _)| *clip == editor.clip)
            {
                editor.reopen(self.volume, self.muted, cx);
            }
            // Keep the failure visible until dismissed.
            let reason = reasons(&kept, kept.len() == 1);
            request.phase = Phase::Failed(match deleted.len() {
                0 => reason,
                n => format!("{reason} Reclip deleted the other {n}."),
            });
            request.clips = kept.into_iter().map(|(clip, _)| clip).collect();
            self.deletion = Some(request);
            self.request_previews(cx);
            self.scan(cx);
            cx.notify();
            return;
        }
        let message = if single {
            "Clip permanently deleted".to_owned()
        } else {
            format!("{} permanently deleted", plural(deleted.len()))
        };
        if metadata_failed {
            let message = format!("{message}. Reclip couldn’t update its library.");
            self.show(message, None, true, cx);
        } else {
            self.show(message, None, false, cx);
        }
        self.change_panel(None, window, cx);
        self.scan(cx);
    }

    pub fn being_deleted(&self, clip: &Clip) -> bool {
        self.deletion
            .as_ref()
            .is_some_and(|d| matches!(d.phase, Phase::Deleting) && d.clips.contains(clip))
    }
}

/// Nothing was deleted, for one reason that applies to every clip.
fn failed(clips: Vec<Clip>, error: &io::Error) -> Outcome {
    let reason = error.to_string();
    Outcome {
        kept: clips.into_iter().map(|c| (c, reason.clone())).collect(),
        ..Default::default()
    }
}

/// One clip in use doesn't stop the others.
fn delete_files(checked: Checked, released: io::Result<()>, folder: &Path) -> Outcome {
    let Checked { targets, kept } = checked;
    if let Err(error) = released {
        let clips = targets.into_iter().map(|(clip, _)| clip);
        return failed(
            clips.chain(kept.into_iter().map(|(c, _)| c)).collect(),
            &error,
        );
    }
    let mut outcome = Outcome {
        kept,
        ..Default::default()
    };
    for (clip, target) in targets {
        match target.delete_permanently() {
            Ok(()) => outcome.deleted.push(clip),
            Err(error) => outcome.kept.push((clip, error.to_string())),
        }
    }
    outcome.metadata_failed = Store::for_folder(folder)
        .and_then(|store| store.deleted(&outcome.deleted))
        .is_err();
    outcome
}

pub(super) fn wait_for_release(
    readers: [Option<async_channel::Receiver<()>>; 4],
) -> io::Result<()> {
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

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use reclip_core::library::scan;
    use std::{fs, os::windows::fs::OpenOptionsExt};

    #[test]
    fn a_clip_in_use_stays_while_the_others_go() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["one", "two", "three", "read only", "unrelated"] {
            fs::write(folder.path().join(name).with_extension("mp4"), name).unwrap();
        }
        let locked = folder.path().join("read only.mp4");
        let mut access = fs::metadata(&locked).unwrap().permissions();
        access.set_readonly(true);
        fs::set_permissions(&locked, access.clone()).unwrap();
        let mut clips = scan(folder.path()).unwrap();
        clips.retain(|clip| clip.name != "unrelated");
        clips.sort_by(|a, b| a.name.cmp(&b.name));

        let checked = check_files(clips.clone(), folder.path().into());
        assert_eq!((checked.targets.len(), checked.kept.len()), (3, 1));
        let player = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(folder.path().join("two.mp4"))
            .unwrap();
        let _writer = fs::File::options()
            .read(true)
            .share_mode(3)
            .open(folder.path().join("one.mp4"))
            .unwrap();
        let outcome = delete_files(checked, Ok(()), folder.path());
        drop(player);
        let names = |clips: Vec<&Clip>| clips.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        let kept: Vec<_> = outcome.kept.iter().map(|(clip, _)| clip).collect();
        assert_eq!(names(outcome.deleted.iter().collect()), ["three"]);
        assert_eq!(names(kept), ["read only", "one", "two"]);
        assert!(!outcome.metadata_failed);
        let text = reasons(&outcome.kept, false);
        assert!(
            text.starts_with("read only: ") && text.ends_with(" 2 other clips had problems too.")
        );
        assert_eq!(scan(folder.path()).unwrap().len(), 4);

        // A preview that never closes keeps every file.
        let rest = check_files(clips[1..2].to_vec(), folder.path().into());
        let stuck = Err(io::Error::other("Still closing"));
        let outcome = delete_files(rest, stuck, folder.path());
        assert!(outcome.deleted.is_empty() && outcome.kept[0].1 == "Still closing");
        assert_eq!(reasons(&outcome.kept, true), "Still closing");

        #[allow(clippy::permissions_set_readonly_false)]
        access.set_readonly(false);
        fs::set_permissions(&locked, access).unwrap();
    }
}
