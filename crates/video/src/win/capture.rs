//! Free-threaded WGC. The callback posts bounded wakeups only. Checkout, resize,
//! GPU submission and release all happen on one thread, in that order.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, sync_channel},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use windows::{
    Foundation::{TimeSpan, TypedEventHandler},
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct3D11::{ID3D11Device, ID3D11Texture2D},
            Dxgi::IDXGIDevice,
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
        },
        UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic},
    },
    core::{IInspectable, Interface, factory},
};

use crate::{
    CaptureBorder, Event, Target,
    timing::{SECOND, Size},
};

const BUFFERS: i32 = 2;
const COLOR: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

impl Target {
    fn handle(self) -> HWND {
        HWND(self.hwnd as usize as *mut _)
    }

    pub(super) fn minimized(self) -> bool {
        unsafe { IsIconic(self.handle()).as_bool() }
    }

    pub(super) fn alive(self) -> bool {
        let mut actual = 0;
        unsafe {
            GetWindowThreadProcessId(self.handle(), Some(&mut actual)) != 0 && actual == self.pid
        }
    }
}

impl TryFrom<SizeInt32> for Size {
    type Error = anyhow::Error;
    fn try_from(size: SizeInt32) -> Result<Self> {
        ensure!(
            (2..=16384).contains(&size.Width) && (2..=16384).contains(&size.Height),
            "Window size {} × {} is outside the D3D11 limit",
            size.Width,
            size.Height
        );
        Ok(Self {
            width: size.Width as u32,
            height: size.Height as u32,
        })
    }
}

pub(super) struct Frame {
    inner: Direct3D11CaptureFrame,
    pub qpc: u64,
    pub size: Size,
}

impl Frame {
    pub fn texture(&self) -> Result<ID3D11Texture2D> {
        let surface: IDirect3DDxgiInterfaceAccess = self.inner.Surface()?.cast()?;
        Ok(unsafe { surface.GetInterface()? })
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.inner.Close();
    }
}

pub(super) struct Capture {
    target: Target,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    requested_hide: bool,
    device: IDirect3DDevice,
    size: Size,
    wakeups: Receiver<()>,
    closed: Arc<AtomicBool>,
    on_frame: i64,
    on_close: i64,
}

impl Capture {
    /// Verify WGC and bind the window once before enumerating adapters. All
    /// encoder attempts then refer to the same user-selected capture item.
    pub fn item(target: Target) -> Result<GraphicsCaptureItem> {
        ensure!(
            GraphicsCaptureSession::IsSupported().unwrap_or(false),
            "Windows Graphics Capture is unavailable"
        );
        let factory = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        ensure!(target.alive(), "Game window closed before capture");
        let item: GraphicsCaptureItem = unsafe { factory.CreateForWindow(target.handle()) }
            .context("Windows could not capture this window")?;
        // Ensure the handle wasn't recycled between enumeration and binding.
        ensure!(target.alive(), "Game window changed before capture");
        Ok(item)
    }

