mod capture;
mod encoder;
mod graphics;
mod samples;
mod transform;

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use windows::Win32::{
    Media::MediaFoundation::{MF_VERSION, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup},
    System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

use crate::{
    EncoderSettings, Event, Target,
    timing::{Cadence, Format},
};
use capture::Capture;
use encoder::Encoder;

/// Balance every successful initialization on the same worker thread. Declared
/// before the capture resources so their COM references are released first.
struct Runtime;

impl Runtime {
    fn enter() -> Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
            if let Err(err) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
                RoUninitialize();
                return Err(err).context("Starting Windows Media Foundation");
            }
        }
        Ok(Self)
    }
}

#[derive(Debug)]
struct NoFrames;

impl std::fmt::Display for NoFrames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Windows supplied no game frames. Try borderless or windowed mode.")
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            RoUninitialize();
        }
    }
}

pub(super) fn run(
    target: Target,
    settings: EncoderSettings,
    stop: Arc<AtomicBool>,
    mut emit: impl FnMut(Event),
) -> Result<()> {
    // Auto-detection can find an already minimized game at app startup.
    // Wait for real window dimensions before creating the GPU surfaces.
    while target.minimized() && target.alive() && !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if stop.load(Ordering::Acquire) || !target.alive() {
        return Ok(());
    }
    let _runtime = Runtime::enter()?;
    let item = Capture::item(target)?;
    let mut attempt = |hardware, adapter| -> Result<()> {
        let device = graphics::device(adapter)?;
        let mut capture = Capture::new(target, item.clone(), &device)?;
        let mut format = Format::for_window(capture.size(), settings, hardware);
        let safe = Format::for_window(capture.size(), settings, false);
        let mut encoder = match Encoder::new(&device, capture.size(), format, hardware) {
            // Older video engines may reject a high resolution or frame rate.
            // Try the capped format on the GPU before paying for CPU encoding.
            Err(err)
                if hardware
                    && format != safe
                    && err.downcast_ref::<windows::core::Error>().is_some() =>
            {
                format = safe;
                Encoder::new(&device, capture.size(), format, hardware)?
            }
            other => other?,
        };
        let mut cadence = Cadence::new(format.fps);
        if !encoder.ready_to_start(
            || !stop.load(Ordering::Acquire) && capture.running(),
            &mut emit,
        )? {
            return Ok(());
        }
        capture.start(format.fps)?;
        let mut waiting = Some(Instant::now());
        while !stop.load(Ordering::Acquire) && capture.running() {
            let frame = capture.next()?;
            if stop.load(Ordering::Acquire) {
                break;
            }
            if let Some(since) = waiting {
                if frame.is_some() {
                    emit(encoder.started(hardware));
                    waiting = None;
                } else if target.minimized() {
                    waiting = Some(Instant::now());
                } else if since.elapsed() > Duration::from_secs(12) {
                    return Err(anyhow::Error::msg(NoFrames));
                }
            }
            encoder.pump(&mut emit)?;
            if let Some(frame) = frame
                && cadence.accept(frame.qpc)
            {
                encoder.frame(frame, &mut emit)?;
            }
        }
        Ok(())
    };
    let adapters = graphics::adapters();
    let mut hw = None;
    for adapter in &adapters {
        match attempt(true, adapter.as_ref()) {
            Ok(()) => return Ok(()),
            // A different encoder cannot fix a blocked capture source.
            Err(e) if e.is::<NoFrames>() => return Err(e),
            Err(e) => hw = Some(e),
        }
        if stop.load(Ordering::Acquire) || !target.alive() {
            return Ok(());
        }
    }
    let result = attempt(false, None);
    if stop.load(Ordering::Acquire) || !target.alive() {
        return Ok(());
    }
    result.with_context(|| {
        let hw = hw.unwrap_or_else(|| anyhow::anyhow!("No video adapter"));
        format!("Hardware recording failed ({hw:#}). Software recording also failed")
    })
}
