//! Desktop duplication for OpenGL games that fill a monitor. NVIDIA shows those
//! without the Windows compositor. While any WGC session is open Windows then
//! draws the mouse where the player cannot see it. Duplication leaves it alone.
//! It sees the whole monitor, so use it only while the game covers all of it.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::{
                ClientToScreen, DeleteObject, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL,
                MONITORINFO, MonitorFromWindow,
            },
        },
        System::Performance::QueryPerformanceFrequency,
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, Interface},
};

use super::graphics;
use crate::{
    Target,
    timing::{Cadence, Size, qpc_ticks},
};

/// Tabbing in briefly leaves other windows on screen. Skip those pictures, but
/// switch at once so the mouse doesn't blink.
const SETTLE: Duration = Duration::from_millis(300);
const RECHECK: Duration = Duration::from_secs(1);
/// Newer Windows versions can refuse these games every time. Each try interrupts
/// window capture, so stop until the player comes back to the game.
const MAX_FAILURES: u32 = 5;
/// Duplication that lasted this long works on this PC.
const PROVEN: Duration = Duration::from_secs(10);

/// The monitor this window covers while it has focus.
fn covered(hwnd: HWND) -> Option<(HMONITOR, RECT)> {
    unsafe {
        if GetForegroundWindow() != hwnd {
            return None;
        }
        let mut client = RECT::default();
        let mut origin = POINT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let area = info.rcMonitor;
        (origin.x == area.left
            && origin.y == area.top
            && client.right == area.right - area.left
            && client.bottom == area.bottom - area.top)
            .then_some((monitor, area))
    }
}

/// NVIDIA's OpenGL driver gives each process that uses it hidden helper windows.
/// Finding one needs no handle to the game.
fn nvidia_opengl(pid: u32) -> bool {
    struct Search {
        pid: u32,
        found: bool,
    }
    unsafe extern "system" fn visit(hwnd: HWND, context: LPARAM) -> BOOL {
        // SAFETY: EnumWindows is synchronous, so the search outlives each call.
        unsafe {
            let search = &mut *(context.0 as *mut Search);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == search.pid {
                let mut class = [0u16; 32];
                let len = GetClassNameW(hwnd, &mut class).max(0) as usize;
                search.found = String::from_utf16_lossy(&class[..len]) == "NVOpenGLPbuffer";
            }
            (!search.found).into()
        }
    }
    let mut search = Search { pid, found: false };
    unsafe {
        // Stopping early also reports an error.
        let _ = EnumWindows(Some(visit), LPARAM((&raw mut search) as isize));
    }
    search.found
}

/// Copies took up to 30 ms while a game kept the GPU busy. One canvas more than
/// can wait at once keeps the one the encoder is reading intact.
fn canvas_count(fps: u32) -> usize {
    fps.div_ceil(30) as usize + 2
}

/// How long to stay on the window after this many failures in a row.
fn retry_delay(failures: u32) -> Option<Duration> {
    (failures < MAX_FAILURES).then(|| Duration::from_millis(50 << failures))
}

/// Decides when the monitor should replace the window as the picture source.
pub(super) struct Policy {
    target: Target,
    opengl: bool,
    checked: Option<Instant>,
    failures: u32,
    failed_at: Option<Instant>,
}

impl Policy {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            opengl: false,
            checked: None,
            failures: 0,
            failed_at: None,
        }
    }

    pub fn wanted(&mut self) -> Option<(HMONITOR, RECT)> {
        if unsafe { GetForegroundWindow() } != self.target.handle() {
            self.failures = 0;
            return None;
        }
        let monitor = covered(self.target.handle())?;
        // A game can create its OpenGL context after its window.
        if !self.opengl && self.checked.is_none_or(|at| at.elapsed() >= RECHECK) {
            self.checked = Some(Instant::now());
            self.opengl = nvidia_opengl(self.target.pid);
        }
        let allowed = self
            .failed_at
            .is_none_or(|at| retry_delay(self.failures).is_some_and(|delay| at.elapsed() >= delay));
        (self.opengl && allowed).then_some(monitor)
    }

    /// Go back to window capture. A game taking over the display often breaks
    /// duplication once, so only repeated failures wait longer or give up.
    pub fn failed(&mut self) {
        if self.failed_at.is_some_and(|at| at.elapsed() > PROVEN) {
            self.failures = 0;
        }
        self.failures = self.failures.saturating_add(1);
        self.failed_at = Some(Instant::now());
    }
}

