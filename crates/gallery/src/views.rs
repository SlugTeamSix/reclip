use gpui::{
    Context, CursorStyle, Div, FontWeight, KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Role, Window, div, img, prelude::*, px, relative, rgb, rgba,
};
use reclip_core::{Command, State, library::Clip};

use crate::{
    Gallery, Panel, Toast,
    editor::{Edit, Editor},
    theme::*,
    timeline::{Marker, clock, precise},
};

impl Gallery {
    pub fn status(&self) -> (u32, String) {
        let snapshot = &self.snapshot;
        let seconds = snapshot.settings.buffer_seconds;
        if !self.connected {
            return (MUTED, "Connecting…".into());
        }
        match &snapshot.state {
            State::Paused => (ALERT, "Paused".into()),
            State::Suspended { game } => (ALERT, format!("Game minimized · {game}")),
            State::Idle if snapshot.settings.auto => (ACCENT, "Waiting for a game".into()),
            State::Idle => (MUTED, "Choose a window".into()),
            State::Error { .. } => (ALERT, "Recorder needs attention".into()),
            State::Starting { game } => (ACCENT, format!("Starting {game}")),
            State::Recording { game, .. } => {
                let buffered = (snapshot.buffered_ms / 1000).min(u64::from(seconds));
                let time = if buffered < u64::from(seconds) {
                    format!("{buffered}/{seconds}s")
                } else {
                    format!("{seconds}s")
                };
                (GOOD, format!("{time}  ·  {game}"))
            }
        }
    }

    fn show_f8(&self) -> bool {
        self.snapshot.hotkey_registered
            || !matches!(
                self.snapshot.state,
                State::Starting { .. } | State::Recording { .. }
            )
    }

    pub fn warning(&self) -> Option<&str> {
        if let State::Error { message } = &self.snapshot.state {
            Some(message)
        } else if let Some(warning) = self.snapshot.warning.as_deref() {
            Some(warning)
        } else if self.connected && !self.show_f8() {
            Some("F8 is unavailable. Use Save replay here or from the tray.")
        } else {
            None
        }
    }

