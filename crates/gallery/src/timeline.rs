//! The end time is exclusive. The trim region always covers at least one
//! frame, even with short clips or when the handles overlap on screen.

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

    pub fn fraction(&self, ms: u64) -> f32 {
        ms.min(self.duration) as f32 / self.duration.max(1) as f32
    }

    pub fn time_at(&self, fraction: f32) -> u64 {
        (self.duration as f64 * f64::from(fraction.clamp(0., 1.))).round() as u64
    }

    pub fn hit(&self, x: f32, width: f32) -> Marker {
        let left = (self.fraction(self.start) * width - x).abs();
        let right = (self.fraction(self.end) * width - x).abs();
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
            // Keep a signed step count relative to the trim start. Adding
            // rounded frame durations would drift by a frame per second at 60 fps.
            let elapsed = self.position as f64 - self.start as f64;
            let current = (elapsed / self.frame_period).round();
            let next = current + if forward { 1. } else { -1. };
            let ms = self.start as f64 + next * self.frame_period;
            self.position = (ms.round() as u64).min(self.duration);
        }
    }
}

/// Choose whole time divisions with room for the labels, independent of FPS.
/// The recording presets use 5, 10 and 20 second intervals at desktop width.
pub fn tick_step(duration: u64, compact: bool) -> u64 {
    let min_step = duration.div_ceil(if compact { 6 } else { 8 });
    [
        1, 2, 5, 10, 20, 50, 100, 200, 500, 1_000, 2_000, 5_000, 10_000, 15_000, 20_000, 30_000,
        60_000, 120_000, 300_000, 600_000, 1_800_000,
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
    format!("{:02}:{:02}", ms / 60_000, ms / 1000 % 60)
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
        assert_eq!(t.hit(498., 1000.), Marker::In);
        assert_eq!(t.hit(502., 1000.), Marker::Out);
        t.reset();
        assert_eq!(t.hit(500., 1000.), Marker::Head);
    }

    #[test]
    fn seeking_is_bounded_and_frame_step_uses_source_rate() {
        let mut t = Timeline::new(30_000, 59.94);
        t.apply(Marker::Out, 20_000);
        t.apply(Marker::In, 2_500);
        t.step(true, false);
        assert_eq!(t.position, 2517);
        t.step(false, true);
        assert_eq!(t.position, 1517);
        t.apply(Marker::Head, t.time_at(2.));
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
        assert_eq!(t.position, 967);
        t.apply(Marker::In, t.position);
        assert_eq!((t.start, t.end), (967, 10_000));
        assert!(!t.restart_on_play());
        t.apply(Marker::Head, 11_000);
        assert!(t.restart_on_play());
        t.apply(Marker::Out, t.position);
        assert_eq!((t.start, t.end), (967, 11_000));
        t.apply(Marker::Head, 500);
        t.step(false, true);
        assert_eq!(t.position, 0);
    }

    #[test]
    fn frame_steps_do_not_accumulate_rounding_error() {
        let mut t = Timeline::new(120_000, 60.);
        for _ in 0..60 {
            t.step(true, false);
        }
        assert_eq!(t.position, 1000);
        for _ in 0..60 {
            t.step(false, false);
        }
        assert_eq!(t.position, 0);
        t.apply(Marker::Out, 42_000);
        assert!(t.restart_on_play());
    }

    #[test]
    fn duration_and_size_labels_handle_boundaries() {
        assert_eq!(precise(61_987), "01:01.98");
        assert_eq!(file_size(1_250_000_000), "1.25 GB");
        assert_eq!(file_size(500_000), "500 KB");
        assert_eq!(buffer_seconds(-1.), 20);
        assert_eq!(buffer_seconds(0.5), 70);
        assert_eq!(buffer_seconds(1.5), 120);
    }
}
