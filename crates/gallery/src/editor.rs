use gpui::{Context, Div, ObjectFit, Task, div, img, prelude::*, px, relative, rgb, rgba};
use reclip_core::library::Clip;
use reclip_media::{Info, Player, Quality};

use crate::{
    Gallery,
    sliders::{RULER_HEIGHT, Track},
    theme::*,
    timeline::{Marker, Timeline, file_size, precise, tick_label, tick_step},
    workers::{CELLS, Picture, picture},
};

pub struct Editor {
    pub clip: Clip,
    pub frame: Option<Picture>,
    pub info: Option<Info>,
    pub error: Option<String>,
    pub trim: Timeline,
    pub playing: bool,
    looping: bool,
    pending_seek: Option<u64>,
    player: Player,
    _watch: Task<()>,
}

impl Editor {
    pub fn open(clip: Clip, volume: f32, muted: bool, cx: &mut Context<Gallery>) -> Self {
        let player = Player::open(clip.path.clone(), 1280);
        player.set_volume(volume);
        player.set_muted(muted);
        let updates = player.notifications();
        let watch = cx.spawn(async move |view, cx| {
            while updates.recv().await.is_ok() {
                if view.update(cx, |app, cx| app.read_player(cx)).is_err() {
                    return;
                }
            }
            // Also surface an error if the backend couldn't start its worker.
            let _ = view.update(cx, |app, cx| app.read_player(cx));
        });
        Self {
            clip,
            frame: None,
            info: None,
            error: None,
            trim: Timeline::default(),
            playing: false,
            looping: false,
            pending_seek: None,
            player,
            _watch: watch,
        }
    }

    fn set_playing(&mut self, playing: bool) {
        if playing {
            self.pending_seek = None;
            // Play after editing the end should preview the whole selection.
            if self.trim.restart_on_play() {
                self.trim.position = self.trim.start;
                self.player.seek(self.trim.start);
            }
        }
        self.playing = playing;
        self.player.set_playing(playing);
    }

    fn sync_range(&self) {
        self.player
            .set_range(self.trim.start, self.trim.end, self.looping);
    }

    pub fn move_marker(&mut self, marker: Marker, ms: u64) {
        self.trim.apply(marker, ms);
        if marker != Marker::Head {
            self.sync_range();
        }
        self.seek();
    }

    fn seek(&mut self) {
        self.pending_seek = Some(self.trim.position);
        self.player.seek(self.trim.position);
    }
}

#[derive(Clone, Copy)]
pub enum Edit {
    Play,
    Step { forward: bool, coarse: bool },
    Mark(Marker),
    Start,
    End,
    Loop,
    Reset,
    Mute,
}

impl Gallery {
    fn read_player(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let update = editor.player.poll();
        if let Some(image) = update.frame.and_then(picture)
            && let Some(old) = editor.frame.replace(image)
        {
            cx.drop_image(old, None);
        }
        let loaded = update.info.is_some() && editor.info.is_none();
        if let Some(info) = update.info
            && loaded
        {
            editor.trim = Timeline::new(info.duration_ms, info.fps);
            editor.info = Some(info);
        }
        editor.error = update.error;
        // Keep the requested position while stale frames arrive mid-scrub.
        if editor.pending_seek == Some(update.position_ms) || editor.error.is_some() {
            editor.pending_seek = None;
        }
        if editor.pending_seek.is_none()
            && !matches!(
                &self.drag,
                Some(crate::sliders::Drag::Slider {
                    track: Track::Trim,
                    ..
                })
            )
        {
            editor.playing = update.playing;
            editor.trim.position = update.position_ms.min(editor.trim.duration);
        }
        if loaded {
            self.request_previews(cx);
        }
        cx.notify();
    }

    pub fn pause_playback(&mut self) {
        if let Some(editor) = &mut self.editor
            && editor.playing
        {
            editor.set_playing(false);
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0., 1.);
        self.muted = self.volume == 0.;
        if let Some(editor) = &self.editor {
            editor.player.set_volume(self.volume);
            editor.player.set_muted(self.muted);
        }
    }