    pub fn new(target: Target, item: GraphicsCaptureItem, device: &ID3D11Device) -> Result<Self> {
        let initial = item.Size()?;
        let size = initial.try_into()?;
        let dxgi: IDXGIDevice = device.cast()?;
        let device = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        let pool =
            Direct3D11CaptureFramePool::CreateFreeThreaded(&device, COLOR, BUFFERS, initial)?;
        let session = pool.CreateCaptureSession(&item)?;
        let (signal, wakeups) = sync_channel(BUFFERS as usize);
        let on_frame = pool.FrameArrived(&TypedEventHandler::<
            Direct3D11CaptureFramePool,
            IInspectable,
        >::new(move |_, _| {
            let _ = signal.try_send(());
            Ok(())
        }))?;
        let closed = Arc::new(AtomicBool::new(false));
        let item_closed = closed.clone();
        let on_close = item.Closed(
            &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                item_closed.store(true, Ordering::Release);
                Ok(())
            }),
        )?;
        Ok(Self {
            target,
            item,
            pool,
            session,
            requested_hide: false,
            device,
            size,
            wakeups,
            closed,
            on_frame,
            on_close,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn running(&self) -> bool {
        !self.closed.load(Ordering::Acquire) && self.target.alive()
    }

    pub fn sync_border(&mut self, border: &CaptureBorder, emit: &mut impl FnMut(Event)) {
        let hidden = border.hide_requested();
        if self.requested_hide == hidden {
            return;
        }
        // A rejected change must not stop capture, discard replay data or
        // retry a failing COM call on every frame.
        self.requested_hide = hidden;
        let applied = self
            .session
            .SetIsBorderRequired(!hidden)
            .and_then(|_| self.session.IsBorderRequired())
            .is_ok_and(|required| required != hidden);
        emit(Event::BorderChanged { hidden, applied });
    }

    pub fn start(&self, fps: u32) -> Result<()> {
        // On recent Windows builds ask the compositor to limit excess frames.
        // Leave some scheduling headroom for non-integer display/capture ratios.
        let _ = self.session.SetMinUpdateInterval(TimeSpan {
            Duration: (SECOND / (2 * u64::from(fps))) as i64,
        });
        self.session
            .StartCapture()
            .context("Windows could not start window capture")
    }

    pub fn next(&mut self) -> Result<Option<Frame>> {
        if self
            .wakeups
            .recv_timeout(Duration::from_millis(60))
            .is_err()
        {
            return Ok(None);
        }

        // If the encoder fell behind, submit only the most recent waiting frame.
        let mut newest = None;
        for index in 0..BUFFERS {
            if index != 0 && self.wakeups.try_recv().is_err() {
                break;
            }
            let frame = match self.pool.TryGetNextFrame() {
                Ok(frame) => frame,
                // Stale notification after Recreate. A null success result is
                // projected by windows-rs as an empty error.
                Err(e) if e.code().is_ok() => continue,
                Err(e) => return Err(e.into()),
            };
            newest = Some(Frame {
                inner: frame,
                qpc: 0,
                size: self.size,
            });
        }
        let Some(mut frame) = newest else {
            return Ok(None);
        };
        let size = frame.inner.ContentSize()?;
        if size.Width < 2 || size.Height < 2 || self.target.minimized() {
            return Ok(None);
        }
        let content = Size::try_from(size)?;
        if content != self.size {
            // Pixels beyond the content rect are undefined, so drop this
            // frame and have WGC allocate exactly sized surfaces for the next.
            drop(frame);
            self.pool.Recreate(&self.device, COLOR, BUFFERS, size)?;
            self.size = content;
            return Ok(None);
        }
        frame.qpc = frame
            .inner
            .SystemRelativeTime()?
            .Duration
            .try_into()
            .context("Invalid compositor timestamp")?;
        Ok(Some(frame))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.on_frame);
        let _ = self.item.RemoveClosed(self.on_close);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::{Runtime, graphics};
    use std::time::Instant;
    use windows::{Win32::UI::WindowsAndMessaging::*, core::w};

    struct TestWindow(HWND);

    impl Drop for TestWindow {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    #[test]
    #[ignore = "opens a temporary window on an interactive Windows desktop"]
    fn capture_own_window_and_resize() -> Result<()> {
        let _runtime = Runtime::enter()?;
        let window = TestWindow(unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Reclip capture test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                640,
                480,
                None,
                None,
                None,
                None,
            )?
        });
        let target = Target {
            hwnd: window.0.0 as usize as u64,
            pid: std::process::id(),
        };
        let item = Capture::item(target)?;
        let device = graphics::device(None)?;
        let mut capture = Capture::new(target, item, &device)?;
        capture.start(30)?;
        let mut initial = None;
        let mut even = false;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                // Games keep drawing. Without a repaint, Windows has nothing
                // new to deliver after the resize.
                even = !even;
                let title = if even {
                    w!("Reclip capture")
                } else {
                    w!("Reclip test")
                };
                let _ = SetWindowTextW(window.0, title);
            }
            let Some(frame) = capture.next()? else {
                continue;
            };
            assert!(frame.qpc > 0);
            let mut desc = Default::default();
            unsafe {
                frame.texture()?.GetDesc(&mut desc);
            }
            assert_eq!(frame.size.width, desc.Width);
            assert_eq!(frame.size.height, desc.Height);
            if let Some((first_size, first_qpc)) = initial {
                if frame.size != first_size {
                    assert!(frame.qpc > first_qpc);
                    drop(frame);
                    drop(window);
                    assert!(!capture.running());
                    return Ok(());
                }
            } else {
                initial = Some((frame.size, frame.qpc));
                unsafe {
                    SetWindowPos(window.0, None, 0, 0, 800, 600, SWP_NOMOVE | SWP_NOZORDER)?;
                }
            }
        }
        anyhow::bail!("No resized WGC frame arrived")
    }
}
