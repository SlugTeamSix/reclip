//! Window-only gameplay capture. All platform handles live on the calling worker.
//! The replay buffer receives owned H.264 access units on the same QPC clock as
//! WASAPI, so the encoder can run ahead without copying frame pixels to the UI.

use std::sync::{Arc, atomic::AtomicBool};

use anyhow::{Result, ensure};

mod bitstream;
#[cfg(any(windows, test))]
mod cpu;
#[cfg(any(windows, test))]
mod timing;
#[cfg(windows)]
mod win;

pub use bitstream::nal_units;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Target {
    pub hwnd: u64,
    pub pid: u32,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct EncoderSettings {
    pub max_height: u32,
    pub fps: u32,
    /// Average target in bits per second.
    pub bitrate: u32,
}

#[derive(Debug)]
pub enum Event {
    /// Discard packets from any previous stream, including after encoder fallback.
    Started {
        encoder: String,
        hardware: bool,
        width: u32,
        height: u32,
        fps: u32,
    },
    /// One complete Annex B access unit. Every key is an IDR with SPS and PPS.
    Packet {
        /// Absolute QPC time in 100 ns units.
        pts_100ns: u64,
        /// Nominal frame time. For VFR use the next PTS difference when known.
        duration_100ns: u64,
        key: bool,
        data: Vec<u8>,
    },
}

/// Run on a dedicated thread until the window closes or `stop` is set.
/// The event handler must return promptly. Queue file writes on a separate thread.
pub fn run(
    target: Target,
    settings: EncoderSettings,
    stop: Arc<AtomicBool>,
    event: impl FnMut(Event) + Send + 'static,
) -> Result<()> {
    ensure!(target.hwnd != 0 && target.pid != 0, "Select a game window");
    ensure!(
        (144..=2160).contains(&settings.max_height),
        "Invalid capture height"
    );
    ensure!((1..=120).contains(&settings.fps), "Invalid frame rate");
    ensure!(
        (100_000..=100_000_000).contains(&settings.bitrate),
        "Invalid video bit rate"
    );

    #[cfg(windows)]
    {
        win::run(target, settings, stop, event)
    }
    #[cfg(not(windows))]
    {
        let _ = (stop, event);
        anyhow::bail!("Window capture requires Windows")
    }
}