fn canvas(device: &ID3D11Device, size: Size) -> Result<ID3D11Texture2D> {
    let mut surface = None;
    unsafe {
        device.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: size.width,
                Height: size.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: (D3D11_RESOURCE_MISC_GDI_COMPATIBLE | D3D11_RESOURCE_MISC_SHARED).0
                    as u32,
            },
            None,
            Some(&mut surface),
        )?;
    }
    surface.context("D3D11 returned no monitor surface")
}

/// Keeps the hotspot of the latest cursor. Reading it allocates two bitmaps.
#[derive(Default)]
struct Cursor(Option<(HCURSOR, POINT)>);

impl Cursor {
    fn hotspot(&mut self, cursor: HCURSOR) -> Result<POINT> {
        if let Some((known, hotspot)) = self.0
            && known == cursor
        {
            return Ok(hotspot);
        }
        let mut icon = ICONINFO::default();
        unsafe {
            GetIconInfo(cursor.into(), &mut icon)?;
            let _ = DeleteObject(icon.hbmMask.into());
            let _ = DeleteObject(icon.hbmColor.into());
        }
        let hotspot = POINT {
            x: icon.xHotspot as i32,
            y: icon.yHotspot as i32,
        };
        self.0 = Some((cursor, hotspot));
        Ok(hotspot)
    }

    fn draw(&mut self, surface: &ID3D11Texture2D, area: RECT) -> Result<()> {
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetCursorInfo(&mut info)? };
        if info.flags != CURSOR_SHOWING {
            return Ok(());
        }
        let hotspot = self.hotspot(info.hCursor)?;
        let surface: IDXGISurface1 = surface.cast()?;
        unsafe {
            let drawn = DrawIconEx(
                surface.GetDC(false)?,
                info.ptScreenPos.x - area.left - hotspot.x,
                info.ptScreenPos.y - area.top - hotspot.y,
                info.hCursor.into(),
                0,
                0,
                0,
                None,
                DI_NORMAL,
            );
            surface.ReleaseDC(None)?;
            Ok(drawn?)
        }
    }
}

/// Copying the desktop waits for the game on the GPU. Do it on a device of its
/// own, or each copy also holds up the encoder's work queued behind it.
struct Canvas {
    surface: ID3D11Texture2D,
    /// The same texture on the encoder's device. Read it only once copied.
    shared: ID3D11Texture2D,
    copied: ID3D11Query,
}

impl Canvas {
    fn new(device: &ID3D11Device, encoder: &ID3D11Device, size: Size) -> Result<Self> {
        let mut copied = None;
        unsafe {
            device.CreateQuery(
                &D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_EVENT,
                    MiscFlags: 0,
                },
                Some(&mut copied),
            )?;
        }
        let surface = canvas(device, size)?;
        let mut shared = None;
        unsafe {
            let handle = surface.cast::<IDXGIResource>()?.GetSharedHandle()?;
            encoder.OpenSharedResource(handle, &mut shared)?;
        }
        Ok(Self {
            surface,
            shared: shared.context("D3D11 returned no shared surface")?,
            copied: copied.context("D3D11 returned no query")?,
        })
    }

    fn ready(&self, context: &ID3D11DeviceContext) -> bool {
        // The bindings report "not yet" as success, so read the flag as well.
        let mut done = BOOL(0);
        unsafe {
            context
                .GetData(
                    &self.copied,
                    Some((&raw mut done).cast()),
                    size_of::<BOOL>() as u32,
                    0,
                )
                .is_ok()
                && done.as_bool()
        }
    }
}

