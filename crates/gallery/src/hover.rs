//! One silent, short-lived player for the visible library. Its last image
//! stays on the card until the pointer leaves, without holding the MP4 open.

use std::time::Duration;

use async_channel::Receiver;
use gpui::{Context, Task, Window, prelude::*};
use reclip_core::library::Clip;
use reclip_media::Player;

use crate::{
    Gallery,
    theme::Button,
    workers::{Picture, picture},
};

fn preview_width(list: bool, scale: f32) -> u32 {
    // List cards are 92 logical pixels wide. Round up to an even number
    // of device pixels for the decoder, including at fractional DPI.
    if list {
        ((92. * scale).ceil() as u32)
            .clamp(2, 384)
            .next_multiple_of(2)
    } else {
        384
    }
}

#[derive(Default)]
pub(super) struct Hover {
    generation: u64,
    clip: Option<Clip>,
    frame: Option<Picture>,
    player: Option<Player>,
    task: Option<Task<()>>,
    closing: Option<Receiver<()>>,
}

impl Hover {
    pub(super) fn frame(&self, clip: &Clip) -> Option<Picture> {
        self.frame
            .as_ref()
            .filter(|_| self.clip.as_ref() == Some(clip))
            .cloned()
    }

    pub(super) fn closing(&self) -> Option<Receiver<()>> {
        self.closing.as_ref().filter(|r| !r.is_closed()).cloned()
    }
}

impl Gallery {
    fn hover_allowed(&self, window: &Window) -> bool {
        window.is_visible()
            && window.is_window_active()
            && window.is_window_hovered()
            && self.editor.is_none()
            && self.panel.is_none()
            && self.exporting.is_none()
    }

    pub(super) fn track_hover(card: Button, clip: &Clip, cx: &mut Context<Self>) -> Button {
        // Windows can report a leave with no matching card exit. An actual
        // mouse move can restart the dwell after re-entering the same tile.
        let entered = clip.clone();
        let moved = clip.clone();
        card.on_hover(cx.listener(move |app, value: &bool, w, cx| {
            app.hover_clip(&entered, *value, w, cx);
        }))
        .on_mouse_move(
            cx.listener(move |app, event: &gpui::MouseMoveEvent, w, cx| {
                if !event.dragging() && app.hover.clip.is_none() {
                    app.hover_clip(&moved, true, w, cx);
                }
            }),
        )
    }

    pub(super) fn clear_outside_hover(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.hover.clip.is_some() && !self.hover_allowed(window) {
            self.stop_hover(cx);
        }
    }

    pub(super) fn stop_hover(&mut self, cx: &mut Context<Self>) {
        let hover = &mut self.hover;
        hover.generation = hover.generation.wrapping_add(1);
        hover.task = None;
        hover.clip = None;
        // Cancelling a new dwell must preserve the old decoder's release
        // signal for the following card or a pending rename/delete.
        if let Some(player) = hover.player.take() {
            hover.closing = Some(player.stop());
        }
        if let Some(frame) = hover.frame.take() {
            cx.drop_image(frame, None);
            cx.notify();
        }
    }

    fn hover_current(
        &mut self,
        generation: u64,
        row: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if generation != self.hover.generation {
            return false;
        }
        if !self.hover_allowed(window)
            || !self.library.rows.contains(&row)
            || self.clips.get(row) != self.hover.clip.as_ref()
        {
            self.stop_hover(cx);
            return false;
        }
        true
    }

    pub(super) fn hover_clip(
        &mut self,
        clip: &Clip,
        entered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.hover.clip.as_ref() == Some(clip);
        if !entered {
            // A late leave for the previous card must not cancel its successor.
            if current {
                self.stop_hover(cx);
            }
            return;
        }
        if current {
            return;
        }
        self.stop_hover(cx);
        if !self.hover_allowed(window) {
            return;
        }
        let Some(row) = self
            .library
            .rows
            .clone()
            .find(|&i| self.clips.get(i) == Some(clip))
        else {
            return;
        };
        let generation = self.hover.generation;
        self.hover.clip = Some(clip.clone());
        let closing = self.hover.closing();
        let dwell = cx.background_executor().timer(Duration::from_millis(375));
        self.hover.task = Some(cx.spawn_in(window, async move |view, cx| {
            dwell.await;
            if let Some(released) = closing {
                while released.recv().await.is_ok() {}
            }
            let Ok(Some(updates)) = view.update_in(cx, |app, window, cx| {
                if !app.hover_current(generation, row, window, cx) {
                    return None;
                }
                app.hover.closing = None;
                let width = preview_width(app.browse.list, window.scale_factor());
                let player = Player::open_hover(app.hover.clip.as_ref()?.path.clone(), width);
                let updates = player.notifications();
                app.hover.player = Some(player);
                Some(updates)
            }) else {
                return;
            };
            loop {
                let finished = updates.recv().await.is_err();
                let active = view.update_in(cx, |app, window, cx| {
                    if !app.hover_current(generation, row, window, cx) {
                        return false;
                    }
                    let Some(player) = &app.hover.player else {
                        return false;
                    };
                    if let Some(frame) = player.poll().frame.and_then(picture) {
                        if let Some(old) = app.hover.frame.replace(frame) {
                            cx.drop_image(old, Some(window));
                        }
                        cx.notify();
                    }
                    if finished {
                        app.hover.player = None;
                    }
                    !finished
                });
                if !matches!(active, Ok(true)) {
                    return;
                }
            }
        }));
    }
}

#[test]
fn list_frames_match_physical_width_and_stay_within_the_tile_limit() {
    assert_eq!(preview_width(true, 1.), 92);
    assert_eq!(preview_width(true, 1.25), 116);
    assert_eq!(preview_width(true, 2.), 184);
    assert_eq!(preview_width(true, 6.), 384);
    assert_eq!(preview_width(false, 1.), 384);
}
