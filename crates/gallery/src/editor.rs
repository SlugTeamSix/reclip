use gpui::{
    Context, Div, FontWeight, ObjectFit, Task, div, img, prelude::*, px, relative, rgb, rgba,
};
use reclip_core::library::Clip;
use reclip_media::{Info, Player, Quality};

use crate::{
    Gallery,
    sliders::Track,
    theme::*,
    timeline::{Marker, Timeline, file_size, precise},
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
            if self.trim.on_last_frame() {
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
        if editor.pending_seek.is_none() && !self.drag.is_some_and(|drag| drag.track == Track::Trim)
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
        if let Some(reason) = &editor.error {
            return row()
                .justify_center()
                .h(px(80.))
                .rounded(px(20.))
                .bg(rgb(PANEL))
                .gap(px(14.))
                .child(
                    muted("Can't play this clip")
                        .id("error")
                        .tooltip(hint(reason.clone())),
                )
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
                .h(px(80.))
                .rounded(px(20.))
                .bg(rgb(PANEL))
                .child(muted("Reading video…"));
        };
        let trim = editor.trim;
        let bytes = self.quality.estimate_bytes(info, trim.start, trim.end);
        let controls = row()
            .h(px(56.))
            .child(
                row()
                    .flex_1()
                    .gap(px(9.))
                    .text_color(rgb(ACCENT))
                    .child(icon(Icon::Cut, 18.).text_color(rgb(ACCENT)))
                    .child(title("Trim selection").text_color(rgb(TEXT)))
                    .id("trim-help").tooltip(hint("Drag the handles, or press I and O to set the start and end at the playhead.")),
            )
            .child(
                row()
                    .gap(px(8.))
                    .child(
                        small("previous", "Previous frame (←)", Icon::Previous).on_click(
                            cx.listener(|app, _, _, cx| {
                                app.edit(
                                    Edit::Step {
                                        forward: false,
                                        coarse: false,
                                    },
                                    cx,
                                )
                            }),
                        ),
                    )
                    .child(
                        control("play", "Play or pause selection")
                            .size(px(36.))
                            .bg(rgb(TEXT))
                            .text_color(rgb(CANVAS))
                            .hover(|s| s.bg(rgb(0xd9cdff)))
                            .tooltip(hint("Play or pause (Space)"))
                            .child(
                                icon(
                                    if editor.playing {
                                        Icon::Pause
                                    } else {
                                        Icon::Play
                                    },
                                    17.,
                                )
                                .text_color(rgb(CANVAS)),
                            )
                            .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Play, cx))),
                    )
                    .child(
                        small("next", "Next frame (→)", Icon::Next).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.edit(
                                    Edit::Step {
                                        forward: true,
                                        coarse: false,
                                    },
                                    cx,
                                )
                            },
                        )),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .justify_end()
                    .gap(px(4.))
                    .when(info.has_audio, |r| {
                        r.child(
                            small(
                                "mute",
                                "Mute preview (M)",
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
                            .w(px(if compact { 60. } else { 84. }))
                            .mr(px(7.)),
                        )
                    })
                    .child(
                        small("loop", "Loop selection (L)", Icon::Loop)
                            .when(editor.looping, |b| b.bg(rgb(TINT)).text_color(rgb(ACCENT)))
                            .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Loop, cx))),
                    )
                    .child(
                        small("reset", "Keep full clip (R)", Icon::Reset)
                            .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Reset, cx))),
                    ),
            );
        let footer = row()
            .h(px(52.))
            .gap(px(12.))
            .child(
                title(format!("{:.2} s selected", trim.length() as f64 / 1000.)).text_size(px(13.)),
            )
            .child(
                muted(format!("{}  –  {}", precise(trim.start), precise(trim.end)))
                    .text_size(px(12.))
                    .whitespace_nowrap(),
            )
            .child(spacer())
            .child(
                row()
                    .w(px(166.))
                    .p(px(3.))
                    .rounded(px(11.))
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
                    ),
            )
            .child(
                muted(format!("~{}", file_size(bytes)))
                    .text_color(rgb(ACCENT))
                    .font_weight(FontWeight::SEMIBOLD)
                    .min_w(px(75.))
                    .text_right(),
            );
        column()
            .rounded(px(20.))
            .bg(rgb(PANEL))
            .px(px(20.))
            .flex_shrink_0()
            .child(controls)
            .child(self.filmstrip(trim, if compact { 54. } else { 72. }, cx))
            .child(footer)
    }

    fn filmstrip(&self, trim: Timeline, height: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let start = trim.fraction(trim.start);
        let end = trim.fraction(trim.end);
        let head = trim.fraction(trim.position);
        let images = self.previews.strip();
        let strip = row()
            .size_full()
            .rounded(px(10.))
            .overflow_hidden()
            .gap(px(2.))
            .bg(rgb(WELL))
            .children((0..CELLS as usize).map(|i| {
                let cell = div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .bg(rgb(HOVER))
                    .overflow_hidden();
                if let Some(image) = images.get(i) {
                    cell.child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
                } else {
                    cell
                }
            }));
        let handle = |x| {
            row()
                .absolute()
                .left(relative(x))
                .ml(px(-8.))
                .top(px(-3.))
                .bottom(px(-3.))
                .w(px(16.))
                .rounded(px(8.))
                .justify_center()
                .bg(rgb(ACCENT))
                .cursor(gpui::CursorStyle::ResizeLeftRight)
                .child(div().rounded_full().h(px(21.)).w(px(3.)).bg(rgb(0x56368d)))
        };
        self.track(Track::Trim, cx)
            .h(px(height + 8.))
            .py(px(4.))
            .px(px(10.))
            .child(
                div()
                    .relative()
                    .size_full()
                    .child(strip)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .right(relative(1. - start))
                            .bg(rgba(0x1c1927bc)),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .left(relative(end))
                            .bg(rgba(0x1c1927bc)),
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
                            .top(px(-3.))
                            .bottom(px(-3.))
                            .bg(rgb(0xffffff))
                            .shadow_sm()
                            .child(
                                div()
                                    .absolute()
                                    .left(px(-4.))
                                    .top(px(-3.))
                                    .size(px(10.))
                                    .rounded_full()
                                    .bg(rgb(0xffffff))
                                    .shadow_md(),
                            ),
                    ),
            )
    }
}
