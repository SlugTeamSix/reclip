mod capture;
mod encoder;
mod graphics;
mod samples;
mod transform;

use std::{
    cell::Cell,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use windows::Win32::{
    Media::MediaFoundation::{MF_VERSION, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup},
    System::{
        Com::CoIncrementMTAUsage,
        WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
};

use crate::{
    BorderAccess, CaptureBorder, EncoderSettings, Event, Target,
    timing::{Cadence, Format},
};
use capture::Capture;
use encoder::Encoder;

/// Keep the multithreaded apartment alive between captures. Otherwise the last
/// RoUninitialize unloads GraphicsCapture.dll while one of its own threads can
/// still be returning from a callback, which crashes the whole recorder.
fn keep_apartment() -> Result<()> {
    static KEPT: OnceLock<windows::core::Result<()>> = OnceLock::new();
    // The usage cookie is dropped on purpose. It is held until the process exits.
    KEPT.get_or_init(|| unsafe { CoIncrementMTAUsage() }.map(|_| ()))
        .clone()
        .context("Keeping the Windows runtime loaded")
}

/// Balance every successful initialization on the same worker thread. Declared
/// before the capture resources so their COM references are released first.
struct Runtime;

impl Runtime {
    fn enter() -> Result<Self> {
        keep_apartment()?;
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

/// Consent belongs to the capture process, not the separate gallery EXE.
/// The caller waits on a dedicated MTA so a prompt never blocks recording.
pub(super) fn request_borderless() -> windows::core::Result<BorderAccess> {
    use windows::{
        Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind},
        Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus as Status,
    };
    // SAFETY: this worker has no prior apartment. All WinRT objects are
    // dropped before the balancing RoUninitialize on this thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let result = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
        .and_then(|request| request.join());
    unsafe { RoUninitialize() };
    Ok(match result? {
        Status::Allowed => BorderAccess::Allowed,
        Status::DeniedByUser => BorderAccess::Denied,
        Status::DeniedBySystem => BorderAccess::Restricted,
        _ => BorderAccess::Unavailable,
    })
}

/// An encoder that ran this long is suited to the PC.
const PROVEN: Duration = Duration::from_secs(30);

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
    border: CaptureBorder,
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
    let began = Cell::new(None::<Instant>);
    let mut attempt = |hardware, adapter| -> Result<()> {
        began.set(None);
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
        capture.sync_border(&border, &mut emit);
        capture.start(format.fps)?;
        let mut waiting = Some(Instant::now());
        while !stop.load(Ordering::Acquire) && capture.running() {
            capture.sync_border(&border, &mut emit);
            let frame = capture.next()?;
            if stop.load(Ordering::Acquire) {
                break;
            }
            if let Some(since) = waiting {
                if frame.is_some() {
                    began.set(Some(Instant::now()));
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
            // An encoder that was working can work again, for example after
            // a driver reset. Falling back here would leave the rest of the
            // game on the CPU. The caller keeps the footage and retries.
            Err(e) if began.get().is_some_and(|at| at.elapsed() >= PROVEN) => return Err(e),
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
