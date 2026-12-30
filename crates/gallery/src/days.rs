//! Group the collection under month and day headings. Every height is known up
//! front, so only the bands on screen are built, however many clips there are.
use crate::{Gallery, collection::Collection, theme::*};
use chrono::{Datelike, NaiveDate};
use gpui::{
    Context, Div, FontWeight, IntoElement, ObjectFit, ScrollHandle, img, point, prelude::*, px, rgb,
};
use std::ops::Range;

pub(super) const MONTH: f32 = 46.;
pub(super) const DAY: f32 = 30.;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Kind {
    /// The first clip of the month.
    Month(usize),
    /// A day's own line in the list view.
    Day(usize),
    /// Clips side by side. `headed` leaves room above for a new day's label.
    Clips { clips: Range<usize>, headed: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Band {
    pub kind: Kind,
    pub top: f32,
    pub height: f32,
}

#[derive(Default)]
pub(super) struct Layout {
    pub bands: Vec<Band>,
    pub height: f32,
}

impl Layout {
    /// Grid rows carry the day above its first tile. The single-column list
    /// gives each day a line instead.
    pub fn new(
        dates: impl Iterator<Item = NaiveDate>,
        columns: usize,
        row: f32,
        list: bool,
    ) -> Self {
        let mut layout = Self::default();
        let mut previous: Option<NaiveDate> = None;
        let mut current: Option<(Range<usize>, bool)> = None;
        for (i, date) in dates.enumerate() {
            let new_day = previous != Some(date);
            let new_month =
                previous.is_none_or(|p| (p.year(), p.month()) != (date.year(), date.month()));
            previous = Some(date);
            if let Some((clips, headed)) = &mut current
                && !new_month
                && clips.len() < columns
                && !list
            {
                clips.end = i + 1;
                *headed |= new_day;
                continue;
            }
            layout.close(current.take(), row);
            if new_month {
                layout.push(Kind::Month(i), MONTH);
            }
            if new_day && list {
                layout.push(Kind::Day(i), DAY);
            }
            current = Some((i..i + 1, new_day && !list));
        }
        layout.close(current, row);
        layout
    }

    fn close(&mut self, row: Option<(Range<usize>, bool)>, height: f32) {
        if let Some((clips, headed)) = row {
            let height = height + if headed { DAY } else { 0. };
            self.push(Kind::Clips { clips, headed }, height);
        }
    }

    fn push(&mut self, kind: Kind, height: f32) {
        self.bands.push(Band {
            kind,
            top: self.height,
            height,
        });
        self.height += height;
    }

    pub fn visible(&self, top: f32, bottom: f32) -> &[Band] {
        let start = self.bands.partition_point(|b| b.top + b.height <= top);
        let end = self.bands.partition_point(|b| b.top < bottom);
        &self.bands[start..end.max(start)]
    }

    fn band(&self, clip: usize) -> Option<usize> {
        let at = self.bands.partition_point(|band| match &band.kind {
            Kind::Month(i) | Kind::Day(i) => *i <= clip,
            Kind::Clips { clips, .. } => clips.start <= clip,
        });
        at.checked_sub(1)
    }

    /// The space a clip needs on screen, including headings directly above it.
    fn extent(&self, clip: usize) -> Option<(f32, f32)> {
        let at = self.band(clip)?;
        let mut first = at;
        while first > 0 && !matches!(self.bands[first - 1].kind, Kind::Clips { .. }) {
            first -= 1;
        }
        let band = &self.bands[at];
        Some((self.bands[first].top, band.top + band.height))
    }

    /// Scroll as little as possible to show a clip, or put it at the top.
    pub fn reveal(&self, clip: usize, scroll: f32, viewport: f32, to_top: bool) -> f32 {
        let Some((top, bottom)) = self.extent(clip) else {
            return 0.;
        };
        let target = if to_top || top < scroll || bottom - top > viewport {
            top
        } else if bottom > scroll + viewport {
            bottom - viewport
        } else {
            scroll
        };
        self.clamp(target, viewport)
    }

    pub fn clamp(&self, scroll: f32, viewport: f32) -> f32 {
        scroll.clamp(0., (self.height - viewport).max(0.))
    }

    /// How many rows these clips take up.
    pub fn rows(&self, clips: &Range<usize>) -> usize {
        let starts = |band: &&Band| match &band.kind {
            Kind::Clips { clips: row, .. } => clips.contains(&row.start),
            _ => false,
        };
        self.bands.iter().filter(starts).count()
    }

    /// Move by whole rows, keeping the column where the new row is long enough.
    pub fn step(&self, clip: usize, rows: isize) -> usize {
        let is_row = |band: &&Band| matches!(band.kind, Kind::Clips { .. });
        let range = |band: &Band| match &band.kind {
            Kind::Clips { clips, .. } => clips.clone(),
            _ => unreachable!("only rows are kept"),
        };
        let Some(at) = self.band(clip) else {
            return clip;
        };
        let column = clip - range(&self.bands[at]).start;
        let distance = rows.unsigned_abs();
        let target = if rows < 0 {
            self.bands[..at]
                .iter()
                .rev()
                .filter(is_row)
                .take(distance)
                .last()
        } else {
            self.bands[at + 1..]
                .iter()
                .filter(is_row)
                .take(distance)
                .last()
        };
        target.map_or(clip, |band| {
            let row = range(band);
            (row.start + column).min(row.end - 1)
        })
    }
}

/// Clips and full rows inside the viewport.
pub(super) fn clips(bands: &[Band]) -> Range<usize> {
    let mut rows = bands.iter().filter_map(|band| match &band.kind {
        Kind::Clips { clips, .. } => Some(clips),
        _ => None,
    });
    let Some(first) = rows.next() else {
        return 0..0;
    };
    first.start..rows.next_back().unwrap_or(first).end
}

pub(super) fn scroll_top(handle: &ScrollHandle) -> f32 {
    f32::from(-handle.offset().y)
}

pub(super) fn scroll_to(handle: &ScrollHandle, top: f32) {
    handle.set_offset(point(px(0.), px(-top)));
}

/// Consecutive clips recorded on the same day within a row.
pub(super) fn runs(clips: Range<usize>, day: impl Fn(usize) -> NaiveDate) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = vec![];
    for i in clips {
        match runs.last_mut() {
            Some(run) if day(run.start) == day(i) => run.end = i + 1,
            _ => runs.push(i..i + 1),
        }
    }
    runs
}

/// Distinct games on the day that starts at `first`, in the order shown.
fn games(clips: &Collection, first: usize) -> Vec<&str> {
    let day = clips.day(first);
    let mut games = vec![];
    for i in (first..clips.len()).take_while(|&i| clips.day(i) == day) {
        if let Some(game) = clips.game(i)
            && !games.contains(&game)
        {
            games.push(game);
        }
    }
    games
}

impl Gallery {
    pub(super) fn month_heading(&self, first: usize) -> Div {
        row().size_full().pt(px(6.)).child(
            title(self.clips.day(first).format("%B %Y").to_string())
                .text_size(px(18.))
                .line_height(px(24.))
                .font_weight(FontWeight::BOLD),
        )
    }

    pub(super) fn day_heading(&self, first: usize) -> Div {
        let games = games(&self.clips, first);
        row()
            .w_full()
            .h(px(DAY))
            .pb(px(6.))
            .gap(px(9.))
            .overflow_hidden()
            .whitespace_nowrap()
            .child(
                title(self.clips.day(first).format("%B %-d").to_string())
                    .flex_shrink_0()
                    .text_size(px(15.)),
            )
            .when_some(games.first().copied(), |r, game| {
                r.child(
                    row()
                        .min_w(px(0.))
                        .gap(px(6.))
                        .when(games.len() == 1, |r| r.child(self.game_icon(game, 16.)))
                        .child(muted(games.join(", ")).min_w(px(0.)).truncate()),
                )
            })
    }

    /// The game's own icon once Reclip has seen it run, or a controller.
    pub(super) fn game_icon(&self, game: &str, size: f32) -> gpui::AnyElement {
        match self.icons.get(game) {
            Some((_, picture)) => img(picture.clone())
                .size(px(size))
                .flex_shrink_0()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => icon(Icon::Gamepad, size)
                .text_color(rgb(MUTED))
                .into_any_element(),
        }
    }

    /// Keep the uploaded image while a game's icon stays the same.
    pub(super) fn keep_icons(
        &mut self,
        loaded: Vec<(String, reclip_core::icons::GameIcon)>,
        cx: &mut Context<Self>,
    ) {
        for (game, icon) in loaded {
            if self.icons.get(&game).is_some_and(|(old, _)| *old == icon) {
                continue;
            }
            let Some(picture) = crate::workers::pixels(icon.width, icon.height, icon.bgra.clone())
            else {
                continue;
            };
            if let Some((_, old)) = self.icons.insert(game, (icon, picture)) {
                cx.drop_image(old, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, month, day).unwrap()
    }

    fn rows(layout: &Layout) -> Vec<(Range<usize>, bool)> {
        let rows = layout.bands.iter().filter_map(|band| match &band.kind {
            Kind::Clips { clips, headed } => Some((clips.clone(), *headed)),
            _ => None,
        });
        rows.collect()
    }

    // December has 5 clips over two days, then two in November.
    fn dates() -> Vec<NaiveDate> {
        [
            (12, 29),
            (12, 29),
            (12, 29),
            (12, 29),
            (12, 5),
            (11, 24),
            (11, 23),
        ]
        .map(|(m, d)| date(m, d))
        .into()
    }

    #[test]
    fn days_share_rows_and_months_start_new_ones() {
        let layout = Layout::new(dates().into_iter(), 3, 200., false);
        assert_eq!(rows(&layout), [(0..3, true), (3..5, true), (5..7, true)]);
        let months: Vec<_> = layout
            .bands
            .iter()
            .filter(|b| matches!(b.kind, Kind::Month(_)))
            .map(|b| b.top)
            .collect();
        let row = 200. + DAY;
        assert_eq!(months, [0., MONTH + 2. * row]);
        assert_eq!(layout.height, 2. * MONTH + 3. * row);
        // A row that only continues a day needs no space for a label.
        let layout = Layout::new(dates().into_iter().take(4), 2, 200., false);
        assert_eq!(rows(&layout), [(0..2, true), (2..4, false)]);
        assert_eq!(layout.height, MONTH + DAY + 400.);
        assert_eq!(runs(3..5, |i| dates()[i]), [3..4, 4..5]);

        let list = Layout::new(dates().into_iter(), 1, 72., true);
        assert_eq!(rows(&list).len(), 7);
        assert_eq!(list.height, 2. * MONTH + 4. * DAY + 7. * 72.);
        let empty = Layout::new(std::iter::empty(), 3, 200., false);
        assert!(empty.bands.is_empty() && empty.visible(0., 900.).is_empty());
        assert_eq!(empty.reveal(0, 0., 900., false), 0.);
    }

    #[test]
    fn a_long_history_builds_one_screen_and_covers_every_clip() {
        let days = (0..12_000).map(|i| date(12, 31) - chrono::Days::new(i / 7));
        let layout = Layout::new(days, 4, 250., false);
        let mut seen = 0;
        for pair in layout.bands.windows(2) {
            assert_eq!(pair[0].top + pair[0].height, pair[1].top);
        }
        for (clips, _) in rows(&layout) {
            assert!(clips.start == seen && (1..=4).contains(&clips.len()));
            seen = clips.end;
        }
        assert_eq!(seen, 12_000);
        for top in [0., 1234.5, layout.height / 2., layout.height - 900.] {
            let bands = layout.visible(top, top + 900.);
            assert!((3..=10).contains(&bands.len()));
            assert!(bands[0].top <= top);
            let last = bands.last().unwrap();
            assert!(last.top + last.height >= (top + 900.).min(layout.height) - 1.);
        }
    }

    #[test]
    fn revealing_a_clip_includes_its_headings_and_stays_in_range() {
        let layout = Layout::new(dates().into_iter(), 3, 200., false);
        assert_eq!(layout.reveal(2, 100., 400., false), 0.);
        // The last month's heading comes along with its first row.
        let month = MONTH + 2. * (200. + DAY);
        assert_eq!(layout.reveal(6, 0., 400., false), layout.height - 400.);
        assert_eq!(layout.reveal(5, layout.height, 250., false), month);
        assert_eq!(layout.reveal(4, 0., 300., true), MONTH + 200. + DAY);
        // An already visible clip stays put.
        assert_eq!(layout.reveal(3, 120., 600., false), 120.);
        assert_eq!(layout.clamp(9_999., 400.), layout.height - 400.);
        assert_eq!(layout.clamp(50., 9_999.), 0.);
    }

    #[test]
    fn stepping_keeps_the_column_across_uneven_rows() {
        let layout = Layout::new(dates().into_iter(), 3, 200., false);
        assert_eq!(layout.step(2, 1), 4);
        assert_eq!(layout.step(1, 1), 4);
        assert_eq!(layout.step(4, 1), 6);
        assert_eq!(layout.step(6, -1), 4);
        assert_eq!(layout.step(5, -2), 0);
        assert_eq!(layout.step(6, 1), 6);
        assert_eq!(layout.step(1, -1), 1);
        assert_eq!(layout.step(0, 99), 5);
    }
}
