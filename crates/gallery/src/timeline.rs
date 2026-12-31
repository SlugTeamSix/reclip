//! The end time is exclusive. The trim region always covers at least one
//! frame, even with short clips or when the handles overlap on screen.

use std::collections::VecDeque;

use reclip_core::{MAX_SECONDS, MIN_SECONDS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    In,
    Out,
    Head,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Timeline {
    pub duration: u64,
    pub start: u64,
    pub end: u64,
    pub position: u64,
    frame: u64,
    frame_period: f64,
}

/// The part of the clip that the timeline shows. Long recordings need a closer
/// look to trim them with the mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub from: u64,
    pub to: u64,
}

impl View {
    /// Closer than this, frames are easier to reach with the arrow keys.
    const CLOSEST: u64 = 2_000;

    pub fn whole(duration: u64) -> Self {
        Self {
            from: 0,
            to: duration,
        }
    }

    pub fn span(&self) -> u64 {
        self.to - self.from
    }

    pub fn contains(&self, ms: u64) -> bool {
        (self.from..=self.to).contains(&ms)
    }

    /// Outside 0 to 1 for a time that isn't shown.
    pub fn offset(&self, ms: u64) -> f32 {
        ((ms as f64 - self.from as f64) / self.span().max(1) as f64) as f32
    }

    pub fn fraction(&self, ms: u64) -> f32 {
        self.offset(ms).clamp(0., 1.)
    }

    pub fn time_at(&self, fraction: f32) -> u64 {
        self.from + (self.span() as f64 * f64::from(fraction.clamp(0., 1.))).round() as u64
    }

    fn place(&mut self, from: f64, span: u64, duration: u64) {
        self.from = (from.max(0.).round() as u64).min(duration - span);
        self.to = self.from + span;
    }

    /// Keep `around` where it is on screen while everything else moves.
    pub fn zoom(&mut self, factor: f64, around: u64, duration: u64) {
        let around = around.clamp(self.from, self.to);
        let place = f64::from(self.fraction(around));
        let closest = Self::CLOSEST.min(duration) as f64;
        let span = (self.span() as f64 / factor).clamp(closest, duration as f64) as u64;
        self.place(around as f64 - place * span as f64, span, duration);
    }

    /// Move sideways by a part of what is shown.
    pub fn pan(&mut self, part: f64, duration: u64) {
        let span = self.span();
        self.place(self.from as f64 + part * span as f64, span, duration);
    }

    /// Turn the page once the playhead leaves it.
    pub fn reveal(&mut self, ms: u64, duration: u64) {
        if !self.contains(ms) {
            let span = self.span();
            self.place(ms as f64 - span as f64 * 0.1, span, duration);
        }
    }
}

/// The closest bookmark in a direction. Pressing back again during playback
/// skips the one that was just left.
pub fn next_bookmark(list: &[u64], position: u64, forward: bool, playing: bool) -> Option<u64> {
    if forward {
        list.iter().copied().find(|&ms| ms > position)
    } else {
        let before = position.saturating_sub(if playing { 1_500 } else { 0 });
        list.iter().rev().copied().find(|&ms| ms < before)
    }
}

/// A history belongs to one clip. Record the original range once per
/// gesture, even if the user drags a handle across hundreds of frames.
#[derive(Clone, Default)]
pub struct History {
    undo: VecDeque<Timeline>,
    redo: Vec<Timeline>,
}

impl History {
    const LIMIT: usize = 20;

    pub fn is_empty(&self) -> bool {
        self.undo.is_empty() && self.redo.is_empty()
    }

    pub fn record(&mut self, before: Timeline, after: Timeline) {
        if before.start == after.start && before.end == after.end {
            return;
        }
        if self.undo.len() == Self::LIMIT {
            self.undo.pop_front();
        }
        self.undo.push_back(before);
        self.redo.clear();
    }

    pub fn undo(&mut self, current: Timeline) -> Option<Timeline> {
        let previous = self.undo.pop_back()?;
        self.redo.push(current);
        Some(previous)
    }

    pub fn redo(&mut self, current: Timeline) -> Option<Timeline> {
        let next = self.redo.pop()?;
        self.undo.push_back(current);
        Some(next)
    }
}

impl Timeline {
    pub fn new(duration: u64, fps: f64) -> Self {
        let frame_period = if (0.01..=1000.).contains(&fps) {
            1000. / fps
        } else {
            1000. / 30.
        };
        Self {
            duration,
            start: 0,
            end: duration,
            position: 0,
            frame: (frame_period.round() as u64).min(duration),
            frame_period,
        }
    }

    pub fn length(&self) -> u64 {
        self.end - self.start
    }

