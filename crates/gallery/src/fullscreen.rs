//! Fullscreen uses the current window, decoder and edit. Only the transport
//! floats above the video. The timer sleeps until the last input + IDLE.
use std::time::{Duration, Instant};

use gpui::{
    ClickEvent, Context, Div, KeyDownEvent, MouseMoveEvent, Task, Window, div, prelude::*, px,
    relative, rgb, rgba,
};

use crate::{
    Gallery,
    editor::{Edit, Editor},
    sliders::Track,
    theme::*,
    timeline::{Timeline, precise},
};

const IDLE: Duration = Duration::from_millis(2200);

pub(super) struct Fullscreen {
    // A window that was already fullscreen should stay that way on exit.
    restore_window: bool,
    native_seen: bool,
    hovering: bool,
    last_input: Instant,
    timer: Option<Task<()>>,
}

impl Gallery {
    pub(super) fn fullscreen_button(&self, cx: &mut Context<Self>) -> Button {
        let (label, glyph) = if self.fullscreen.is_some() {
            ("Exit fullscreen (Esc)", Icon::Collapse)
        } else {
            ("Fullscreen (F)", Icon::Expand)
        };
        small("fullscreen", label, glyph)
            .on_click(cx.listener(|app, _, window, cx| app.toggle_fullscreen(window, cx)))
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.is_some() {
            return;
        }
        if let Some(editor) = &mut self.editor {
            editor.before_video_click = None;
        }
        if let Some(state) = self.fullscreen.take() {
            if self.drag.is_some() {
                self.release(cx);
            }
            if state.restore_window {
                window.toggle_fullscreen();
            }
        } else {
            if self.drag.is_some() || !self.can_watch() {
                return;
            }
            let restore_window = !window.is_fullscreen();
            self.fullscreen = Some(Fullscreen {
                restore_window,
                native_seen: false,
                hovering: false,
                last_input: Instant::now(),
                timer: None,
            });
            if restore_window {
                window.toggle_fullscreen();
            }
            self.wake_controls(cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn can_watch(&self) -> bool {
        self.editor
            .as_ref()
            .is_some_and(|e| e.info.is_some() && e.error.is_none())
    }

    // A folder rescan may remove the playing MP4. Native fullscreen changes
    // are asynchronous, so wait for the first acknowledgement before reacting
    // to an exit initiated by the window manager.
    pub(super) fn sync_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &mut self.fullscreen else {
            return;
        };
        if window.is_fullscreen() {
            state.native_seen = true;
        } else if state.native_seen {
            self.fullscreen = None;
            return;
        }
        if !self.can_watch() || self.panel.is_some() {
            if self
                .fullscreen
                .take()
                .is_some_and(|state| state.restore_window)
            {
                window.toggle_fullscreen();
            }
            window.focus(&self.focus, cx);
        }
    }

    pub(super) fn video_click(
        &mut self,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.wake_controls(cx);
        if self.panel.is_some() || self.drag.is_some() || !self.can_watch() {
            return;
        }
        match event.click_count() {
            1 => self.edit(Edit::VideoClick, cx),
            2 => {
                // Touch double-taps can arrive without a second mouse-down.
                if let Some(editor) = &mut self.editor {
                    editor.restore_video_click();
                }
                self.toggle_fullscreen(window, cx);
            }
            _ => {}
        }
    }

    // Keep editing, file mutations and settings out of the picture-only view.
    // Let the ordinary player handle transport shortcuts and focused controls.
    pub(super) fn fullscreen_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let watching = self.fullscreen.is_some();
        if !mods.control
            && !mods.shift
            && self.panel.is_none()
            && ((matches!(key, "f" | "f11") && self.editor.is_some())
                || (watching && key == "escape"))
        {
            if !event.is_held {
                self.toggle_fullscreen(window, cx);
            }
            return true;
        }
        if !watching {
            return false;
        }
        if mods.control && key == "l" && !event.is_held {
            self.toggle_fullscreen(window, cx);
            self.show_library(cx);
            return true;
        }
        self.wake_controls(cx);
        mods.control
            || !matches!(
                key,
                "space"
                    | "enter"
                    | "tab"
                    | "left"
                    | "right"
                    | "up"
                    | "down"
                    | "home"
                    | "end"
                    | "m"
                    | "l"
                    | "b"
            )
    }

    fn wake_controls(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.fullscreen else {
            return;
        };
        state.last_input = Instant::now();
        if state.timer.is_some() {
            return;
        }
        state.timer = Some(cx.spawn(async move |view, cx| {
            let mut remaining = IDLE;
            loop {
                cx.background_executor().timer(remaining).await;
                let Ok(Some(wait)) = view.update(cx, |app, cx| {
                    let state = app.fullscreen.as_mut()?;
                    let left = IDLE.saturating_sub(state.last_input.elapsed());
                    if left.is_zero() {
                        state.timer = None;
                        if !state.hovering
                            && app.drag.is_none()
                            && app.editor.as_ref().is_some_and(|e| e.playing)
                        {
                            app.platform.hide_cursor_until_mouse_moves();
                        }
                        cx.notify();
                        None
                    } else {
                        Some(left)
                    }
                }) else {
                    return;
                };
                remaining = wait;
            }
        }));
        cx.notify();
    }

    pub(super) fn fullscreen_view(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let show = !editor.playing
            || self.drag.is_some()
            || self
                .fullscreen
                .as_ref()
                .is_some_and(|s| s.timer.is_some() || s.hovering);
        column()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .bg(rgb(0))
            .on_mouse_move(cx.listener(|app, _: &MouseMoveEvent, _, cx| app.wake_controls(cx)))
            .child(self.preview(editor, cx))
            .when(show, |surface| {
                surface.child(
                    row()
                        .absolute()
                        .bottom(px(28.))
                        .left(px(24.))
                        .right(px(24.))
                        .justify_center()
                        .child(self.transport(editor, cx)),
                )
            })
    }

    fn transport(&self, editor: &Editor, cx: &mut Context<Self>) -> Button {
        let trim = editor.trim;
        let has_audio = editor.info.as_ref().is_some_and(|info| info.has_audio());
        row()
            .id("transport")
            .occlude()
            .on_hover(cx.listener(|app, over: &bool, _, cx| {
                if let Some(state) = &mut app.fullscreen {
                    state.hovering = *over;
                    if !over {
                        app.wake_controls(cx);
                    }
                }
            }))
            .w_full()
            .max_w(px(1010.))
            .h(px(54.))
            .gap(px(7.))
            .px(px(12.))
            .bg(rgba(0x151515ed))
            .border_1()
            .border_color(rgba(0xffffff29))
            .rounded(px(9.))
            .child(self.play_button(editor.playing, cx))
            .child(figures(precise(trim.position)))
            .child(seekbar(
                self.track(Track::Seek, cx),
                trim,
                &editor.bookmarks,
            ))
            .child(figures(precise(trim.duration)).text_color(rgb(0xcccccc)))
            .child(divider().mx(px(4.)))
            .when(has_audio, |r| {
                r.child(self.mute_button(cx)).child(
                    self.slider(Track::Volume, if self.muted { 0. } else { self.volume }, cx)
                        .w(px(92.))
                        .ml(px(-8.)),
                )
            })
            .child(self.loop_button(editor, cx))
            .child(self.fullscreen_button(cx))
    }
}

fn seekbar(bar: Button, trim: Timeline, bookmarks: &[u64]) -> Button {
    let pos = trim.fraction(trim.position);
    bar.flex_1()
        .min_w(px(42.))
        .px(px(10.))
        .h(px(34.))
        .aria_min_numeric_value(0.)
        .aria_max_numeric_value(trim.duration as f64 / 1000.)
        .aria_numeric_value(trim.position as f64 / 1000.)
        .child(
            div()
                .relative()
                .h(px(4.))
                .w_full()
                .bg(rgb(0x393939))
                .rounded_full()
                .child(
                    div()
                        .h_full()
                        .w(relative(pos))
                        .bg(rgb(primary()))
                        .rounded_full(),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .left(relative(pos.max(trim.fraction(trim.start))))
                        .right(relative(1. - trim.fraction(trim.end).max(pos)))
                        .bg(rgb(0x858585)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .right(relative(1. - trim.fraction(trim.start)))
                        .bg(rgba(0x10101099)),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .left(relative(trim.fraction(trim.end)))
                        .bg(rgba(0x10101099)),
                )
                .children(
                    bookmarks
                        .iter()
                        .filter(|&&ms| ms <= trim.duration)
                        .map(|&ms| {
                            div()
                                .absolute()
                                .left(relative(trim.fraction(ms)))
                                .ml(px(-1.))
                                .top(px(-3.))
                                .w(px(2.))
                                .h(px(10.))
                                .bg(rgb(GOOD))
                        }),
                )
                .child(
                    div()
                        .absolute()
                        .left(relative(pos))
                        .ml(px(-6.))
                        .top(px(-4.))
                        .size(px(12.))
                        .rounded_full()
                        .bg(rgb(PLAYHEAD)),
                ),
        )
}
