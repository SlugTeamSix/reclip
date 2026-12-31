//! Compact sidebar and optional list view for the same local MP4s.
use crate::{
    Gallery,
    collection::caption,
    sliders::Scrollbar,
    theme::*,
    timeline::{clock, file_size},
};
use gpui::{Context, Div, FontWeight, ObjectFit, img, prelude::*, px, rgb, rgba, uniform_list};

/// From the edge of a row to its thumbnail.
pub(super) const ROW_INSET: f32 = 15.;

impl Gallery {
    pub(super) fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let folder = self.snapshot.settings.folder.display().to_string();
        column()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .min_h(px(0.))
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                row()
                    .h(px(46.))
                    .px(px(15.))
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(title("Clips"))
                    .child(muted(self.clips.len().to_string()))
                    .child(spacer())
                    .child(
                        small("refresh-clips", "Refresh clips (F5)", Icon::Refresh)
                            .on_click(cx.listener(|app, _, _, cx| app.refresh_clips(cx))),
                    ),
            )
            .child(self.sidebar_clips(cx))
            .child(rule())
            .child(
                control("folder", "Open clips folder (Ctrl+O)")
                    .h(px(48.))
                    .rounded(px(0.))
                    .px(px(17.))
                    .justify_start()
                    .gap(px(10.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .tooltip(hint(format!("{folder}  (Ctrl+O)")))
                    .child(icon(Icon::Folder, 17.).text_color(rgb(MUTED)))
                    .child("Clips folder")
                    .child(spacer())
                    .child(icon(Icon::Reveal, 15.).text_color(rgb(MUTED)))
                    .on_click(cx.listener(|app, _, _, cx| app.open_folder(None, cx))),
            )
    }

    // Measure and decode just the rows on screen. The library shares the same
    // cache so expanding it reuses the sidebar's thumbnails.
    fn sidebar_clips(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll = &self.sidebar.scroll;
        uniform_list(
            "clip-list",
            self.clips.len(),
            cx.processor(move |app, range: std::ops::Range<usize>, _, cx| {
                let visible = &mut app.sidebar.rows;
                // GPUI measures a single item before laying out the real viewport.
                if (range.len() > 1 || app.clips.len() == 1) && range != *visible {
                    *visible = range.clone();
                    app.request_previews(cx);
                }
                range
                    .filter(|&i| i < app.clips.len())
                    .map(|i| app.clip_row(i, false, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(scroll)
        .with_decoration(Scrollbar::new(scroll, cx))
        .flex_1()
        .w_full()
    }

    pub(super) fn clip_row(&self, index: usize, expanded: bool, cx: &mut Context<Self>) -> Button {
        let clip = &self.clips[index];
        let path = clip.path.clone();
        let target = clip.clone();
        let picking = expanded && !self.picks.is_empty();
        let picked = picking && self.picks.contains(clip);
        let selected = self.editor.as_ref().is_some_and(|e| &e.clip == clip)
            || picked
            || (expanded && self.browse.cursor == Some(index));
        let image = self.previews.card(clip);
        let (name, stamp) = caption(&self.clips.catalog, clip);
        let size = file_size(clip.bytes);
        // The list has a heading for each day. The sidebar doesn't.
        let details = match stamp {
            Some(day) if !expanded => format!("{day}  ·  {size}"),
            _ => size,
        };
        let thumb = row()
            .relative()
            .flex_shrink_0()
            .w(px(92.))
            .h(px(52.))
            .justify_center()
            .rounded(px(3.))
            .bg(rgb(WELL))
            .overflow_hidden()
            .when(image.is_none(), |r| {
                r.child(icon(Icon::Film, 18.).text_color(rgb(MUTED)))
            })
            .when_some(image, |r, (frame, duration)| {
                r.child(
                    img(self.hover.frame(clip).unwrap_or(frame))
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .rounded(px(3.)),
                )
                .child(
                    figures(clock(duration))
                        .absolute()
                        .right(px(3.))
                        .bottom(px(3.))
                        .bg(rgba(0x000000cd))
                        .px(px(3.))
                        .text_size(px(10.))
                        .line_height(px(14.))
                        .rounded(px(2.))
                        .text_color(rgb(TEXT)),
                )
            });
        let id = if expanded { "clip" } else { "side-clip" };
        let entry = control(clip_id(id, &path), clip.name.clone())
            .h_full()
            .flex_1()
            .min_w(px(0.))
            .px(px(ROW_INSET - 2.))
            .gap(px(12.))
            .rounded(px(0.))
            .when(!expanded, |b| {
                b.tooltip(hint(format!(
                    "{}.mp4   ·   {}",
                    clip.name,
                    file_size(clip.bytes)
                )))
            })
            .child(thumb)
            .child(
                column()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(
                        row()
                            .gap(px(5.))
                            .when(self.starred(clip), |r| {
                                r.child(icon(Icon::StarFilled, 12.).text_color(rgb(ALERT)))
                            })
                            .children(self.clips.game(index).map(|g| self.game_icon(g, 15.)))
                            .child(
                                title(name.into_owned())
                                    .min_w(px(0.))
                                    .text_size(px(13.))
                                    .truncate(),
                            ),
                    )
                    .child(
                        muted(details)
                            .text_size(px(12.))
                            .font_weight(FontWeight::NORMAL)
                            .truncate(),
                    ),
            )
            .on_click(cx.listener(move |app, event, w, cx| {
                if expanded {
                    app.click_clip(&target, event, w, cx);
                } else {
                    app.open_clip(&target, cx);
                    w.focus(&app.focus, cx);
                }
            }));
        let r = row()
            .id(clip_id(
                if expanded { "file-row" } else { "side-row" },
                &path,
            ))
            .h(px(72.))
            .w_full()
            .border_l_2()
            .border_color(if selected && (picked || !picking) {
                rgb(primary())
            } else {
                rgba(0x00000000)
            })
            .when(selected, |r| r.bg(rgb(TINT)))
            .when(!selected, |r| r.hover(|s| s.bg(rgb(HOVER))))
            .child(entry);
        if expanded {
            // Keep the buttons out of the way until the row is in use.
            let tools = row()
                .flex_shrink_0()
                .pr(px(ROW_INSET))
                .when(!selected, |t| {
                    t.invisible().group_hover("file-row", |s| s.visible())
                })
                .child(self.favorite_button(clip, true, cx))
                .child(self.rename_button(clip, true, cx));
            #[cfg(windows)]
            let tools = {
                let file = path.clone();
                tools.child(
                    small(
                        clip_id("copy", &path),
                        "Copy the original MP4 with all audio tracks",
                        Icon::CopyFile,
                    )
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.copy_files(vec![file.clone()], cx)),
                    ),
                )
            };
            let tools = tools
                .child(
                    small(
                        clip_id("reveal-file", &path),
                        "Show in folder",
                        Icon::Reveal,
                    )
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.open_folder(Some(path.clone()), cx)),
                    ),
                )
                .child(self.delete_button(clip, true, cx));
            Self::track_hover(r.relative().group("file-row"), clip, cx)
                .child(
                    self.pick_box(clip, "file-row", cx)
                        .left(px(ROW_INSET + 2.))
                        .top(px(12.)),
                )
                .when(!picking, |r| r.child(tools))
        } else {
            r
        }
    }
}