    /// Use the same hundredths shown on the two handles so their displayed
    /// difference agrees with the duration. Export keeps millisecond precision.
    pub fn duration_label(&self) -> String {
        let ticks = self.end / 10 - self.start / 10;
        if ticks == 0 && self.length() != 0 {
            return "<0.01 s".into();
        }
        if ticks >= 6_000 {
            return precise(ticks * 10);
        }
        format!("{}.{:02} s", ticks / 100, ticks % 100)
    }

    pub fn fraction(&self, ms: u64) -> f32 {
        ms.min(self.duration) as f32 / self.duration.max(1) as f32
    }

    pub fn hit(&self, view: View, x: f32, width: f32) -> Marker {
        let left = (view.offset(self.start) * width - x).abs();
        let right = (view.offset(self.end) * width - x).abs();
        match (left <= 12., right <= 12.) {
            (false, false) => Marker::Head,
            (_, true) if right < left => Marker::Out,
            _ => Marker::In,
        }
    }

    pub fn reset(&mut self) {
        self.start = 0;
        self.end = self.duration;
        self.position = 0;
    }

    pub fn apply(&mut self, marker: Marker, ms: u64) {
        self.position = match marker {
            Marker::In => {
                self.start = ms.min(self.end - self.frame);
                self.start
            }
            Marker::Out => {
                self.end = ms.clamp(self.start + self.frame, self.duration);
                self.end - self.frame
            }
            Marker::Head => ms.min(self.duration),
        };
    }

    pub fn restart_on_play(&self) -> bool {
        self.position < self.start || self.position >= self.end.saturating_sub(self.frame)
    }

    /// Paused scrubbing can inspect and recover frames outside the selection.
    /// Only playback and export are limited by the in and out points.
    pub fn step(&mut self, forward: bool, coarse: bool) {
        if coarse {
            self.position = if forward {
                self.position.saturating_add(1000).min(self.duration)
            } else {
                self.position.saturating_sub(1000)
            };
        } else if self.duration > 0 {
            // Count whole frames. Adding rounded frame durations would drift
            // by a frame per second at 60 fps. Aim for the middle of a frame.
            // Its edge, in whole milliseconds, can still show the previous
            // picture, and recorded frames arrive slightly early or late.
            // The small addition keeps an exact frame time on its own frame.
            let current = (self.position as f64 / self.frame_period + 1e-6).floor();
            let next = current + if forward { 1. } else { -1. };
            let ms = if next < 1. {
                0.
            } else {
                (next + 0.5) * self.frame_period
            };
            self.position = (ms as u64).min(self.duration);
        }
    }
}

/// Choose whole time divisions with room for the labels, independent of FPS.
/// The recording presets use 5, 10 and 20 second intervals at desktop width.
pub fn tick_step(duration: u64, compact: bool) -> u64 {
    let min_step = duration.div_ceil(if compact { 6 } else { 8 });
    [
        1, 2, 5, 10, 20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 15_000, 20_000, 30_000,
        60_000, 120_000, 300_000, 600_000, 1_800_000, 3_600_000,
    ]
    .into_iter()
    .find(|&step| step >= min_step)
    .unwrap_or(min_step)
}

pub fn tick_label(ms: u64, step: u64) -> String {
    if step < 100 {
        format!("{}.{:03}", clock(ms), ms % 1000)
    } else if step < 1000 {
        format!("{}.{}", clock(ms), ms / 100 % 10)
    } else {
        clock(ms)
    }
}

pub fn buffer_seconds(fraction: f32) -> u32 {
    MIN_SECONDS + (fraction.clamp(0., 1.) * (MAX_SECONDS - MIN_SECONDS) as f32).round() as u32
}

pub fn clock(ms: u64) -> String {
    let (minutes, seconds) = (ms / 60_000, ms / 1000 % 60);
    if minutes < 60 {
        format!("{minutes:02}:{seconds:02}")
    } else {
        format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
    }
}

pub fn precise(ms: u64) -> String {
    format!("{}.{:02}", clock(ms), ms / 10 % 100)
}

