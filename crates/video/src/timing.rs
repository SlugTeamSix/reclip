use std::collections::VecDeque;

use anyhow::{Context, Result, ensure};

use crate::EncoderSettings;

pub(crate) const SECOND: u64 = 10_000_000;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    /// Fit a rectangle into an NV12 surface. Width, height and the offsets
    /// used for subsequent centering must be even for 4:2:0 chroma.
    pub fn fit(self, bounds: Self) -> Self {
        let scale = (bounds.width as f64 / self.width as f64)
            .min(bounds.height as f64 / self.height as f64);
        let even = |n: u32| ((f64::from(n) * scale / 2.).round() as u32 * 2).max(2);
        Self {
            width: even(self.width),
            height: even(self.height),
        }
    }

    pub fn offset_in(self, canvas: Self) -> (u32, u32) {
        (
            ((canvas.width - self.width) / 2) & !1,
            ((canvas.height - self.height) / 2) & !1,
        )
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Format {
    pub size: Size,
    pub fps: u32,
    pub bitrate: u32,
}

impl Format {
    pub fn for_window(size: Size, requested: EncoderSettings, hardware: bool) -> Self {
        let max_width = if hardware { 3840 } else { 1280 };
        let max_height = requested.max_height.min(if hardware { 2160 } else { 720 });
        let mut canvas = size.fit(Size {
            width: size.width.min(max_width) & !1,
            height: size.height.min(max_height) & !1,
        });
        // Tiny or narrow windows still need to satisfy the H.264 encoder's
        // minimum frame size. The video processor fills any bars with black.
        canvas.width = canvas.width.max(128);
        canvas.height = canvas.height.max(128);
        Self {
            size: canvas,
            fps: if hardware {
                requested.fps
            } else {
                requested.fps.min(30)
            },
            bitrate: if hardware {
                requested.bitrate
            } else {
                requested.bitrate.min(5_000_000)
            },
        }
    }

    pub fn frame_ticks(self) -> u64 {
        SECOND / u64::from(self.fps)
    }
}

/// Select one capture per target frame interval. Derive the slot from the
/// absolute clock so a 144 Hz game doesn't collapse to 48 fps at a 60 fps cap.
/// Keep the actual capture PTS, including gaps on minimize or overload.
pub(crate) struct Cadence {
    fps: u64,
    origin: Option<u64>,
    next_slot: u64,
}

impl Cadence {
    pub fn new(fps: u32) -> Self {
        Self {
            fps: u64::from(fps),
            origin: None,
            next_slot: 0,
        }
    }

    pub fn accept(&mut self, qpc: u64) -> bool {
        let delta = qpc.saturating_sub(*self.origin.get_or_insert(qpc));
        // Allow slight jitter around a target refresh boundary.
        let slot = (delta * self.fps + SECOND / 8) / SECOND;
        if slot < self.next_slot {
            return false;
        }
        self.next_slot = slot + 1;
        true
    }
}

/// Match asynchronous outputs to the original compositor timestamps. Some
/// drivers quantize the sample clock, omit it, or silently skip an input.
/// Only non-reordering streams are accepted, so FIFO is safe when the driver
/// omits a timestamp. Bound the queue even if a faulty MFT consumes endlessly.
#[derive(Default)]
pub(crate) struct Timeline {
    origin: Option<u64>,
    pending: VecDeque<u64>,
    previous: Option<i64>,
}

impl Timeline {
    /// Only accepted inputs advance the encoder clock or enter the output FIFO.
    pub fn submit(&mut self, qpc: u64, send: impl FnOnce(i64) -> Result<bool>) -> Result<bool> {
        ensure!(self.pending.len() < 128, "Too many H.264 frames in flight");
        let origin = self.origin.unwrap_or(qpc);
        let ticks = qpc
            .checked_sub(origin)
            .context("Capture clock moved backwards")?
            .try_into()?;
        let accepted = send(ticks)?;
        if accepted {
            self.origin = Some(origin);
            self.pending.push_back(qpc);
        }
        Ok(accepted)
    }

    pub fn receive(&mut self, offset: Option<i64>) -> Result<u64> {
        if let Some(t) = offset.filter(|t| *t >= 0) {
            ensure!(
                self.previous.is_none_or(|prev| t > prev),
                "The encoder reordered H.264 frames"
            );
            self.previous = Some(t);
            let candidate = self
                .origin
                .and_then(|origin| origin.checked_add(t as u64))
                .context("Invalid H.264 timestamp")?;
            if let Some(skipped) = self
                .pending
                .iter()
                .position(|&qpc| qpc.abs_diff(candidate) < SECOND / 1000)
            {
                self.pending.drain(..skipped);
            }
        }
        self.pending
            .pop_front()
            .context("H.264 output arrived before input")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: EncoderSettings = EncoderSettings {
        max_height: 1080,
        fps: 60,
        bitrate: 12_000_000,
    };

    #[test]
    fn maps_quantized_missing_and_skipped_timestamps_to_capture_qpc() {
        let mut t = Timeline::default();
        let base = 10_234_567_890;
        for delta in [0, 166_666, 333_333, 500_000, 666_666] {
            t.submit(base + delta, |ticks| {
                assert_eq!(ticks, delta as i64);
                Ok(true)
            })
            .unwrap();
        }
        assert_eq!(t.receive(Some(0)).unwrap(), base);
        assert_eq!(t.receive(Some(166_000)).unwrap(), base + 166_666);
        assert_eq!(t.receive(Some(500_000)).unwrap(), base + 500_000);
        assert_eq!(t.receive(None).unwrap(), base + 666_666);
        assert!(t.receive(None).is_err());
    }

    #[test]
    fn rejects_reordering_and_locks_down_a_stalled_clock() {
        let mut t = Timeline::default();
        for n in 0..128 {
            t.submit(n * 333_333, |_| Ok(true)).unwrap();
        }
        assert!(t.submit(128 * 333_333, |_| Ok(true)).is_err());
        assert_eq!(t.receive(Some(333_333)).unwrap(), 333_333);
        assert!(t.receive(Some(0)).is_err());
    }

    #[test]
    fn rejected_inputs_never_steal_the_next_output_timestamp() {
        let mut timeline = Timeline::default();
        let base = 50 * SECOND;
        assert!(!timeline.submit(base, |_| Ok(false)).unwrap());
        timeline
            .submit(base + SECOND, |ticks| {
                assert_eq!(ticks, 0);
                Ok(true)
            })
            .unwrap();
        assert!(!timeline.submit(base + 2 * SECOND, |_| Ok(false)).unwrap());
        timeline
            .submit(base + 3 * SECOND, |ticks| {
                assert_eq!(ticks, 2 * SECOND as i64);
                Ok(true)
            })
            .unwrap();
        assert_eq!(timeline.receive(None).unwrap(), base + SECOND);
        assert_eq!(timeline.receive(None).unwrap(), base + 3 * SECOND);
        assert!(timeline.receive(None).is_err());
    }

    #[test]
    fn limits_software_work_without_upscaling_regular_windows() {
        let game = Size {
            width: 3840,
            height: 2160,
        };
        let hw = Format::for_window(game, SETTINGS, true);
        assert_eq!(
            hw.size,
            Size {
                width: 1920,
                height: 1080
            }
        );
        assert_eq!(hw.frame_ticks(), 166666);
        let cpu = Format::for_window(game, SETTINGS, false);
        assert_eq!(
            cpu.size,
            Size {
                width: 1280,
                height: 720
            }
        );
        assert_eq!((cpu.fps, cpu.bitrate), (30, 5_000_000));
        let small = Size {
            width: 741,
            height: 437,
        };
        let scaled = Format::for_window(small, SETTINGS, true).size;
        assert!(scaled.width <= small.width && scaled.height <= small.height);
        assert_eq!((scaled.width % 2, scaled.height % 2), (0, 0));
    }

    #[test]
    fn letterbox_after_resize() {
        let bounds = Size {
            width: 1920,
            height: 1080,
        };
        let game = Size {
            width: 800,
            height: 600,
        };
        assert_eq!(
            game.fit(bounds),
            Size {
                width: 1440,
                height: 1080
            }
        );
        assert_eq!(
            bounds.fit(game),
            Size {
                width: 800,
                height: 450
            }
        );
        let thin = Size {
            width: 16384,
            height: 4,
        };
        assert_eq!(
            thin.fit(bounds),
            Size {
                width: 1920,
                height: 2
            }
        );
    }

    #[test]
    fn fractional_refresh_rates_do_not_accumulate_drift() {
        for source_fps in [60, 100, 120, 144, 165, 240, 360] {
            let mut c = Cadence::new(60);
            let count = (0..source_fps * 60)
                .filter(|n| c.accept(7_000_000_000 + n * SECOND / source_fps))
                .count();
            assert_eq!(count, 3600, "source rate {source_fps}");
        }
    }

    #[test]
    fn skips_duplicates_and_allows_a_long_pause() {
        let mut c = Cadence::new(30);
        assert!(c.accept(100));
        assert!(!c.accept(100));
        assert!(!c.accept(99));
        assert!(c.accept(200 * SECOND));
        assert!(!c.accept(200 * SECOND + 1));
        assert!(c.accept(201 * SECOND));
    }
}