pub(super) struct Monitor {
    target: Target,
    area: RECT,
    output: IDXGIOutput,
    duplication: IDXGIOutputDuplication,
    context: ID3D11DeviceContext,
    /// GDI-compatible, because duplication reports the mouse separately.
    canvases: Vec<Canvas>,
    /// Canvas index and time, oldest first.
    pending: VecDeque<(usize, u64)>,
    next_canvas: usize,
    pointer: bool,
    cursor: Cursor,
    frequency: u64,
    opened: Instant,
}

impl Monitor {
    pub fn new(
        target: Target,
        (monitor, area): (HMONITOR, RECT),
        encoder: &ID3D11Device,
        size: Size,
        fps: u32,
    ) -> Result<Self> {
        unsafe {
            let adapter = encoder.cast::<IDXGIDevice>()?.GetAdapter()?;
            let device = graphics::device(Some(&adapter))?;
            let output = (0..)
                .map_while(|index| adapter.EnumOutputs(index).ok())
                .find(|output| output.GetDesc().is_ok_and(|desc| desc.Monitor == monitor))
                .context("Another GPU drives this monitor")?;
            let duplication = output.cast::<IDXGIOutput1>()?.DuplicateOutput(&device)?;
            let mode = duplication.GetDesc();
            ensure!(
                matches!(
                    mode.Rotation,
                    DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED
                ) && mode.ModeDesc.Format == DXGI_FORMAT_B8G8R8A8_UNORM
                    && (mode.ModeDesc.Width, mode.ModeDesc.Height) == (size.width, size.height),
                "The monitor doesn't match the game window"
            );
            let mut frequency = 0;
            QueryPerformanceFrequency(&mut frequency)?;
            Ok(Self {
                target,
                area,
                output,
                duplication,
                context: device.GetImmediateContext()?,
                canvases: (0..canvas_count(fps))
                    .map(|_| Canvas::new(&device, encoder, size))
                    .collect::<Result<_>>()?,
                pending: VecDeque::new(),
                next_canvas: 0,
                pointer: false,
                cursor: Cursor::default(),
                frequency: frequency.try_into().context("Invalid clock frequency")?,
                opened: Instant::now(),
            })
        }
    }

    /// The next finished picture and its time in 100 ns units. An error means
    /// the display changed and window capture has to take over.
    pub fn next(&mut self, cadence: &mut Cadence) -> Result<Option<(ID3D11Texture2D, u64)>> {
        // Finished copies need collecting even when nothing new appears, so
        // wait for the display rather than for a new picture.
        if unsafe { self.output.WaitForVBlank() }.is_err() {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.acquire(cadence)?;
        let Some(&(index, qpc)) = self.pending.front() else {
            return Ok(None);
        };
        let canvas = &self.canvases[index];
        if !canvas.ready(&self.context) {
            return Ok(None);
        }
        self.pending.pop_front();
        Ok(Some((canvas.shared.clone(), qpc)))
    }

    fn acquire(&mut self, cadence: &mut Cadence) -> Result<()> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        unsafe {
            match self
                .duplication
                .AcquireNextFrame(0, &mut info, &mut resource)
            {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(()),
                other => other?,
            }
        }
        let copied = self.copy(&info, resource, cadence);
        unsafe { self.duplication.ReleaseFrame()? };
        let Some(qpc) = copied? else {
            return Ok(());
        };
        let canvas = &self.canvases[self.next_canvas];
        if self.pointer {
            // A missing mouse is better than a missing recording.
            let _ = self.cursor.draw(&canvas.surface, self.area);
        }
        unsafe {
            self.context.End(&canvas.copied);
            self.context.Flush();
        }
        self.pending.push_back((self.next_canvas, qpc));
        self.next_canvas = (self.next_canvas + 1) % self.canvases.len();
        Ok(())
    }

