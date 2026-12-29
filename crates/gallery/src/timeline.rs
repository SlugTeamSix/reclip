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
            Marker::Head => ms.clamp(self.start, self.end),
        };
    }

    pub fn on_last_frame(&self) -> bool {
        self.position >= self.end.saturating_sub(self.frame)
    }

    pub fn step(&mut self, forward: bool, coarse: bool) {
        if coarse {
            self.position = if forward {
                self.position.saturating_add(1000).min(self.end)
            } else {
                self.position.saturating_sub(1000).max(self.start)
            };
        } else if self.duration > 0 {
            // Round only at the final conversion. Adding 17 ms each step
            // would skip an entire frame about once a second at 60 fps.
            let elapsed = self.position.saturating_sub(self.start);
            let current = (elapsed as f64 / self.frame_period).round();
            let next = (current + if forward { 1. } else { -1. }).max(0.);
            self.position = self
                .start
                .saturating_add((next * self.frame_period).round() as u64)
                .min(self.end);
        }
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
    fn crossing_handles_keep_a_previewable_frame() {
        for (duration, fps) in [(0, 0.), (3, 30.), (30_000, 60.), (120_000, f64::NAN)] {
            let mut t = Timeline::new(duration, fps);
            for marker in [Marker::In, Marker::Out, Marker::Head] {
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
        assert_eq!(t.position, 2500);
        t.apply(Marker::Head, t.time_at(2.));
        assert_eq!(t.position, 20_000);
        t.step(true, false);
        assert_eq!(t.position, 20_000);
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
        assert!(t.on_last_frame());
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
