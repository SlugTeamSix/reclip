use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};

use crate::EncoderSettings;

pub(crate) const SECOND: u64 = 10_000_000;

/// Convert a raw performance counter to the 100 ns clock WGC and WASAPI use.
pub(crate) fn qpc_ticks(counter: u64, frequency: u64) -> u64 {
    (u128::from(counter) * u128::from(SECOND) / u128::from(frequency.max(1))) as u64
}

/// Wait only at startup. Cancellation or a closed window ends the session,
/// while a timeout or driver error lets the caller try another encoder.
pub(crate) fn wait_for_input(
    timeout: Duration,
    mut running: impl FnMut() -> bool,
    mut poll: impl FnMut() -> Result<bool>,
) -> Result<bool> {
    let start = Instant::now();
    while running() {
        if poll()? {
            return Ok(running());
        }
        let remaining = timeout.saturating_sub(start.elapsed());
        ensure!(
            !remaining.is_zero(),
            "The H.264 encoder did not request input"
        );
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
    }
    Ok(false)
}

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
        let (fps, bitrate) = if hardware {
            (requested.fps, requested.bitrate)
        } else {
            (requested.fps.min(30), requested.bitrate.min(5_000_000))
        };
        // Spending the whole preset on a tiny capture can use more than
        // one bit per pixel per frame. A 0.5 bpp ceiling leaves every
        // standard preset intact, including 720p60 at 20 Mbps.
        let pixels = u64::from(canvas.width) * u64::from(canvas.height);
        let ceiling = (pixels * u64::from(fps) / 2).max(100_000);
        Self {
            size: canvas,
            fps,
            bitrate: u64::from(bitrate).min(ceiling) as u32,
        }
    }

    pub fn frame_ticks(self) -> u64 {
        SECOND / u64::from(self.fps)
    }
}

/// Notice when a window has settled at a size its recording doesn't suit. Games
/// often open in a small window that the player then maximizes.
pub(crate) struct Resize {
    seen: Size,
    since: Instant,
}

impl Resize {
    /// Dragging a border passes through many sizes. Wait for the last one.
    const SETTLE: Duration = Duration::from_secs(1);

    pub fn new(size: Size, now: Instant) -> Self {
        Self {
            seen: size,
            since: now,
        }
    }

    /// `current` is the picture size chosen for the recording and `wanted` the
    /// one this window size would get. Restarting begins a new replay, so small
    /// changes, such as hiding the title bar, only scale the picture.
    pub fn settled(&mut self, size: Size, current: Size, wanted: Size, now: Instant) -> bool {
        if size != self.seen {
            *self = Self::new(size, now);
        }
        let differs = |a: u32, b: u32| a.abs_diff(b) * 16 > a.max(b);
        (differs(current.width, wanted.width) || differs(current.height, wanted.height))
            && now.duration_since(self.since) >= Self::SETTLE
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
    fn counters_convert_to_the_capture_clock_without_overflow() {
        assert_eq!(qpc_ticks(123_456_789, SECOND), 123_456_789);
        assert_eq!(qpc_ticks(3_000_000, 3_000_000), SECOND);
        // A year of uptime on a CPU that exposes a 3 GHz counter.
        let year = 365 * 24 * 60 * 60;
        assert_eq!(
            qpc_ticks(year * 3_000_000_000, 3_000_000_000),
            year * SECOND
        );
    }

    #[test]
    fn startup_polls_for_input_before_capture_begins() {
        let mut polls = 0;
        let ready = wait_for_input(
            Duration::from_secs(2),
            || true,
            || {
                polls += 1;
                Ok(polls == 2)
            },
        )
        .unwrap();
        assert!(ready);
        assert_eq!(polls, 2);
        // An already queued request needs no sleep.
        assert!(wait_for_input(Duration::ZERO, || true, || Ok(true)).unwrap());
    }

    #[test]
    fn startup_cancellation_is_distinct_from_driver_failure() {
        assert!(!wait_for_input(Duration::ZERO, || false, || panic!("already stopped")).unwrap());
        let running = std::cell::Cell::new(true);
        let ready = wait_for_input(
            Duration::ZERO,
            || running.get(),
            || {
                running.set(false);
                Ok(true)
            },
        )
        .unwrap();
        assert!(!ready);
        assert!(wait_for_input(Duration::ZERO, || true, || Ok(false)).is_err());
        let error =
            wait_for_input(Duration::ZERO, || true, || anyhow::bail!("driver failed")).unwrap_err();
        assert_eq!(error.to_string(), "driver failed");
    }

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
    fn small_windows_budget_bits_using_the_final_canvas_and_frame_rate() {
        let game = Size {
            width: 640,
            height: 360,
        };
        let hardware = Format::for_window(game, SETTINGS, true);
        assert_eq!(hardware.bitrate, 6_912_000);
        let fallback = Format::for_window(game, SETTINGS, false);
        assert_eq!(fallback.bitrate, 3_456_000);
        let tiny = Format::for_window(
            Size {
                width: 8,
                height: 4,
            },
            EncoderSettings { fps: 1, ..SETTINGS },
            true,
        );
        assert_eq!(
            (tiny.size.width, tiny.size.height, tiny.bitrate),
            (128, 128, 100_000)
        );
        let odd = Format::for_window(
            Size {
                width: 855,
                height: 481,
            },
            EncoderSettings {
                bitrate: 20_000_000,
                ..SETTINGS
            },
            true,
        );
        assert_eq!(odd.bitrate, 854 * 480 * 60 / 2);
    }

    #[test]
    fn standard_capture_targets_keep_their_bitrates() {
        for (width, height, fps, bitrate) in [
            (1280, 720, 30, 5_000_000),
            (1280, 720, 60, 12_000_000),
            (1280, 720, 60, 20_000_000),
            (1920, 1080, 60, 12_000_000),
            (1920, 1080, 60, 20_000_000),
            (2560, 1440, 60, 20_000_000),
        ] {
            let settings = EncoderSettings {
                max_height: height,
                fps,
                bitrate,
            };
            let format = Format::for_window(Size { width, height }, settings, true);
            assert_eq!(format.bitrate, bitrate);
        }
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
    fn a_new_window_size_counts_once_it_settles() {
        let size = |width, height| Size { width, height };
        let (small, large) = (size(856, 512), size(1920, 1080));
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut resize = Resize::new(small, start);
        assert!(!resize.settled(small, small, small, at(5_000)));
        // Dragging keeps starting the wait again.
        for ms in (5_000..8_000).step_by(100) {
            let dragged = size(856 + ms as u32 / 10, 700);
            assert!(!resize.settled(dragged, small, dragged, at(ms)));
        }
        assert!(!resize.settled(large, small, large, at(8_000)));
        assert!(!resize.settled(large, small, large, at(8_900)));
        assert!(resize.settled(large, small, large, at(9_000)));
        // The recording now suits the window, with or without its title bar.
        assert!(!resize.settled(large, large, large, at(20_000)));
        let bar = size(1920, 1040);
        assert!(!resize.settled(bar, large, bar, at(21_000)));
        assert!(!resize.settled(bar, large, bar, at(30_000)));
        // Going back to a small window counts too.
        assert!(!resize.settled(small, large, small, at(31_000)));
        assert!(resize.settled(small, large, small, at(32_000)));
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
