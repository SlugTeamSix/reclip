use gpui::{
    Context, CursorStyle, Div, FontWeight, KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Role, Window, div, img, prelude::*, px, rgb,
};
use reclip_core::{Command, State};

use crate::{
    Gallery, Panel, Toast,
    clips::caption,
    editor::{Edit, Editor},
    theme::*,
    timeline::Marker,
};

impl Gallery {
    pub fn detecting_games(&self) -> bool {
        self.snapshot.settings.auto && !self.snapshot.settings.games.is_empty()
    }

    pub fn status(&self) -> (u32, String) {
        let snapshot = &self.snapshot;
        let seconds = snapshot.settings.buffer_seconds;
        if !self.connected {
            return (MUTED, "Connecting…".into());
        }
        match &snapshot.state {
            State::Paused if snapshot.manual => (ALERT, "Window paused".into()),
            State::Paused => (ALERT, "Paused".into()),
            State::Suspended { game } => (ALERT, format!("Game minimized · {game}")),
            State::Idle if self.detecting_games() => (MUTED, "Waiting for a game".into()),
            State::Idle => (MUTED, "Choose a window".into()),
            State::Error { .. } => (ALERT, "Recorder error".into()),
            State::Starting { game } => (ACCENT, format!("Starting {game}")),
            State::Recording { game, .. } if snapshot.buffered_ms == 0 => {
                (ALERT, format!("Waiting for frames · {game}"))
            }
            State::Recording { game, .. } => {
                let buffered = (snapshot.buffered_ms / 1000).min(u64::from(seconds));
                let time = if buffered < u64::from(seconds) {
                    format!("{buffered}/{seconds}s")
                } else {
                    format!("{seconds}s")
                };
                (RECORDING, format!("{time}  ·  {game}"))
            }
        }
    }

    pub fn warning(&self) -> Option<&str> {
        if let Some(message) = &self.library_error {
            return Some(message);
        }
        if let State::Error { message } = &self.snapshot.state {
            Some(message)
        } else {
            self.snapshot.warning.as_deref()
        }
    }