    fn header(&self, narrow: bool, cx: &mut Context<Self>) -> Div {
        let (color, status) = self.status();
        let can_export = self.exporting.is_none()
            && self
                .editor
                .as_ref()
                .is_some_and(|editor| editor.info.is_some());
        let export_text = self.exporting.map_or_else(
            || "Export MP4".to_owned(),
            |pct| format!("Exporting {pct}%"),
        );
        row()
            .h(px(if narrow { 60. } else { 72. }))
            .gap(px(if narrow { 4. } else { 9. }))
            .flex_shrink_0()
            .child(
                control("library", "Browse recent clips")
                    .gap(px(10.))
                    .h(px(42.))
                    .rounded(px(13.))
                    .pr(px(8.))
                    .pl(px(4.))
                    .ml(px(-4.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(
                        row()
                            .size(px(34.))
                            .justify_center()
                            .rounded(px(11.))
                            .bg(gradient(145., 0x9e71ffff, 0x6e39e9ff))
                            .text_color(rgb(0xffffff))
                            .child(icon(Icon::Logo, 21.)),
                    )
                    .child(title(if narrow { "Clips" } else { "Recent clips" }).text_size(px(21.)))
                    .child(icon(Icon::Down, 15.).text_color(rgb(MUTED)))
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.change_panel(Some(Panel::Library), window, cx)
                    })),
            )
            .child(
                small("folder", "Open clips folder (Ctrl+O)", Icon::Folder)
                    .on_click(cx.listener(|app, _, _, cx| app.open_folder(None, cx))),
            )
            .child(spacer())
            .child(
                control("status", status.clone())
                    .h(px(34.))
                    .px(px(10.))
                    .max_w(px(if narrow { 162. } else { 248. }))
                    .text_size(px(12.))
                    .bg(rgba(0xffffff0b))
                    .text_color(rgb(MUTED))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .tooltip(hint(format!("{status} · Recording settings")))
                    .child(dot(color))
                    .child(div().min_w(px(0.)).truncate().child(status))
                    .on_click(cx.listener(|app, _, window, cx| {
                        let panel = if matches!(app.snapshot.state, State::Idle)
                            && !app.snapshot.settings.auto
                        {
                            Panel::Windows
                        } else {
                            Panel::Recorder
                        };
                        app.change_panel(Some(panel), window, cx)
                    })),
            )
            .child(
                action(
                    "save",
                    "Save replay",
                    self.editor.is_none() && self.can_save(),
                )
                .px(px(13.))
                .when(!self.can_save(), |b| {
                    b.opacity(0.48).tab_stop(false).cursor(CursorStyle::Arrow)
                })
                .when(self.can_save(), |b| {
                    b.on_click(cx.listener(|app, _, _, cx| app.send(Command::Save, cx)))
                })
                .tooltip(hint(format!(
                    "Save the last {} seconds to your clips folder",
                    self.snapshot.settings.buffer_seconds
                )))
                .child(icon(Icon::Save, 16.))
                .child(if self.snapshot.saving {
                    "Saving…"
                } else if narrow {
                    "Save"
                } else {
                    "Save replay"
                })
                .when(self.show_f8(), |b| {
                    b.child(
                        div()
                            .px(px(5.))
                            .rounded(px(5.))
                            .text_size(px(11.))
                            .bg(rgba(0xffffff1e))
                            .child("F8"),
                    )
                }),
            )
            .child(
                small("settings", "Recording settings (Ctrl+,)", Icon::Settings).on_click(
                    cx.listener(|app, _, window, cx| {
                        app.change_panel(Some(Panel::Recorder), window, cx)
                    }),
                ),
            )
            .when(self.editor.is_some() || self.exporting.is_some(), |r| {
                r.child(
                    action("export", "Export MP4", true)
                        .h(px(38.))
                        .px(px(17.))
                        .child(icon(Icon::Download, 16.))
                        .child(export_text)
                        .tooltip(hint("Export a separate MP4 in your clips folder (Ctrl+E)"))
                        .when(!can_export, |b| {
                            b.opacity(0.65).cursor(CursorStyle::Arrow).tab_stop(false)
                        })
                        .when(can_export, |b| {
                            b.on_click(cx.listener(|app, _, _, cx| app.export(cx)))
                        }),
                )
            })
    }

    fn preview(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let timeline = editor.trim;
        let path = editor.clip.path.clone();
        let (caption, stamp) = caption(&editor.clip.name);
        let metadata = editor.info.as_ref().map(|i| {
            format!(
                "{}{} × {}   ·   {:.0} fps{}",
                stamp.map_or_else(String::new, |s| format!("{s}   ·   ")),
                i.width,
                i.height,
                i.fps,
                if i.has_audio { "" } else { "   ·   No audio" }
            )
        });
        let mut screen = div()
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .rounded(px(20.))
            .overflow_hidden()
            .bg(rgb(0x0a0910));
        if editor.error.is_some() {
            screen = screen.child(
                column()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .px(px(32.))
                    .pb(px(20.))
                    .text_center()
                    .child(icon(Icon::Alert, 30.).text_color(rgb(ALERT)))
                    .child(title("Preview unavailable"))
                    .child(muted(
                        "This file may be damaged or use an unsupported video format.",
                    )),
            );
        } else if let Some(image) = &editor.frame {
            screen = screen.child(
                img(image.clone())
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .rounded(px(20.)),
            );
        } else {
            screen = screen.child(
                column()
                    .size_full()
                    .justify_center()
                    .items_center()
                    .gap(px(12.))
                    .text_color(rgb(MUTED))
                    .p(px(35.))
                    .text_center()
                    .child(icon(Icon::Film, 32.))
                    .child("Opening clip…"),
            );
        }
        if !editor.playing {
            screen = screen.child(
                row()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .items_end()
                    .rounded_b(px(20.))
                    .bg(gradient(180., 0x0a071500, 0x090612ee))
                    .pt(px(45.))
                    .pb(px(17.))
                    .px(px(19.))
                    .child(
                        column()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(4.))
                            .mr(px(150.))
                            .child(
                                title(caption.to_owned())
                                    .text_size(px(17.))
                                    .truncate()
                                    .text_color(rgb(0xffffff)),
                            )
                            .when_some(metadata, |c, text| {
                                c.child(
                                    muted(text)
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(rgb(0xe0ddec)),
                                )
                            }),
                    ),
            );
        }
        screen
            .when(editor.error.is_none(), |s| {
                s.child(
                    div()
                        .id("toggle-preview")
                        .absolute()
                        .inset_0()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Play, cx))),
                )
            })
            .child(
                small("reveal", "Show clip in folder", Icon::Reveal)
                    .absolute()
                    .right(px(14.))
                    .top(px(14.))
                    .bg(rgba(0x110f1acc))
                    .text_color(rgb(TEXT))
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.open_folder(Some(path.clone()), cx)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .right(px(16.))
                    .bottom(px(16.))
                    .rounded_full()
                    .bg(rgba(0x0c091cc4))
                    .px(px(11.))
                    .py(px(5.))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!(
                        "{} / {}",
                        precise(timeline.position),
                        clock(timeline.duration)
                    )),
            )
    }

    fn card(&self, clip: &Clip, cx: &mut Context<Self>) -> Button {
        let path = clip.path.clone();
        let image = self.previews.card(clip);
        let (caption, stamp) = caption(&clip.name);
        let duration = image.as_ref().map(|(_, d)| *d);
        column()
            .id(clip_id("recent", &path))
            .tab_index(0)
            .role(Role::Button)
            .aria_label(clip.name.clone())
            .relative()
            .flex_1()
            .min_h(px(0.))
            .rounded(px(19.))
            .overflow_hidden()
            .bg(rgb(PANEL))
            .cursor_pointer()
            .items_center()
            .justify_center()
            .text_color(rgb(MUTED))
            .child(icon(Icon::Film, 28.))
            .when_some(image, |c, (frame, _)| {
                c.child(
                    img(frame)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(px(19.))
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                row()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .gap(px(10.))
                    .px(px(15.))
                    .pb(px(14.))
                    .pt(px(38.))
                    .text_color(rgb(0xffffff))
                    .bg(gradient(180., 0x0a071500, 0x090612ee))
                    .rounded_b(px(19.))
                    .child(
                        column()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(title(caption.to_owned()).text_size(px(14.)).truncate())
                            .when_some(stamp, |c, time| {
                                c.child(
                                    muted(time)
                                        .truncate()
                                        .text_size(px(11.))
                                        .text_color(rgb(0xe0ddec)),
                                )
                            }),
                    )
                    .when_some(duration, |label, d| {
                        label.child(
                            div()
                                .text_size(px(12.))
                                .rounded_full()
                                .px(px(9.))
                                .py(px(4.))
                                .bg(rgba(0x0a071699))
                                .child(clock(d)),
                        )
                    }),
            )
            .child(
                div()
                    .id("highlight")
                    .absolute()
                    .inset_0()
                    .rounded(px(19.))
                    .hover(|s| s.bg(rgba(0xffffff14))),
            )
            .focus_visible(|s| s.border_2().border_color(rgb(ACCENT)))
            .tooltip(hint(clip.name.clone()))
            .on_click(cx.listener(move |app, _, window, cx| {
                app.select_path(&path, cx);
                window.focus(&app.focus, cx);
            }))
    }

    fn clips_view(&self, editor: &Editor, compact: bool, cx: &mut Context<Self>) -> Div {
        let rail = column()
            .w(relative(0.32))
            .h_full()
            .gap(px(12.))
            .min_h(px(0.))
            .children(self.recent().map(|clip| self.card(clip, cx)))
            .when(self.clips.len() < 3, |r| {
                r.child(self.quick_recorder(compact, cx))
            });
        column()
            .flex_1()
            .min_h(px(0.))
            .gap(px(12.))
            .child(
                row()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(12.))
                    .child(self.preview(editor, cx))
                    .child(rail),
            )
            .child(self.trimmer(editor, compact, cx))
    }

    fn empty(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let paused = matches!(self.snapshot.state, State::Paused);
        let busy = self.scanning || !self.connected;
        let heading = if busy {
            "Opening your clips…"
        } else if paused {
            "Recording paused"
        } else if matches!(self.snapshot.state, State::Suspended { .. }) {
            "Game minimized"
        } else if self.can_save() {
            "Your replay is ready"
        } else {
            "Ready for your first clip"
        };
        let trigger = if self.show_f8() {
            "press F8"
        } else {
            "choose Save replay"
        };
        let action_text = if self.can_save() {
            "Save replay"
        } else if paused {
            "Resume recording"
        } else {
            "Choose a window"
        };
        let explanation = if paused {
            "Resume to start buffering games again.".into()
        } else if let State::Suspended { game } = &self.snapshot.state {
            format!("Restore {game} to resume buffering.")
        } else if self.can_save() {
            format!(
                "During a game, {trigger} to keep the last {} seconds.",
                self.snapshot.settings.buffer_seconds
            )
        } else if self.snapshot.settings.auto {
            format!("Open a known game, then {trigger} to save a replay.")
        } else {
            format!("Choose the game window to capture, then {trigger} to save a replay.")
        };
        row()
            .flex_1()
            .min_h(px(0.))
            .gap(px(12.))
            .child(
                column()
                    .flex_1()
                    .h_full()
                    .rounded(px(22.))
                    .p(px(28.))
                    .items_center()
                    .justify_center()
                    .bg(gradient(148., 0x302747ff, 0x201d2aff))
                    .border_1()
                    .border_color(rgba(0xc7aaff13))
                    .child(
                        row()
                            .size(px(84.))
                            .justify_center()
                            .rounded(px(27.))
                            .bg(rgba(0xb69bff18))
                            .border_1()
                            .border_color(rgba(0xb69bff25))
                            .text_color(rgb(ACCENT))
                            .child(icon(Icon::Logo, 43.).text_color(rgb(ACCENT))),
                    )
                    .child(
                        title(heading)
                            .mt(px(24.))
                            .text_size(px(25.))
                            .line_height(px(32.))
                            .text_center(),
                    )
                    .when(!busy, |c| {
                        c.child(
                            muted(explanation)
                                .mt(px(10.))
                                .text_size(px(14.))
                                .line_height(px(21.))
                                .max_w(px(350.))
                                .text_center(),
                        )
                        .child(
                            row()
                                .mt(px(24.))
                                .gap(px(9.))
                                .child(
                                    action("first-clip", action_text, true)
                                        .h(px(39.))
                                        .child(icon(
                                            if self.can_save() {
                                                Icon::Save
                                            } else if paused {
                                                Icon::Play
                                            } else {
                                                Icon::Window
                                            },
                                            17.,
                                        ))
                                        .child(action_text)
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            if app.can_save() {
                                                app.send(Command::Save, cx);
                                            } else if matches!(app.snapshot.state, State::Paused) {
                                                app.send(Command::Resume, cx);
                                            } else {
                                                app.change_panel(Some(Panel::Windows), window, cx);
                                            }
                                        })),
                                )
                                .child(
                                    action("manage", "Known games", false)
                                        .h(px(39.))
                                        .child("Known games")
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.change_panel(Some(Panel::Games), window, cx)
                                        })),
                                ),
                        )
                    }),
            )
            .child(
                column()
                    .w(relative(0.35))
                    .min_w(px(284.))
                    .h_full()
                    .child(self.quick_recorder(compact, cx)),
            )
    }

    fn banner(&self, message: &str, cx: &mut Context<Self>) -> Button {
        control("warning", message.to_owned())
            .h(px(38.))
            .mb(px(12.))
            .gap(px(10.))
            .px(px(15.))
            .justify_start()
            .rounded(px(12.))
            .bg(rgb(0x423429))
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
            .on_click(
                cx.listener(|app, _, window, cx| {
                    app.change_panel(Some(Panel::Recorder), window, cx)
                }),
            )
    }

    fn notice(&self, toast: &Toast, cx: &mut Context<Self>) -> Div {
        let (glyph, color) = if toast.error {
            (Icon::Alert, ALERT)
        } else if toast.file.is_some() {
            (Icon::Check, GOOD)
        } else {
            (Icon::Info, ACCENT)
        };
        row()
            .absolute()
            .bottom(px(26.))
            .left_0()
            .right_0()
            .justify_center()
            .child(
                row()
                    .id("toast")
                    .occlude()
                    .bg(rgb(WELL))
                    .rounded(px(16.))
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
            self.drag_to(event.position.x.into(), cx);
            self.release(cx);
            cx.stop_propagation();
        }
    }

    fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if mods.alt || mods.platform {
            return;
        }
        if key == "tab" {
            if mods.shift {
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
                "o" => self.open_folder(None, cx),
                "e" => self.export(cx),
                _ => return,
            }
        } else {
            if event.is_held && !matches!(key, "left" | "right") {
                if key == "space" {
                    window.prevent_default();
                    cx.stop_propagation();
                }
                return;
            }
            match key {
                "f5" => self.scan(cx),
                "space" => self.edit(Edit::Play, cx),
                "left" | "right" => self.edit(
                    Edit::Step {
                        forward: key == "right",
                        coarse: mods.shift,
                    },
                    cx,
                ),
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
        let narrow = viewport.width < px(945.);
        let compact = narrow || viewport.height < px(650.);
        let padding = if compact { 14. } else { 20. };
        let mut content = column()
            .size_full()
            .px(px(padding))
            .pb(px(padding))
            .child(self.header(compact, cx));
        if let Some(message) = self.warning() {
            content = content.child(self.banner(message, cx));
        }
        content = match &self.editor {
            Some(editor) => content.child(self.clips_view(editor, compact, cx)),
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
            .bg(gradient(123., 0x272338ff, 0x17161eff))
            .capture_key_down(cx.listener(Self::keyboard))
            .capture_any_mouse_up(cx.listener(Self::finish_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_drag))
            .child(content)
            .when_some(self.panel, |r, panel| {
                r.child(self.panel_view(panel, viewport.height.into(), cx))
            })
            .when_some(self.toast.as_ref(), |r, toast| {
                r.child(self.notice(toast, cx))
            })
            .when(self.drag.is_some(), |r| {
                r.child(
                    div()
                        .id("drag")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                            if e.dragging() {
                                app.drag_to(e.position.x.into(), cx);
                            } else {
                                app.release(cx);
                            }
                        })),
                )
            })
    }
}

/// Reclip filenames begin with local recording time. Preserve arbitrary MP4
/// names exactly, including names whose first characters are multibyte UTF-8.
fn caption(name: &str) -> (&str, Option<String>) {
    let Some((prefix, game)) = name.split_at_checked(20) else {
        return (name, None);
    };
    let valid = prefix.bytes().enumerate().all(|(i, byte)| match i {
        4 | 7 | 13 | 16 => byte == b'-',
        10 | 19 => byte == b' ',
        _ => byte.is_ascii_digit(),
    });
    if !valid || game.is_empty() {
        return (name, None);
    }
    let time = prefix[11..19].replace('-', ":");
    (game, Some(format!("{time} · {}", &prefix[..10])))
}

#[cfg(test)]
mod tests {
    use super::caption;

    #[test]
    fn captions_recognize_recordings_and_keep_imported_names() {
        assert_eq!(
            caption("2026-12-29 19-08-33 Rocket League (1)"),
            ("Rocket League (1)", Some("19:08:33 · 2026-12-29".into()))
        );
        for name in [
            "🎮🎲漢字☀️遊戲.mp4",
            "Any old game name with spaces",
            "test",
        ] {
            assert_eq!(caption(name), (name, None));
        }
    }
}
