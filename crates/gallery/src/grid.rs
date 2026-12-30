//! The collection opens without a player. Rows have a predictable height so
//! thousands of files cost the same to lay out as one screen of thumbnails.
use crate::{
    ClipList, Gallery,
    collection::caption,
    sliders::Scrollbar,
    theme::*,
    timeline::{clock, file_size},
};
use gpui::{
    Context, Div, FontWeight, ObjectFit, ScrollStrategy, Window, img, prelude::*, px, rgb, rgba,
    uniform_list,
};
use reclip_core::library::Clip;

#[derive(Default)]
pub(super) struct Browse {
    pub columns: usize,
    pub oldest_first: bool,
    pub cursor: Option<usize>,
    pub return_to: Option<Clip>,
    row_height: f32,
    pub(super) list: bool,
}

#[derive(Clone, Copy)]
struct Grid {
    columns: usize,
    inset: f32,
    gap: f32,
    width: f32,
    height: f32,
}

impl Grid {
    fn new(viewport: f32) -> Self {
        let inset = if viewport < 960. { 20. } else { 28. };
        let gap = if viewport < 960. { 14. } else { 18. };
        let usable = viewport - 2. * inset;
        let columns = (((usable + gap) / 314.).floor() as usize).max(1);
        let width = ((usable + gap) / columns as f32 - gap).max(1.);
        Self {
            columns,
            inset,
            gap,
            width,
            height: (width * 9. / 16.).round(),
        }
    }

    fn indices(self, row: usize, count: usize) -> std::ops::Range<usize> {
        (row * self.columns)..((row + 1) * self.columns).min(count)
    }
}

impl Gallery {
    fn switch_layout(&mut self, list: bool, cx: &mut Context<Self>) {
        if self.browse.list == list {
            return;
        }
        self.stop_hover(cx);
        self.browse.list = list;
        cx.notify();
    }

    fn reverse_order(&mut self, cx: &mut Context<Self>) {
        self.stop_hover(cx);
        self.browse.oldest_first = !self.browse.oldest_first;
        self.browse.cursor = None;
        self.clips.reverse();
        self.library = ClipList::default();
        cx.notify();
    }