    fn header(&self, sidebar: f32, width: f32, cx: &mut Context<Self>) -> Div {
        let (color, status) = self.status();
        let wide = sidebar > 0.;
        let clip = self
            .editor
            .as_ref()
            .filter(|_| self.exporting.is_none())
            .map(|e| &e.clip);
        let video = self.editor.as_ref().and_then(|e| e.info.as_ref());
        let saving = self.snapshot.saving;
        row()
            .h(px(54.))
            .flex_shrink_0()
            .border_b_1()
            .border_color(rgb(BORDER))
            .pr(px(14.))
            .bg(rgb(PANEL))
            .child(
                row()
                    .gap(px(9.))
                    .pl(px(17.))
                    .pr(px(12.))
                    .h_full()
                    .when(wide, |b| {
                        b.w(px(sidebar))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(rgb(BORDER))
                    })
                    .child(icon(Icon::Logo, 26.))
                    .child(
                        title("Reclip")
                            .text_size(px(18.))
                            .font_weight(FontWeight::BOLD),
                    )
                    .when(wide, |r| {
                        r.child(spacer()).child(
                            small(
                                "browse-library",
                                "Expand clip library (Ctrl+L)",
                                Icon::Expand,
                            )
                            .on_click(cx.listener(|app, _, w, cx| {
                                app.change_panel(Some(Panel::Library), w, cx)
                            })),
                        )
                    }),
            )
            .when(!wide, |r| {
                r.child(
                    control("library", "Browse clips (Ctrl+L)")
                        .h(px(32.))
                        .px(px(9.))
                        .hover(|s| s.bg(rgb(HOVER)))
                        .child("Clips")
                        .child(icon(Icon::Down, 14.).text_color(rgb(MUTED)))
                        .on_click(cx.listener(|app, _, w, cx| {
                            app.change_panel(Some(Panel::Library), w, cx)
                        })),
                )
            })
            .child(
                row()
                    .min_w(px(0.))
                    .flex_1()
                    .pl(px(18.))
                    .pr(px(10.))
                    .gap(px(12.))
                    .when_some(self.exporting.as_ref(), |r, task| {
                        let stopping = task.control.cancelled();
                        let finishing = task.control.publishing();
                        let status = if stopping {
                            "Cancelling…".to_owned()
                        } else if finishing {
                            "Finishing…".to_owned()
                        } else {
                            format!("Exporting {}%", task.percent)
                        };
                        r.child(title(status).whitespace_nowrap().flex_shrink_0())
                            .when(wide, |r| {
                                r.child(muted(task.name.clone()).truncate().min_w(px(0.)))
                            })
                            .when(!stopping && !finishing, |r| {
                                r.child(
                                    action("cancel-export", "Cancel export", false)
                                        .h(px(30.))
                                        .px(px(10.))
                                        .child("Cancel")
                                        .tooltip(hint(format!("Cancel export of {}", task.name)))
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            if let Some(task) = &app.exporting {
                                                task.control.cancel();
                                                cx.notify();
                                            }
                                        })),
                                )
                            })
                    })
                    .when_some(clip, |r, clip| {
                        r.child(
                            title(caption(&clip.name).0.to_owned())
                                .min_w(px(0.))
                                .truncate()
                                .id("clip-name")
                                .tooltip(hint(clip.name.clone())),
                        )
                    })
                    .when(
                        wide && width - sidebar >= 766. && self.exporting.is_none(),
                        |r| {
                            r.when_some(video, |r, v| {
                                r.child(
                                    muted(format!(
                                        "{} × {}   ·   {:.0} fps{}",
                                        v.width,
                                        v.height,
                                        v.fps,
                                        if v.has_audio() { "" } else { "   ·   Silent" }
                                    ))
                                    .text_size(px(12.))
                                    .flex_shrink_0()
                                    .whitespace_nowrap(),
                                )
                            })
                        },
                    ),
            )
            .child(
                control("status", status.clone())
                    .h(px(32.))
                    .px(px(9.))
                    .mr(px(6.))
                    .max_w(px(if width - sidebar >= 766. {
                        229.
                    } else if self.exporting.is_some() {
                        154.
                    } else {
                        180.
                    }))
                    .text_color(rgb(MUTED))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .tooltip(hint(format!("{status} · Recording settings")))
                    .child(dot(color))
                    .child(div().min_w(px(0.)).truncate().child(status))
                    .on_click(cx.listener(|app, _, w, cx| {
                        let panel = if matches!(app.snapshot.state, State::Idle)
                            && !app.detecting_games()
                        {
                            Panel::Windows
                        } else {
                            Panel::Recorder
                        };
                        app.change_panel(Some(panel), w, cx)
                    })),
            )
            .child(
                action(
                    "save",
                    "Save replay",
                    self.can_save() && self.editor.is_none(),
                )
                .gap(px(9.))
                .px(px(10.))
                .when(!self.can_save(), |b| {
                    b.opacity(0.54).tab_stop(false).cursor(CursorStyle::Arrow)
                })
                .when(self.can_save(), |b| {
                    b.on_click(cx.listener(|app, _, _, cx| app.send(Command::Save, cx)))
                })
                .tooltip(hint(format!(
                    "Save up to {} seconds of buffered video",
                    self.snapshot.settings.buffer_seconds
                )))
                .child(if saving {
                    "Saving…"
                } else if wide {
                    "Save replay"
                } else {
                    "Save"
                })
                .when_some(self.snapshot.visible_key(), |b, key| {
                    b.child(
                        mono(key)
                            .text_size(px(11.))
                            .line_height(px(17.))
                            .px(px(4.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(rgb(0x666666)),
                    )
                }),
            )
            .child(
                small("settings", "Recording settings (Ctrl+,)", Icon::Settings)
                    .ml(px(9.))
                    .on_click(
                        cx.listener(|app, _, w, cx| app.change_panel(Some(Panel::Recorder), w, cx)),
                    ),
            )
    }

    fn preview(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let mut screen = column()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(rgb(0x050505));
        if let Some(info) = &editor.info {
            screen = screen.child(editor.measure_preview(info, cx));
        }
        if let Some(reason) = &editor.error {
            screen = screen.child(
                column()
                    .items_center()
                    .gap(px(8.))
                    .px(px(22.))
                    .max_w(px(540.))
                    .child(icon(Icon::Alert, 22.).text_color(rgb(ALERT)))
                    .child(title("Can't preview this clip"))
                    .child(
                        muted("Check that the MP4 is complete and plays on this computer.")
                            .text_center()
                            .id("preview-error")
                            .tooltip(hint(reason.clone())),
                    ),
            );
        } else if let Some(image) = &editor.frame {
            screen = screen
                .child(
                    img(image.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    div()
                        .id("toggle-preview")
                        .absolute()
                        .inset_0()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Play, cx))),
                );
        } else {
            screen = screen.child(muted("Opening clip…"));
        }
        screen
    }

    fn clips_view(
        &self,
        editor: &Editor,
        sidebar: f32,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        row()
            .flex_1()
            .min_h(px(0.))
            .when(sidebar > 0., |r| r.child(self.sidebar(sidebar, cx)))
            .child(
                column()
                    .h_full()
                    .flex_1()
                    .min_w(px(0.))
                    .child(self.preview(editor, cx))
                    .child(self.trimmer(editor, compact, cx)),
            )
    }

    fn empty(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let paused = matches!(self.snapshot.state, State::Paused);
        let unavailable = self.library_error.is_some();
        let busy = self.scanning || !self.connected || self.snapshot.saving;
        let trigger = self
            .snapshot
            .visible_key()
            .map_or_else(|| "choose Save replay".into(), |key| format!("press {key}"));
        let (heading, explanation, label) = if self.snapshot.saving {
            ("Saving replay…", String::new(), "")
        } else if busy {
            ("Opening clips…", String::new(), "")
        } else if unavailable {
            (
                "Clips folder unavailable",
                self.library_error.clone().unwrap_or_default(),
                "Change folder",
            )
        } else if let State::Error { .. } = &self.snapshot.state {
            (
                "Recording unavailable",
                "Choose a different window, or check the recorder settings.".into(),
                "Choose a window",
            )
        } else if paused {
            (
                "Recording paused",
                if self.snapshot.manual {
                    "Resume to record the selected window again."
                } else if self.detecting_games() {
                    "Resume recording to start buffering games again."
                } else {
                    "Resume and choose a window to record."
                }
                .into(),
                "Resume recording",
            )
        } else if let State::Suspended { game } = &self.snapshot.state {
            (
                "Game minimized",
                format!("Restore {game} to resume buffering."),
                "Choose a window",
            )
        } else if self.can_save() {
            (
                "Replay ready",
                format!(
                    "During a game, {trigger} to keep the last {} seconds.",
                    self.snapshot.settings.buffer_seconds
                ),
                "Save replay",
            )
        } else if let State::Starting { game } | State::Recording { game, .. } =
            &self.snapshot.state
        {
            (
                "Starting replay buffer",
                format!("Once {game} starts recording, {trigger} to save a clip."),
                "Choose a window",
            )
        } else if self.detecting_games() {
            (
                "No clips yet",
                format!(
                    "Open a known game, then {trigger} to save the last {} seconds.",
                    self.snapshot.settings.buffer_seconds
                ),
                "Choose a window",
            )
        } else {
            (
                "No clips yet",
                format!("Choose a window, then {trigger} to save."),
                "Choose a window",
            )
        };
        row()
            .flex_1()
            .min_h(px(0.))
            .child(
                column()
                    .flex_1()
                    .h_full()
                    .min_w(px(0.))
                    .px(px(22.))
                    .items_center()
                    .justify_center()
                    .child(
                        title(heading)
                            .text_size(px(22.))
                            .line_height(px(29.))
                            .text_center(),
                    )
                    .when(!busy, |c| {
                        c.child(
                            muted(explanation)
                                .mt(px(9.))
                                .text_size(px(14.))
                                .line_height(px(21.))
                                .max_w(px(320.))
                                .text_center(),
                        )
                        .child(
                            row()
                                .mt(px(22.))
                                .gap(px(9.))
                                .child(action("first-clip", label, true).child(label).on_click(
                                    cx.listener(|app, _, w, cx| {
                                        if app.library_error.is_some() {
                                            app.pick_path(false, cx);
                                        } else if app.can_save() {
                                            app.send(Command::Save, cx);
                                        } else if matches!(app.snapshot.state, State::Paused) {
                                            app.send(Command::Resume, cx);
                                        } else {
                                            app.change_panel(Some(Panel::Windows), w, cx);
                                        }
                                    }),
                                ))
                                .child(
                                    action(
                                        "manage",
                                        if unavailable { "Retry" } else { "Known games" },
                                        false,
                                    )
                                    .child(if unavailable { "Retry" } else { "Known games" })
                                    .on_click(cx.listener(
                                        |app, _, w, cx| {
                                            if app.library_error.is_some() {
                                                app.scan(cx);
                                            } else {
                                                app.change_panel(Some(Panel::Games), w, cx);
                                            }
                                        },
                                    )),
                                ),
                        )
                    }),
            )
            .child(self.quick_recorder(compact, cx))
    }

    fn banner(&self, message: &str, cx: &mut Context<Self>) -> Button {
        control("warning", message.to_owned())
            .h(px(36.))
            .gap(px(10.))
            .px(px(16.))
            .justify_start()
            .rounded(px(0.))
            .bg(rgb(HOVER))
            .text_color(rgb(ALERT))
            .tooltip(hint(message.to_owned()))
            .child(icon(Icon::Alert, 16.).text_color(rgb(ALERT)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .child(message.to_owned()),
            )
            .child("Settings")
            .on_click(cx.listener(|app, _, w, cx| {
                let panel = if app.snapshot.shortcut_conflict() && app.library_error.is_none() {
                    Panel::Shortcuts
                } else {
                    Panel::Recorder
                };
                app.change_panel(Some(panel), w, cx)
            }))
    }

    fn notice(&self, toast: &Toast, sidebar: f32, cx: &mut Context<Self>) -> Div {
        let (glyph, color) = if toast.error {
            (Icon::Alert, ALERT)
        } else if toast.file.is_some() {
            (Icon::Check, GOOD)
        } else {
            (Icon::Info, ACCENT)
        };
        row()
            .absolute()
            .top(px(if self.panel.is_some() {
                8.
            } else if self.warning().is_some() {
                102.
            } else {
                66.
            }))
            .left(px(if self.panel.is_some() { 0. } else { sidebar }))
            .right_0()
            .justify_center()
            .child(
                row()
                    .id("toast")
                    .occlude()
                    .bg(rgb(WELL))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .shadow_lg()
                    .gap(px(12.))
                    .pl(px(16.))
                    .pr(px(6.))
                    .py(px(6.))
                    .child(icon(glyph, 18.).text_color(rgb(color)))
                    .child(
                        div()
                            .max_w(px(if toast.file.is_some() { 338. } else { 430. }))
                            .line_clamp(3)
                            .child(toast.message.clone()),
                    )
                    .when_some(toast.file.clone(), |r, path| {
                        #[cfg(windows)]
                        let r = {
                            let file = path.clone();
                            r.child(
                                action(clip_id("copy-output", &path), "Copy file", false)
                                    .h(px(30.))
                                    .child("Copy file")
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.copy_file(file.clone(), cx)
                                    })),
                            )
                        };
                        r.child(
                            action(clip_id("show-output", &path), "Show in folder", false)
                                .h(px(30.))
                                .child("Show in folder")
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.open_folder(Some(path.clone()), cx)
                                })),
                        )
                    })
                    .child(
                        small("dismiss", "Dismiss", Icon::Close).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.toast = None;
                                cx.notify();
                            },
                        )),
                    ),
            )
    }

    // Register release on the permanent root. A fast click can finish before
    // GPUI has painted the drag overlay, particularly on a busy GPU.
    fn finish_drag(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && self.drag.is_some() {
            self.drag_to(event.position, cx);
            self.release(cx);
            cx.stop_propagation();
        }
    }

    // Let focused volume and replay sliders consume cursor keys first.
    // Other shortcuts run in capture so Space still controls playback.
    fn frame_keys(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.panel.is_none()
            && !mods.alt
            && !mods.platform
            && !mods.control
            && matches!(key, "left" | "right")
            && self.editor.is_some()
        {
            self.edit(
                Edit::Step {
                    forward: key == "right",
                    coarse: mods.shift,
                },
                cx,
            );
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if mods.alt || mods.platform {
            return;
        }
        let arrows = self.panel == Some(Panel::Export) && matches!(key, "up" | "down");
        if key == "tab" || arrows {
            if (key == "tab" && mods.shift) || key == "up" {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            if self.panel.is_some() && !self.panel_focus.contains_focused(window, cx) {
                window.focus(&self.panel_focus, cx);
                window.focus_next(cx);
            }
        } else if key == "escape" {
            if self.panel.is_some() {
                self.change_panel(None, window, cx);
            } else {
                self.toast = None;
                window.focus(&self.focus, cx);
                cx.notify();
            }
        } else if let Some(panel) = self.panel {
            match (key, panel) {
                ("f5", Panel::Library) => self.scan(cx),
                ("f5", Panel::Windows) => self.send(Command::Refresh, cx),
                ("o", Panel::Library) if mods.control => self.open_folder(None, cx),
                _ => return,
            }
        } else if mods.control {
            if event.is_held {
                return;
            }
            match key {
                "," => self.change_panel(Some(Panel::Recorder), window, cx),
                "l" => self.change_panel(Some(Panel::Library), window, cx),
                "o" => self.open_folder(None, cx),
                "e" => self.export(mods.shift, cx),
                "z" if mods.shift => self.edit(Edit::Redo, cx),
                "z" => self.edit(Edit::Undo, cx),
                "y" => self.edit(Edit::Redo, cx),
                _ => return,
            }
        } else {
            if event.is_held {
                if key == "space" {
                    window.prevent_default();
                    cx.stop_propagation();
                }
                return;
            }
            match key {
                "f1" => self.change_panel(Some(Panel::Shortcuts), window, cx),
                "f5" => self.scan(cx),
                "space" => self.edit(Edit::Play, cx),
                "i" => self.edit(Edit::Mark(Marker::In), cx),
                "o" => self.edit(Edit::Mark(Marker::Out), cx),
                "home" => self.edit(Edit::Start, cx),
                "end" => self.edit(Edit::End, cx),
                "l" => self.edit(Edit::Loop, cx),
                "r" => self.edit(Edit::Reset, cx),
                "m" => self.edit(Edit::Mute, cx),
                _ => return,
            }
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let sidebar = if self.editor.is_some() && width >= 948. {
            (width * 0.235).clamp(265., 318.)
        } else {
            0.
        };
        let compact = width - sidebar < 766. || viewport.height < px(640.);
        if self.sidebar_visible != (sidebar > 0.) {
            self.sidebar_visible = sidebar > 0.;
            self.request_previews(cx);
        }
        let mut content = column().size_full().child(self.header(sidebar, width, cx));
        if let Some(message) = self.warning()
            && (self.library_error.is_none() || self.editor.is_some())
        {
            content = content.child(self.banner(message, cx));
        }
        content = match &self.editor {
            Some(editor) => content.child(self.clips_view(editor, sidebar, compact, cx)),
            None => content.child(self.empty(compact, cx)),
        };
        column()
            .id("reclip")
            .role(Role::Application)
            .aria_label("Reclip")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .font_family(if cfg!(windows) {
                "Segoe UI"
            } else {
                "Liberation Sans"
            })
            .text_size(px(13.))
            .line_height(px(19.))
            .text_color(rgb(TEXT))
            .bg(rgb(CANVAS))
            .capture_key_down(cx.listener(Self::keyboard))
            .on_key_down(cx.listener(Self::frame_keys))
            .capture_any_mouse_up(cx.listener(Self::finish_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_drag))
            .child(content)
            .when_some(self.panel, |r, panel| {
                r.child(self.panel_view(panel, viewport.height.into(), cx))
            })
            .when_some(self.toast.as_ref(), |r, toast| {
                r.child(self.notice(toast, sidebar, cx))
            })
            .when_some(self.drag.as_ref(), |r, drag| {
                r.child(
                    div()
                        .id("drag")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(drag.cursor())
                        .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                            if e.dragging() {
                                app.drag_to(e.position, cx);
                            } else {
                                app.release(cx);
                            }
                        })),
                )
            })
    }
}