pub fn file_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1e9)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else {
        format!("{} KB", bytes.div_ceil(1000))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_a_whole_drag_and_branch_after_a_reset() {
        let mut history = History::default();
        let mut trim = Timeline::new(20_000, 60.);
        trim.apply(Marker::Head, 5010);
        let before = trim;
        for start in 100..5100 {
            trim.apply(Marker::In, start);
        }
        history.record(before, trim);
        trim = history.undo(trim).unwrap();
        assert_eq!((trim.start, trim.position), (0, 5010));
        assert!(history.undo(trim).is_none());
        let old = trim;
        trim.apply(Marker::Head, 2000);
        history.record(old, trim);
        trim = history.redo(trim).unwrap();
        assert_eq!((trim.start, trim.position), (5099, 5099));
        let before = trim;
        trim.reset();
        history.record(before, trim);
        trim = history.undo(trim).unwrap();
        assert_eq!(trim.start, before.start);
        trim.apply(Marker::Out, 8000);
        history.record(before, trim);
        assert!(history.redo(trim).is_none());
    }

    #[test]
    fn trim_history_stays_bounded() {
        let mut history = History::default();
        let mut current = Timeline::new(15_000, 30.);
        for start in 1..=100 {
            let before = current;
            current.apply(Marker::In, start);
            history.record(before, current);
        }
        while let Some(previous) = history.undo(current) {
            current = previous;
        }
        assert_eq!(current.start, 100 - History::LIMIT as u64);
        while let Some(next) = history.redo(current) {
            current = next;
        }
        assert_eq!(current.start, 100);
    }

    #[test]
    fn ruler_ticks_stay_readable_for_short_and_long_clips() {
        assert_eq!(tick_step(12_000, false), 2_000);
        assert_eq!(tick_step(30_000, true), 5_000);
        assert_eq!(tick_step(120_000, true), 20_000);
        assert_eq!(tick_label(90_000, 15_000), "01:30");
        assert_eq!(tick_label(100, 100), "00:00.1");
        assert_eq!(tick_label(45, 5), "00:00.045");
        for duration in [0, 1, 22, 890, 29_011, 150_000, 13_555_000, u64::MAX] {
            for compact in [true, false] {
                let step = tick_step(duration, compact);
                assert!(step > 0);
                assert!(duration / step <= if compact { 6 } else { 8 });
            }
        }
    }

    #[test]
    fn crossing_handles_keep_a_previewable_frame() {
        for (duration, fps) in [(0, 0.), (3, 30.), (30_000, 60.), (120_000, f64::NAN)] {
            let mut t = Timeline::new(duration, fps);
            for marker in [Marker::In, Marker::Out] {
                for ms in [10, 0, duration / 2, u64::MAX, duration, 1] {
                    t.apply(marker, ms);
                    assert!(t.start <= t.position && t.position <= t.end);
                    assert!(t.end <= duration && t.length() >= t.frame);
                }
            }
            t.reset();
            assert_eq!((t.start, t.end), (0, duration));
        }
    }

    #[test]
    fn overlapping_handles_still_select_the_nearest_one() {
        let mut t = Timeline::new(120_000, 60.);
        t.apply(Marker::In, 59_000);
        t.apply(Marker::Out, 61_000);
        let mut view = View::whole(120_000);
        assert_eq!(t.hit(view, 498., 1000.), Marker::In);
        assert_eq!(t.hit(view, 502., 1000.), Marker::Out);
        // A closer look moves them apart, and hides what is outside.
        view.zoom(10., 60_000, 120_000);
        assert_eq!(
            view,
            View {
                from: 54_000,
                to: 66_000
            }
        );
        assert_eq!(t.hit(view, 498., 1000.), Marker::Head);
        assert_eq!(t.hit(view, 417., 1000.), Marker::In);
        assert_eq!(t.hit(view, 583., 1000.), Marker::Out);
        t.reset();
        assert_eq!(t.hit(view, 0., 1000.), Marker::Head);
        assert_eq!(t.hit(View::whole(120_000), 500., 1000.), Marker::Head);
    }

    #[test]
    fn zooming_keeps_the_cursor_in_place_and_stays_inside_the_clip() {
        let hour = 3_600_000;
        let mut view = View::whole(hour);
        let around = view.time_at(0.75);
        for _ in 0..30 {
            view.zoom(1.25, around, hour);
            assert!((view.fraction(around) - 0.75).abs() < 0.01);
        }
        assert!((2_000..5_000).contains(&view.span()));
        view.zoom(1000., around, hour);
        assert_eq!(view.span(), 2_000);
        view.pan(-0.5, hour);
        assert_eq!(view.span(), 2_000);
        assert!(view.contains(around - 1_500));
        view.reveal(around - 1_000, hour);
        assert!(view.contains(around - 1_500));
        view.reveal(5_000, hour);
        assert_eq!(
            view,
            View {
                from: 4_800,
                to: 6_800
            }
        );
        for (part, edge) in [(-900., 0), (9000., hour)] {
            view.pan(part, hour);
            assert!(view.contains(edge) && view.to <= hour && view.span() == 2_000);
        }
        view.reveal(hour + 9, hour);
        assert_eq!(view.to, hour);
        view.zoom(0.0001, 0, hour);
        assert_eq!(view, View::whole(hour));
        // Nothing to look closer at.
        for duration in [0, 1, 900] {
            let mut view = View::whole(duration);
            view.zoom(4., duration / 2, duration);
            view.pan(1., duration);
            assert_eq!(view, View::whole(duration));
        }
    }

    #[test]
    fn bookmarks_are_reached_in_both_directions() {
        let list = [1_000, 5_000, 9_000];
        assert_eq!(next_bookmark(&list, 0, true, false), Some(1_000));
        assert_eq!(next_bookmark(&list, 1_000, true, true), Some(5_000));
        assert_eq!(next_bookmark(&list, 9_000, true, false), None);
        assert_eq!(next_bookmark(&list, 9_000, false, false), Some(5_000));
        assert_eq!(next_bookmark(&list, 5_400, false, false), Some(5_000));
        assert_eq!(next_bookmark(&list, 5_400, false, true), Some(1_000));
        assert_eq!(next_bookmark(&list, 900, false, true), None);
        assert_eq!(next_bookmark(&[], 900, true, false), None);
    }

    #[test]
    fn seeking_is_bounded_and_frame_step_uses_source_rate() {
        let mut t = Timeline::new(30_000, 59.94);
        t.apply(Marker::Out, 20_000);
        t.apply(Marker::In, 2_500);
        t.step(true, false);
        assert_eq!(t.position, 2510);
        t.step(false, true);
        assert_eq!(t.position, 1510);
        t.apply(Marker::Head, View::whole(t.duration).time_at(2.));
        assert_eq!(t.position, 30_000);
        t.step(true, false);
        assert_eq!(t.position, 30_000);
    }

    #[test]
    fn extend_both_edges_by_scrubbing_without_resetting_the_trim() {
        let mut t = Timeline::new(12_000, 30.);
        t.apply(Marker::In, 2_000);
        t.apply(Marker::Out, 10_000);
        t.apply(Marker::Head, 1_000);
        assert!(t.restart_on_play());
        t.step(false, false);
        assert_eq!(t.position, 983);
        t.apply(Marker::In, t.position);
        assert_eq!((t.start, t.end), (983, 10_000));
        assert!(!t.restart_on_play());
        t.apply(Marker::Head, 11_000);
        assert!(t.restart_on_play());
        t.apply(Marker::Out, t.position);
        assert_eq!((t.start, t.end), (983, 11_000));
        t.apply(Marker::Head, 500);
        t.step(false, true);
        assert_eq!(t.position, 0);
    }

    #[test]
    fn frame_steps_do_not_accumulate_rounding_error() {
        let mut t = Timeline::new(120_000, 60.);
        for frame in 1..=60 {
            t.step(true, false);
            // Never close enough to an edge to show a neighboring frame.
            let into = t.position as f64 - f64::from(frame) * 1000. / 60.;
            assert!((6. ..=10.).contains(&into), "frame {frame} at {into}");
        }
        assert_eq!(t.position, 1008);
        for _ in 0..60 {
            t.step(false, false);
        }
        assert_eq!(t.position, 0);
        t.step(false, false);
        assert_eq!(t.position, 0);
        // A new selection start doesn't shift the frames.
        t.apply(Marker::In, 1008);
        t.step(true, false);
        assert_eq!(t.position, 1025);
        t.apply(Marker::In, 0);
        t.apply(Marker::Out, 42_000);
        assert!(t.restart_on_play());
    }

    #[test]
    fn displayed_selection_matches_the_handles_without_moving_the_cut() {
        let mut trim = Timeline::new(30_000, 60.);
        trim.end = 2_289;
        assert_eq!(precise(trim.end), "00:02.28");
        assert_eq!(trim.duration_label(), "2.28 s");
        trim.start = 1_019;
        trim.end = 2_280;
        assert_eq!(trim.duration_label(), "1.27 s");
        assert_eq!(trim.length(), 1_261);
        assert_eq!(Timeline::new(8, 120.).duration_label(), "<0.01 s");
    }

    #[test]
    fn duration_and_size_labels_handle_boundaries() {
        assert_eq!(precise(61_987), "01:01.98");
        assert_eq!(precise(3_723_450), "1:02:03.45");
        assert_eq!(clock(3_599_999), "59:59");
        assert_eq!(Timeline::new(59_999, 60.).duration_label(), "59.99 s");
        assert_eq!(Timeline::new(90_000, 60.).duration_label(), "01:30.00");
        assert_eq!(file_size(1_250_000_000), "1.25 GB");
        assert_eq!(file_size(500_000), "500 KB");
        assert_eq!(buffer_seconds(-1.), 20);
        assert_eq!(buffer_seconds(0.5), 70);
        assert_eq!(buffer_seconds(1.5), 120);
    }
}