    pub fn edit(&mut self, action: Edit, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.info.is_none() || editor.error.is_some() {
            return;
        }
        match action {
            Edit::Play => editor.set_playing(!editor.playing),
            Edit::Loop => {
                editor.looping = !editor.looping;
                editor.sync_range();
            }
            Edit::Mute => {
                if self.volume == 0. {
                    self.set_volume(1.);
                } else {
                    self.muted = !self.muted;
                    editor.player.set_muted(self.muted);
                }
            }
            Edit::Step { forward, coarse } => {
                editor.set_playing(false);
                editor.trim.step(forward, coarse);
                editor.seek();
            }
            Edit::Mark(marker) => {
                editor.set_playing(false);
                editor.move_marker(marker, editor.trim.position);
            }
            Edit::Start | Edit::End => {
                editor.set_playing(false);
                let ms = if matches!(action, Edit::Start) {
                    editor.trim.start
                } else {
                    editor.trim.end
                };
                editor.move_marker(Marker::Head, ms);
            }
            Edit::Reset => {
                editor.set_playing(false);
                editor.trim.reset();
                editor.sync_range();
                editor.seek();
            }
        }
        cx.notify();
    }

    pub fn trimmer(&self, editor: &Editor, compact: bool, cx: &mut Context<Self>) -> Div {
        let path = editor.clip.path.clone();
        let reveal = small("reveal", "Show clip in folder", Icon::Reveal)
            .on_click(cx.listener(move |app, _, _, cx| app.open_folder(Some(path.clone()), cx)));
        if editor.error.is_some() {
            return row()
                .justify_center()
                .h(px(66.))
                .flex_shrink_0()
                .bg(rgb(PANEL))
                .gap(px(10.))
                .child(reveal)
                .child(
                    action("retry-preview", "Retry preview", false)
                        .child(icon(Icon::Refresh, 15.))
                        .child("Try again")
                        .on_click(cx.listener(|app, _, _, cx| app.scan(cx))),
                )
                .child(
                    action("choose-another", "Choose another clip", true)
                        .child("Choose another clip")
                        .on_click(cx.listener(|app, _, window, cx| {
                            app.change_panel(Some(crate::Panel::Library), window, cx)
                        })),
                );
        }
        let Some(info) = &editor.info else {
            return row()
                .justify_center()
                .h(px(66.))
                .flex_shrink_0()
                .bg(rgb(PANEL))
                .child(muted("Reading video…"));
        };
        let trim = editor.trim;
        let bytes = self.quality.estimate_bytes(info, trim.start, trim.end);
        let step = |forward: bool, cx: &mut Context<Self>| {
            let (id, label, glyph) = if forward {
                ("next", "Next frame (→)", Icon::Next)
            } else {
                ("previous", "Previous frame (←)", Icon::Previous)
            };
            small(id, label, glyph).on_click(cx.listener(move |app, _, _, cx| {
                app.edit(
                    Edit::Step {
                        forward,
                        coarse: false,
                    },
                    cx,
                )
            }))
        };
        let controls = row()
            .h(px(if compact { 42. } else { 50. }))
            .px(px(6.))
            .gap(px(8.))
            .child(
                row()
                    .flex_1()
                    .gap(px(8.))
                    .child(mono(precise(trim.position)).text_size(px(13.)))
                    .child(mono("/").text_color(rgb(GUIDES)))
                    .child(
                        mono(precise(trim.duration))
                            .text_color(rgb(MUTED))
                            .text_size(px(13.)),
                    ),
            )
            .child(step(false, cx))
            .child(
                control("play", "Play or pause selection")
                    .size(px(34.))
                    .hover(|s| s.bg(rgb(TINT)))
                    .tooltip(hint("Play or pause (Space)"))
                    .child(icon(
                        if editor.playing {
                            Icon::Pause
                        } else {
                            Icon::Play
                        },
                        20.,
                    ))
                    .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Play, cx))),
            )
            .child(step(true, cx))
            .child(
                row()
                    .flex_1()
                    .justify_end()
                    .gap(px(5.))
                    .when(info.has_audio, |r| {
                        r.child(
                            small(
                                "mute",
                                if self.muted {
                                    "Unmute preview (M)"
                                } else {
                                    "Mute preview (M)"
                                },
                                if self.muted { Icon::Mute } else { Icon::Volume },
                            )
                            .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Mute, cx))),
                        )
                        .child(
                            self.slider(
                                Track::Volume,
                                if self.muted { 0. } else { self.volume },
                                cx,
                            )
                            .w(px(if compact { 70. } else { 92. }))
                            .ml(px(-6.))
                            .mr(px(4.)),
                        )
                    })
                    .child(
                        small("loop", "Loop selection (L)", Icon::Loop)
                            .when(editor.looping, |b| b.bg(rgb(TINT)))
                            .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Loop, cx))),
                    )
                    .child(divider().mx(px(3.)))
                    .child(reveal),
            );
        column()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .px(px(if compact { 12. } else { 16. }))
            .flex_shrink_0()
            .child(controls)
            .child(self.filmstrip(trim, compact, cx))
            .child(self.trim_options(trim, compact, bytes, cx))
    }

    fn trim_options(
        &self,
        trim: Timeline,
        compact: bool,
        bytes: u64,
        cx: &mut Context<Self>,
    ) -> Div {
        let marker = |point: Marker, cx: &mut Context<Self>| {
            let (id, help, glyph, pos) = match point {
                Marker::In => ("In", "Set start at playhead (I)", Icon::InPoint, trim.start),
                _ => ("Out", "Set end at playhead (O)", Icon::OutPoint, trim.end),
            };
            control(id, help)
                .h(px(31.))
                .px(px(6.))
                .gap(px(5.))
                .tooltip(hint(help))
                .hover(|s| s.bg(rgb(HOVER)))
                .child(icon(glyph, 16.).text_color(rgb(MUTED)))
                .when(!compact, |b| b.child(muted(id).text_size(px(12.))))
                .child(mono(precise(pos)))
                .on_click(cx.listener(move |app, _, _, cx| app.edit(Edit::Mark(point), cx)))
        };
        let export_text = self.exporting.map_or_else(
            || "Export MP4".to_owned(),
            |pct| format!("Exporting {pct}%"),
        );
        let modes = row()
            .w(px(158.))
            .p(px(3.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(
                [
                    (Quality::Source, "Source", "Keep the original dimensions"),
                    (
                        Quality::Compact,
                        "Compact",
                        "Limit to 720p and 30 fps for a smaller file",
                    ),
                ]
                .into_iter()
                .map(|(quality, label, help)| {
                    segment(label, label, self.quality == quality)
                        .h(px(26.))
                        .text_size(px(12.))
                        .tooltip(hint(help))
                        .child(label)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.quality = quality;
                            cx.notify();
                        }))
                }),
            );
        row()
            .h(px(if compact { 54. } else { 62. }))
            .gap(px(if compact { 3. } else { 7. }))
            .child(marker(Marker::In, cx))
            .child(marker(Marker::Out, cx))
            .child(
                small("reset", "Restore full clip (R)", Icon::Reset)
                    .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Reset, cx))),
            )
            .child(divider().mx(px(3.)))
            .child(
                muted(format!("{:.2} s", trim.length() as f64 / 1000.))
                    .whitespace_nowrap()
                    .text_size(px(12.))
                    .id("duration")
                    .tooltip(hint("Selection length. Drag either end to trim.")),
            )
            .child(spacer())
            .child(modes)
            .child(
                muted(format!("~{}", file_size(bytes)))
                    .whitespace_nowrap()
                    .text_size(px(12.))
                    .text_center()
                    .min_w(px(71.)),
            )
            .child(
                action("export", "Export MP4", true)
                    .h(px(34.))
                    .px(px(if compact { 10. } else { 14. }))
                    .when(self.exporting.is_none(), |b| {
                        b.child(icon(Icon::Download, 16.).text_color(rgb(CANVAS)))
                    })
                    .child(export_text)
                    .tooltip(hint("Export the selection as a separate MP4 (Ctrl+E)"))
                    .when(self.exporting.is_some(), |b| {
                        b.opacity(0.65)
                            .cursor(gpui::CursorStyle::Arrow)
                            .tab_stop(false)
                    })
                    .when(self.exporting.is_none(), |b| {
                        b.on_click(cx.listener(|app, _, _, cx| app.export(cx)))
                    }),
            )
    }

    fn filmstrip(&self, trim: Timeline, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let start = trim.fraction(trim.start);
        let end = trim.fraction(trim.end);
        let head = trim.fraction(trim.position);
        let height = if compact { 48. } else { 64. };
        let images = self.previews.strip();
        let strip = row()
            .size_full()
            .rounded(px(3.))
            .overflow_hidden()
            .gap(px(1.))
            .bg(rgb(WELL))
            .children((0..CELLS as usize).map(|i| {
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .bg(rgb(HOVER))
                    .overflow_hidden()
                    .when_some(images.get(i), |cell, image| {
                        cell.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
                    })
            }));
        let handle = |x| {
            row()
                .absolute()
                .left(relative(x))
                .ml(px(-7.))
                .top(px(-2.))
                .bottom(px(-2.))
                .w(px(14.))
                .rounded(px(3.))
                .justify_center()
                .bg(rgb(ACCENT))
                .cursor(gpui::CursorStyle::ResizeLeftRight)
                .child(div().rounded_full().h(px(17.)).w(px(2.)).bg(rgb(0x444444)))
        };
        self.track(Track::Trim, cx)
            .flex_col()
            .h(px(height + RULER_HEIGHT + 4.))
            .px(px(10.))
            .child(ruler(trim, compact))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(height))
                    .child(strip)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .right(relative(1. - start))
                            .bg(rgba(0x000000a6)),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .left(relative(end))
                            .bg(rgba(0x000000a6)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(relative(start))
                            .right(relative(1. - end))
                            .top(px(-2.))
                            .bottom(px(-2.))
                            .border_t_2()
                            .border_b_2()
                            .border_color(rgb(ACCENT)),
                    )
                    .child(handle(start))
                    .child(handle(end))
                    .child(
                        div()
                            .absolute()
                            .left(relative(head))
                            .ml(px(-1.))
                            .w(px(2.))
                            .top(px(-6.))
                            .bottom(px(-6.))
                            .bg(rgb(PLAYHEAD))
                            .child(
                                icon(Icon::Playhead, 14.)
                                    .absolute()
                                    .left(px(-6.))
                                    .top(px(-8.))
                                    .text_color(rgb(PLAYHEAD)),
                            ),
                    ),
            )
    }
}

fn ruler(trim: Timeline, compact: bool) -> Div {
    let step = tick_step(trim.duration, compact);
    let span = trim.duration.max(1) as f64;
    let intervals = trim.duration / step;
    let ticks = (0..=(intervals + 1) * 5).filter_map(|i| {
        let x = i as f64 * step as f64 / (5. * span);
        if x > 1. {
            return None;
        }
        let major = i % 5 == 0;
        Some(
            div()
                .absolute()
                .bottom(px(6.))
                .left(relative(x as f32))
                .w(px(1.))
                .h(px(if major { 6. } else { 3. }))
                .bg(rgb(if major { GUIDES } else { 0x525252 })),
        )
    });
    let labels = (0..=intervals).map(|i| {
        let ms = i * step;
        let x = trim.fraction(ms);
        mono(tick_label(ms, step))
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(rgb(MUTED))
            .absolute()
            .top_0()
            .left(relative(x))
            .w(px(68.))
            .when(i != 0 && x < 0.95, |t| t.text_center().ml(px(-34.)))
            .when(x >= 0.95, |t| t.text_right().ml(px(-68.)))
    });
    div()
        .relative()
        .h(px(RULER_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .children(ticks)
        .children(labels)
}