    pub(super) fn collection(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let grid = Grid::new(width);
        let list = self.browse.list;
        let columns = if list { 1 } else { grid.columns };
        let row_height = if list { 72. } else { grid.height + 78. };
        if let Some(index) = self
            .browse
            .return_to
            .take()
            .and_then(|clip| self.clips.iter().position(|c| *c == clip))
        {
            // Resume keyboard navigation from the actual file even if a new
            // save changed its row or the user switched clips in the sidebar.
            self.browse.cursor = Some(index);
            self.library
                .scroll
                .scroll_to_item(index / columns, ScrollStrategy::Nearest);
        } else if self.browse.columns != columns || self.browse.row_height != row_height {
            // Retain the item at the top when a resize reflows the grid or
            // the user switches between tiles and the compact list.
            let anchor = self
                .browse
                .cursor
                .filter(|i| self.library.rows.contains(i))
                .unwrap_or(self.library.rows.start);
            self.library.scroll.scroll_to_item_strict(
                anchor.min(self.clips.len().saturating_sub(1)) / columns,
                ScrollStrategy::Top,
            );
        }

        self.browse.columns = columns;
        self.browse.row_height = row_height;
        let oldest = self.browse.oldest_first;
        let sort = if oldest {
            "Oldest first"
        } else {
            "Newest first"
        };
        let switch = |id, label: &'static str, glyph, value, cx: &mut Context<Self>| {
            control(id, label)
                .w(px(34.))
                .h(px(29.))
                .rounded(px(4.))
                .tooltip(hint(label))
                .when(list == value, |b| b.bg(rgb(BORDER)))
                .when(list != value, |b| b.hover(|s| s.bg(rgb(HOVER))))
                .child(icon(glyph, 16.).text_color(rgb(if list == value { TEXT } else { MUTED })))
                .on_click(cx.listener(move |app, _, _, cx| app.switch_layout(value, cx)))
        };
        let header = row()
            .h(px(if width < 960. { 62. } else { 74. }))
            .flex_shrink_0()
            .px(px(grid.inset))
            .gap(px(9.))
            .child(
                title("Clips")
                    .text_size(px(24.))
                    .line_height(px(31.))
                    .font_weight(FontWeight::BOLD),
            )
            .child(
                muted(self.clips.len().to_string())
                    .text_size(px(15.))
                    .mt(px(4.)),
            )
            .child(self.filter_bar(width, cx))
            .child(spacer())
            .child(
                small("clips-folder", "Open clips folder (Ctrl+O)", Icon::Folder)
                    .on_click(cx.listener(|app, _, _, cx| app.open_folder(None, cx))),
            )
            .child(
                small("reload-library", "Refresh clips (F5)", Icon::Refresh)
                    .on_click(cx.listener(|app, _, _, cx| app.refresh_clips(cx))),
            )
            .child(divider().mx(px(4.)))
            .child(
                control("sort-clips", sort)
                    .h(px(32.))
                    .px(px(8.))
                    .mr(px(3.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .tooltip(hint(if oldest {
                        "Show newest first"
                    } else {
                        "Show oldest first"
                    }))
                    .child(
                        icon(if oldest { Icon::Oldest } else { Icon::Newest }, 16.)
                            .text_color(rgb(MUTED)),
                    )
                    .when(width >= 960., |b| b.child(sort))
                    .on_click(cx.listener(|app, _, _, cx| app.reverse_order(cx))),
            )
            .child(
                row()
                    .p(px(3.))
                    .gap(px(2.))
                    .rounded(px(6.))
                    .bg(rgb(PANEL))
                    .child(switch("show-grid", "Grid view", Icon::Grid, false, cx))
                    .child(switch("show-list", "List view", Icon::List, true, cx)),
            );
        let body = column()
            .flex_1()
            .min_h(px(0.))
            .child(header)
            .on_scroll(cx.listener(|app, _, _, cx| app.stop_hover(cx)))
            .when(self.filter.count() != 0, |b| {
                b.child(self.active_filters(grid.inset, cx))
            });
        if self.clips.is_empty() {
            return body.child(self.no_matches(cx));
        }
        if list {
            return body.child(rule()).child(self.clip_list(true, cx));
        }

        let scroll = &self.library.scroll;
        let tiles = uniform_list(
            "clip-grid",
            self.clips.len().div_ceil(columns),
            cx.processor(move |app, rows: std::ops::Range<usize>, _, cx| {
                rows.map(|index| {
                    row()
                        .items_start()
                        .h(px(row_height))
                        .w_full()
                        .px(px(grid.inset))
                        .gap(px(grid.gap))
                        .children(grid.indices(index, app.clips.len()).map(|i| {
                            app.tile(&app.clips[i], grid, app.browse.cursor == Some(i), cx)
                        }))
                })
                .collect::<Vec<_>>()
            }),
        )
        .track_scroll(scroll)
        .with_decoration(Scrollbar::new(scroll, cx).grid(columns))
        .flex_1()
        .w_full();
        body.child(tiles)
    }

    fn tile(&self, clip: &Clip, grid: Grid, selected: bool, cx: &mut Context<Self>) -> Div {
        let (name, stamp) = caption(&self.clips.catalog, clip);
        let size = file_size(clip.bytes);
        let details = stamp.map_or_else(|| size.clone(), |stamp| format!("{stamp}  ·  {size}"));
        let thumb = row()
            .w_full()
            .h(px(grid.height))
            .flex_shrink_0()
            .relative()
            .justify_center()
            .rounded(px(7.))
            .overflow_hidden()
            .bg(rgb(PANEL));
        let frame = self.hover.frame(clip);
        let moving = frame.is_some();
        let thumb = if let Some((picture, duration)) = self.previews.card(clip) {
            thumb
                .child(
                    img(frame.unwrap_or(picture))
                        .size_full()
                        .object_fit(ObjectFit::Cover)
                        .rounded(px(7.)),
                )
                .child(
                    mono(clock(duration))
                        .absolute()
                        .bottom(px(9.))
                        .right(px(9.))
                        .rounded(px(4.))
                        .bg(rgba(0x000000cf))
                        .px(px(6.))
                        .line_height(px(21.))
                        .text_size(px(12.))
                        .text_color(rgb(TEXT)),
                )
                .when(!moving, |t| {
                    t.child(
                        row()
                            .absolute()
                            .inset_0()
                            .justify_center()
                            .invisible()
                            .group_hover("tile", |s| s.visible())
                            .child(
                                row()
                                    .size(px(42.))
                                    .rounded(px(21.))
                                    .justify_center()
                                    .bg(rgba(0x000000a6))
                                    .child(icon(Icon::Play, 22.).text_color(rgb(TEXT))),
                            ),
                    )
                })
        } else if self.previews.card_failed(clip) {
            thumb
                .gap(px(8.))
                .child(icon(Icon::Film, 18.).text_color(rgb(MUTED)))
                .child(muted("Preview unavailable"))
        } else {
            thumb.child(icon(Icon::Film, 22.).text_color(rgb(BORDER)))
        };
        let target = clip.clone();
        let open = control(clip_id("watch", &clip.path), format!("Open {}", clip.name))
            .w_full()
            .flex_col()
            .items_start()
            .gap(px(0.))
            .justify_start()
            .rounded(px(7.))
            .child(thumb.when(selected, |t| t.border_2().border_color(rgb(TEXT))))
            .child(
                row()
                    .mt(px(10.))
                    .w_full()
                    .gap(px(7.))
                    .when(self.starred(clip), |r| {
                        r.child(icon(Icon::StarFilled, 14.).text_color(rgb(ALERT)))
                    })
                    .child(
                        title(name.to_owned())
                            .min_w(px(0.))
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .truncate(),
                    ),
            )
            .child(
                muted(details)
                    .mt(px(2.))
                    .w_full()
                    .font_weight(FontWeight::NORMAL)
                    .truncate(),
            )
            .on_click(cx.listener(move |app, _, w, cx| {
                app.open_clip(&target, cx);
                w.focus(&app.focus, cx);
            }));
        let tools = row()
            .absolute()
            .right(px(9.))
            .top(px(9.))
            .rounded(px(5.))
            .p(px(2.))
            .bg(rgba(0x101010e8))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .invisible()
            .group_hover("tile", |s| s.visible())
            .child(self.favorite_button(clip, true, cx))
            .child(self.rename_button(clip, true, cx));
        #[cfg(windows)]
        let tools = {
            let file = clip.path.clone();
            tools.child(
                small(
                    clip_id("grid-copy", &file),
                    "Copy original MP4 with all audio tracks",
                    Icon::CopyFile,
                )
                .on_click(cx.listener(move |app, _, _, cx| app.copy_file(file.clone(), cx))),
            )
        };
        let file = clip.path.clone();
        let tools = tools
            .child(
                small(
                    clip_id("grid-reveal", &file),
                    "Show in folder",
                    Icon::Reveal,
                )
                .on_click(
                    cx.listener(move |app, _, _, cx| app.open_folder(Some(file.clone()), cx)),
                ),
            )
            .child(self.delete_button(clip, true, cx));
        column()
            .relative()
            .group("tile")
            .w(px(grid.width))
            .flex_shrink_0()
            .min_w(px(0.))
            .child(
                Self::track_hover(
                    column().id(clip_id("tile", &clip.path)).relative().w_full(),
                    clip,
                    cx,
                )
                .child(open)
                .child(tools),
            )
    }

    pub(super) fn browse_key(
        &mut self,
        key: &str,
        held: bool,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let count = self.clips.len();
        let columns = self.browse.columns.max(1);
        let visible = &self.library.rows;
        let cursor = self.browse.cursor.filter(|i| visible.contains(i));
        match key {
            "enter" | "space" | "delete" => {
                if held || shift || !self.focus.is_focused(window) {
                    return false;
                }
                let Some(clip) = cursor.and_then(|i| self.clips.get(i)).cloned() else {
                    return false;
                };
                if key == "delete" {
                    self.ask_delete(clip, window, cx);
                } else {
                    self.open_clip(&clip, cx);
                }
            }
            "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown" => {
                let index = next_tile(key, cursor, visible.clone(), columns, count);
                self.browse.cursor = Some(index);
                self.library
                    .scroll
                    .scroll_to_item(index / columns, ScrollStrategy::Nearest);
                window.focus(&self.focus, cx);
                cx.notify();
            }
            _ => return false,
        }
        true
    }
}

fn next_tile(
    key: &str,
    cursor: Option<usize>,
    visible: std::ops::Range<usize>,
    columns: usize,
    count: usize,
) -> usize {
    let last = count.saturating_sub(1);
    let page = (visible.len() / columns).saturating_sub(1).max(1) * columns;
    let first = visible.start.min(last);
    match (key, cursor) {
        ("home", _) => 0,
        ("end", _) => last,
        ("pageup", _) => cursor.unwrap_or(first).saturating_sub(page),
        ("pagedown", _) => (cursor.unwrap_or(first) + page).min(last),
        (_, None) => first,
        ("left", Some(i)) => i.saturating_sub(1),
        ("right", Some(i)) => (i + 1).min(last),
        ("up", Some(i)) => {
            if i >= columns {
                i - columns
            } else {
                i
            }
        }
        ("down", Some(i)) if (i / columns + 1) * columns < count => (i + columns).min(last),
        (_, Some(i)) => i,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fit_the_window_without_stretching_the_last_tile() {
        for (viewport, columns) in [(740., 2), (1160., 3), (1400., 4), (1920., 5)] {
            let grid = Grid::new(viewport);
            assert_eq!(grid.columns, columns);
            let occupied =
                2. * grid.inset + grid.width * columns as f32 + grid.gap * (columns - 1) as f32;
            assert!((occupied - viewport).abs() < 0.01);
            assert!((grid.height - grid.width * 9. / 16.).abs() <= 0.5);

            for count in [0_usize, 1, columns, columns + 1, 1505] {
                let rows = count.div_ceil(columns);
                assert!(
                    (0..rows)
                        .flat_map(|row| grid.indices(row, count))
                        .eq(0..count)
                );
            }
        }
    }

    #[test]
    fn keyboard_respects_the_viewport_and_a_partial_final_row() {
        let go = |key, index| next_tile(key, index, 6..13, 3, 13);
        assert_eq!(go("down", None), 6);
        assert_eq!(go("down", Some(11)), 12);
        assert_eq!(go("down", Some(12)), 12);
        assert_eq!(go("up", Some(12)), 9);
        assert_eq!(go("up", Some(2)), 2);
        assert_eq!(go("right", Some(12)), 12);
        assert_eq!(go("home", Some(11)), 0);
        assert_eq!(go("left", Some(0)), 0);
        assert_eq!(go("end", None), 12);
        assert_eq!(next_tile("pagedown", None, 0..9, 3, 1505), 6);
        assert_eq!(next_tile("pageup", Some(6), 6..15, 3, 1505), 0);
        assert_eq!(next_tile("pagedown", Some(6), 6..9, 3, 10), 9);
    }
}
