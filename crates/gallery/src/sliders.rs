use std::{cell::Cell, rc::Rc};

use gpui::{
    Bounds, Context, MouseButton, MouseDownEvent, Pixels, Role, canvas, div, prelude::*, px,
    relative, rgb,
};
use reclip_core::{Command, MAX_SECONDS, MIN_SECONDS};

use crate::{
    Gallery,
    theme::*,
    timeline::{Marker, buffer_seconds},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Trim,
    Volume,
    Buffer,
}

#[derive(Clone, Copy)]
pub struct Drag {
    pub track: Track,
    marker: Marker,
    origin: f32,
    width: f32,
}

impl Gallery {
    pub fn track(&self, track: Track, cx: &mut Context<Self>) -> Button {
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let record = bounds.clone();
        let (id, label) = match track {
            Track::Trim => (
                "timeline",
                "Drag to seek, drag the handles to trim. I sets the start and O sets the end.",
            ),
            Track::Volume => ("volume", "Preview volume"),
            Track::Buffer => ("buffer", "Replay length in seconds"),
        };
        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .cursor_pointer()
            .tab_index(0)
            .role(Role::Slider)
            .aria_label(label)
            .focus_visible(|s| s.rounded(px(10.)).border_1().border_color(rgb(ACCENT)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                    let area = bounds.get();
                    let mut origin = f32::from(area.origin.x) + 10.;
                    let width = (f32::from(area.size.width) - 20.).max(1.);
                    let x = f32::from(event.position.x);
                    let mut marker = Marker::Head;
                    if track == Track::Trim {
                        app.pause_playback();
                        let Some(e) = &app.editor else { return };
                        marker = e.trim.hit(x - origin, width);
                        // Preserve the grab offset on either handle. A simple click
                        // on a handle must not edit the clip.
                        if marker != Marker::Head {
                            let ms = if marker == Marker::In {
                                e.trim.start
                            } else {
                                e.trim.end
                            };
                            origin = x - width * e.trim.fraction(ms);
                        }
                    }
                    app.drag = Some(Drag {
                        track,
                        origin,
                        width,
                        marker,
                    });
                    app.drag_to(x, cx);
                    cx.stop_propagation();
                }),
            )
            .child(
                canvas(move |bounds, _, _| record.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
    }

    pub fn slider(&self, track: Track, value: f32, cx: &mut Context<Self>) -> Button {
        let large = track == Track::Buffer;
        let radius = if large { 8. } else { 5. };
        let bar = if large { 6. } else { 4. };
        let min = if large { MIN_SECONDS as f64 } else { 0. };
        let max = if large { MAX_SECONDS as f64 } else { 100. };
        self.track(track, cx)
            .h(px(26.))
            .px(px(10.))
            .aria_min_numeric_value(min)
            .aria_max_numeric_value(max)
            .aria_numeric_value(min + value as f64 * (max - min))
            .on_key_down(cx.listener(move |app, event: &gpui::KeyDownEvent, _, cx| {
                let step: i32 = match event.keystroke.key.as_str() {
                    "left" | "down" => -1,
                    "right" | "up" => 1,
                    _ => return,
                };
                if large {
                    let value = (app.snapshot.settings.buffer_seconds as i32 + step)
                        .clamp(MIN_SECONDS as i32, MAX_SECONDS as i32);
                    app.send(Command::SetBuffer(value as u32), cx);
                } else {
                    app.set_volume(app.volume + 0.05 * step as f32);
                }
                cx.notify();
                cx.stop_propagation();
            }))
            .child(
                div()
                    .relative()
                    .h(px(bar))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(BORDER))
                    .child(
                        div()
                            .rounded_full()
                            .h_full()
                            .w(relative(value))
                            .bg(rgb(ACCENT)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(relative(value))
                            .ml(px(-radius))
                            .top(px(bar / 2. - radius))
                            .size(px(radius * 2.))
                            .rounded_full()
                            .bg(rgb(TEXT))
                            .shadow_sm(),
                    ),
            )
    }

    pub fn drag_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        let fraction = ((x - drag.origin) / drag.width).clamp(0., 1.);
        match drag.track {
            Track::Trim => {
                if let Some(editor) = &mut self.editor {
                    editor.move_marker(drag.marker, editor.trim.time_at(fraction));
                }
            }
            Track::Volume => self.set_volume(fraction),
            Track::Buffer => self.buffer_preview = Some(buffer_seconds(fraction)),
        }
        cx.notify();
    }

    pub fn release(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        if let Some(value) = self.buffer_preview.take()
            && value != self.snapshot.settings.buffer_seconds
        {
            self.send(Command::SetBuffer(value), cx);
        }
        cx.notify();
    }
}
