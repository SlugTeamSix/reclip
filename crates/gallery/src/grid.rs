//! The collection opens without a player. Rows and headings have a predictable
//! height so thousands of files build only one screen of thumbnails.
use crate::{
    Gallery, Library,
    clips::ROW_INSET,
    collection::caption,
    days::{self, Kind, Layout, scroll_to, scroll_top},
    sliders::scrollbar,
    theme::*,
    timeline::{clock, file_size},
};
use gpui::{
    Context, Div, FontWeight, ObjectFit, Window, canvas, div, img, prelude::*, px, rgb, rgba,
};
use reclip_core::library::Clip;
use std::{ops::Range, rc::Rc};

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
        self.library = Library::default();
        cx.notify();
    }

    pub(super) fn collection(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        let grid = Grid::new(width);
        let list = self.browse.list;
        let columns = if list { 1 } else { grid.columns };
        let row_height = if list { 72. } else { grid.height + 78. };
        let dates = (0..self.clips.len()).map(|i| self.clips.day(i));
        let layout = Rc::new(Layout::new(dates, columns, row_height));
        let scroll = self.library.scroll.clone();
        // The collection reaches the bottom of the window. Its top is known
        // once it has been on screen.
        let viewport = (height - f32::from(scroll.bounds().origin.y)).max(1.);
        let reveal = |index, to_top| {
            let top = layout.reveal(index, scroll_top(&scroll), viewport, to_top);
            scroll_to(&scroll, top);
        };
        if let Some(index) = self
            .browse
            .return_to
            .take()
            .and_then(|clip| self.clips.iter().position(|c| *c == clip))
        {
            // Resume keyboard navigation from the actual file even if a new
            // save changed its row or the user switched clips in the sidebar.
            self.browse.cursor = Some(index);
            reveal(index, false);
        } else if self.browse.columns != columns || self.browse.row_height != row_height {
            // Retain the item at the top when a resize reflows the grid or
            // the user switches between tiles and the compact list.
            let anchor = self
                .browse
                .cursor
                .filter(|i| self.library.rows.contains(i))
                .unwrap_or(self.library.rows.start);
            reveal(anchor.min(self.clips.len().saturating_sub(1)), true);
        }

        self.browse.columns = columns;
        self.browse.row_height = row_height;
        self.library.layout = layout.clone();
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
        let picking = !self.picks.is_empty();
        let header = row()
            .h(px(if width < 960. { 62. } else { 74. }))
            .flex_shrink_0()
            .px(px(grid.inset))
            .gap(px(9.));
        let header = if picking {
            header.child(self.picks_bar(width >= 900., cx))
        } else {
            header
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
                )
        };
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
        // Build enough for the tallest the list can be. Resizing or closing a
        // banner can grow it before its new bounds are known.
        let top = layout.clamp(scroll_top(&scroll), height);
        let bands = layout.visible(top, scroll_top(&scroll).max(top) + height);
        let bands = bands.iter().map(|band| {
            let content = match &band.kind {
                Kind::Month(first) => self.month_heading(*first),
                Kind::Day(first) => self.day_heading(*first),
                Kind::Clips(clips) => self.clip_band(clips.clone(), grid, cx),
            };
            let inset = match &band.kind {
                // Highlighted rows reach past the thumbnails they line up.
                Kind::Clips(_) if list => grid.inset - ROW_INSET,
                _ => grid.inset,
            };
            div()
                .absolute()
                .left_0()
                .top(px(band.top))
                .w_full()
                .h(px(band.height))
                .px(px(inset))
                .child(content)
        });
        let list_view = div()
            .id("library")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(layout.height))
                    .children(bands),
            );
        body.when(list, |b| b.child(rule())).child(
            div()
                .relative()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .child(list_view)
                .child(self.viewport_overlay(layout, cx)),
        )
    }

    /// The final bounds are known here. Load thumbnails for what is on screen
    /// and draw the scrollbar in the same pass, so it never lags behind.
    fn viewport_overlay(&self, layout: Rc<Layout>, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let handle = self.library.scroll.clone();
        canvas(
            move |bounds, window, cx| {
                let top = scroll_top(&handle);
                let bottom = top + f32::from(bounds.size.height);
                // A sliver left by rounding isn't a visible row.
                let visible = days::clips(layout.visible(top + 1., bottom - 1.));
                let _ = view.update(cx, |app, cx| {
                    if visible != app.library.rows {
                        app.stop_hover(cx);
                        app.library.rows = visible;
                        app.request_previews(cx);
                    }
                });
                let mut bar = scrollbar(view, handle, bounds, px(0.), top, layout.height);
                bar.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                bar
            },
            |_, mut bar, window, cx| bar.paint(window, cx),
        )
        .absolute()
        .inset_0()
        .size_full()
    }

    fn clip_band(&self, clips: Range<usize>, grid: Grid, cx: &mut Context<Self>) -> Div {
        if self.browse.list {
            return column().child(self.clip_row(clips.start, true, cx));
        }
        row()
            .items_start()
            .gap(px(grid.gap))
            .children(clips.map(|i| self.tile(i, grid, cx)))
    }

    fn tile(&self, index: usize, grid: Grid, cx: &mut Context<Self>) -> Div {
        let clip = &self.clips[index];
        let picking = !self.picks.is_empty();
        let selected = self.browse.cursor == Some(index);
        let picked = self.picks.contains(clip);
        let (name, _) = caption(&self.clips.catalog, clip);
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
                    figures(clock(duration))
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
                .when(!moving && !picking, |t| {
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
        let open = control(
            clip_id("watch", &clip.path),
            format!("{} {}", if picking { "Select" } else { "Open" }, clip.name),
        )
        .w_full()
        .flex_col()
        .items_start()
        .gap(px(0.))
        .justify_start()
        .rounded(px(7.))
        .child(thumb.when(selected || picked, |t| {
            // The cursor alone looks different while clips are picked.
            let color = if picked || !picking { primary() } else { MUTED };
            t.border_2().border_color(rgb(color))
        }))
        .child(
            row()
                .mt(px(10.))
                .w_full()
                .gap(px(7.))
                .when(self.starred(clip), |r| {
                    r.child(icon(Icon::StarFilled, 14.).text_color(rgb(ALERT)))
                })
                .children(self.clips.game(index).map(|g| self.game_icon(g, 17.)))
                .child(
                    title(name.into_owned())
                        .min_w(px(0.))
                        .text_size(px(15.))
                        .line_height(px(20.))
                        .truncate(),
                ),
        )
        .child(
            muted(file_size(clip.bytes))
                .mt(px(2.))
                .w_full()
                .font_weight(FontWeight::NORMAL)
                .truncate(),
        )
        .on_click(cx.listener(move |app, event, w, cx| app.click_clip(&target, event, w, cx)));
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
                .on_click(cx.listener(move |app, _, _, cx| app.copy_files(vec![file.clone()], cx))),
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
                .child(self.pick_box(clip, "tile", cx).left(px(9.)).top(px(9.)))
                .when(!picking, |t| t.child(tools)),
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
        let visible = &self.library.rows;
        let cursor = self.browse.cursor.filter(|i| visible.contains(i));
        match key {
            "enter" | "space" | "delete" => {
                if held || shift {
                    return false;
                }
                if key == "delete" && !self.picks.is_empty() {
                    self.ask_delete(self.picked(), window, cx);
                    return true;
                }
                if !self.focus.is_focused(window) {
                    return false;
                }
                let Some(clip) = cursor.and_then(|i| self.clips.get(i)).cloned() else {
                    return false;
                };
                if key == "delete" {
                    self.ask_delete(vec![clip], window, cx);
                } else if self.picks.is_empty() {
                    self.open_clip(&clip, cx);
                } else {
                    self.pick(&clip, false, window, cx);
                }
            }
            "up" | "down" | "left" | "right" | "home" | "end" | "pageup" | "pagedown" => {
                let Library {
                    layout,
                    scroll,
                    rows,
                } = &self.library;
                let index = next_tile(key, cursor, rows.clone(), layout, self.clips.len());
                let height = f32::from(scroll.bounds().size.height);
                scroll_to(
                    scroll,
                    layout.reveal(index, scroll_top(scroll), height, false),
                );
                if shift {
                    self.pick_to(cursor, index);
                }
                self.browse.cursor = Some(index);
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
    visible: Range<usize>,
    layout: &Layout,
    count: usize,
) -> usize {
    let last = count.saturating_sub(1);
    let page = layout.rows(&visible).saturating_sub(1).max(1) as isize;
    let first = visible.start.min(last);
    let from = cursor.unwrap_or(first).min(last);
    match key {
        "home" => 0,
        "end" => last,
        "pageup" => layout.step(from, -page),
        "pagedown" => layout.step(from, page),
        _ if cursor.is_none() => first,
        "left" => from.saturating_sub(1),
        "right" => (from + 1).min(last),
        "up" => layout.step(from, -1),
        "down" => layout.step(from, 1),
        _ => from,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn rows_fit_the_window_without_stretching_the_last_tile() {
        for (viewport, columns) in [(740., 2), (1160., 3), (1400., 4), (1920., 5)] {
            let grid = Grid::new(viewport);
            assert_eq!(grid.columns, columns);
            let occupied = 2. * grid.inset + (grid.width + grid.gap) * columns as f32 - grid.gap;
            assert!((occupied - viewport).abs() < 0.01);
            assert!((grid.height - grid.width * 9. / 16.).abs() <= 0.5);
        }
    }

    #[test]
    fn keyboard_respects_the_viewport_and_a_partial_final_row() {
        // Twelve clips one day and the last on another, in the same month.
        let layout = |count, columns| {
            let day = move |i| NaiveDate::from_ymd_opt(2026, 12, 29 - (i / 12) as u32).unwrap();
            Layout::new((0..count).map(day), columns, 250.)
        };
        let small = layout(13, 3);
        let go = |key, index| next_tile(key, index, 6..13, &small, 13);
        assert_eq!(go("down", None), 6);
        assert_eq!(go("down", Some(11)), 12);
        assert_eq!(go("down", Some(12)), 12);
        assert_eq!(go("up", Some(12)), 9);
        assert_eq!(go("up", Some(2)), 2);
        assert_eq!(go("right", Some(12)), 12);
        assert_eq!(go("home", Some(11)), 0);
        assert_eq!(go("left", Some(0)), 0);
        assert_eq!(go("end", None), 12);
        let big = layout(300, 3);
        assert_eq!(next_tile("pagedown", None, 0..9, &big, 300), 6);
        assert_eq!(next_tile("pageup", Some(6), 6..15, &big, 300), 0);
        assert_eq!(next_tile("pagedown", Some(6), 6..9, &layout(10, 3), 10), 9);
        // Nothing to move to, and a cursor the list has outgrown.
        assert_eq!(next_tile("down", None, 0..0, &layout(0, 3), 0), 0);
        assert_eq!(next_tile("down", Some(40), 6..13, &small, 13), 12);
    }
}