    fn copy(
        &mut self,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
        cadence: &mut Cadence,
    ) -> Result<Option<u64>> {
        if info.LastMouseUpdateTime != 0 {
            self.pointer = info.PointerPosition.Visible.as_bool();
        }
        // Zero means that only the mouse moved.
        if info.LastPresentTime <= 0 {
            return Ok(None);
        }
        let qpc = qpc_ticks(info.LastPresentTime as u64, self.frequency);
        // Never keep a picture taken while something else was in front.
        if self.pending.len() + 1 == self.canvases.len()
            || self.opened.elapsed() < SETTLE
            || covered(self.target.handle()).is_none()
            || !cadence.accept(qpc)
        {
            return Ok(None);
        }
        let image: ID3D11Texture2D = resource.context("Missing monitor picture")?.cast()?;
        let canvas = &self.canvases[self.next_canvas];
        unsafe { self.context.CopyResource(&canvas.surface, &image) };
        Ok(Some(qpc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EncoderSettings, timing::Format};

    /// Pixels that aren't black, read back from the GPU.
    fn lit(device: &ID3D11Device, picture: &ID3D11Texture2D, size: Size) -> Result<usize> {
        let staging = graphics::texture(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, true)?;
        unsafe {
            let context = device.GetImmediateContext()?;
            context.CopyResource(&staging, picture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let mut count = 0;
            for y in 0..size.height as usize {
                let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                let row = std::slice::from_raw_parts(row, size.width as usize * 4);
                count += row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|p| p[..3] != [0; 3])
                    .count();
            }
            context.Unmap(&staging, 0);
            Ok(count)
        }
    }

    #[test]
    fn one_failure_retries_quickly_and_repeats_back_off() {
        assert!(retry_delay(1).unwrap() <= Duration::from_millis(100));
        assert!(retry_delay(2) > retry_delay(1));
        assert_eq!(retry_delay(MAX_FAILURES), None);
        let tries: Duration = (1..MAX_FAILURES).filter_map(retry_delay).sum();
        assert!(tries < Duration::from_secs(3));
    }

    #[test]
    #[ignore = "needs a visible mouse and a GPU with video processing"]
    fn the_mouse_is_drawn_into_a_surface_the_scaler_accepts() -> Result<()> {
        let device = graphics::device(None)?;
        let size = Size {
            width: 256,
            height: 256,
        };
        let surface = canvas(&device, size)?;
        let mut position = POINT::default();
        unsafe {
            let mut view = None;
            device.CreateRenderTargetView(&surface, None, Some(&mut view))?;
            let context = device.GetImmediateContext()?;
            context.ClearRenderTargetView(&view.context("No view")?, &[0., 0., 0., 1.]);
            GetCursorPos(&mut position)?;
        }
        assert_eq!(lit(&device, &surface, size)?, 0);
        // Pretend that the mouse is in the middle of a small monitor.
        let area = RECT {
            left: position.x - 128,
            top: position.y - 128,
            right: position.x + 128,
            bottom: position.y + 128,
        };
        let mut cursor = Cursor::default();
        // The text cursor inverts the picture, so an even count would undo it.
        for _ in 0..201 {
            cursor.draw(&surface, area)?;
        }
        let drawn = lit(&device, &surface, size)?;
        assert!((20..20_000).contains(&drawn), "{drawn} pixels");

        let settings = EncoderSettings {
            max_height: 256,
            fps: 60,
            bitrate: 1_000_000,
        };
        let format = Format::for_window(size, settings, true);
        let nv12 = graphics::texture(&device, format.size, DXGI_FORMAT_NV12, false)?;
        graphics::Scaler::new(&device, size, format)?.blit(&surface, &nv12, 0)
    }
}
