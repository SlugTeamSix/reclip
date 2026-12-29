//! Shared WGC/video device and one-pass RGB → NV12 scaling. Input texture
//! references never outlive the frame checked out of WGC.

use anyhow::{Context, Result, ensure};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0},
            Direct3D11::*,
            Dxgi::{
                Common::*, CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter,
                IDXGIFactory1,
            },
        },
    },
    core::Interface,
};

use crate::timing::{Format, Size};

/// Keep the OS-preferred order. A hybrid laptop can have an encoder on
/// the other GPU when the first adapter only supports video decoding.
pub(super) fn adapters() -> Vec<Option<IDXGIAdapter>> {
    let mut choices = Vec::new();
    unsafe {
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            for i in 0..16 {
                let Ok(adapter) = factory.EnumAdapters1(i) else {
                    break;
                };
                if let Ok(desc) = adapter.GetDesc1()
                    && desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
                    && let Ok(base) = adapter.cast()
                {
                    choices.push(Some(base));
                }
            }
        }
    }
    if choices.is_empty() {
        choices.push(None);
    }
    choices
}

pub(super) fn device(adapter: Option<&IDXGIAdapter>) -> Result<ID3D11Device> {
    let driver = if adapter.is_some() {
        D3D_DRIVER_TYPE_UNKNOWN
    } else {
        D3D_DRIVER_TYPE_HARDWARE
    };
    let mut device = None;
    // Some older display drivers support capture but reject VIDEO_SUPPORT.
    for flags in [
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    ] {
        let result = unsafe {
            D3D11CreateDevice(
                adapter,
                driver,
                HMODULE::default(),
                flags,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        if result.is_ok() {
            break;
        }
        if flags == D3D11_CREATE_DEVICE_BGRA_SUPPORT {
            result.context("Could not create the D3D11 capture device")?;
        }
    }
    let device = device.context("D3D11 returned no capture device")?;
    // WGC and the MFT also submit commands to this immediate context.
    unsafe {
        let lock: ID3D11Multithread = device.GetImmediateContext()?.cast()?;
        let _ = lock.SetMultithreadProtected(true);
    }
    Ok(device)
}

pub(super) fn texture(
    device: &ID3D11Device,
    size: Size,
    format: DXGI_FORMAT,
    staging: bool,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        Format: format,
        MipLevels: 1,
        ArraySize: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: if staging {
            D3D11_USAGE_STAGING
        } else {
            D3D11_USAGE_DEFAULT
        },
        BindFlags: if staging {
            0
        } else {
            D3D11_BIND_RENDER_TARGET.0 as u32
        },
        CPUAccessFlags: if staging {
            D3D11_CPU_ACCESS_READ.0 as u32
        } else {
            0
        },
        MiscFlags: 0,
    };
    let mut texture = None;
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
    }
    texture.context("D3D11 returned no texture")
}

pub(super) struct Scaler {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    mode: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    // WGC surface bind flags vary by driver. Keep one compatible GPU scratch
    // texture only when the original cannot be used as a processor input.
    scratch: Option<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    input: Size,
    output: Size,
    frame_number: u32,
}

impl Scaler {
    pub fn new(device: &ID3D11Device, input: Size, format: Format) -> Result<Self> {
        let output = format.size;
        let video: ID3D11VideoDevice = device.cast()?;
        let rate = DXGI_RATIONAL {
            Numerator: format.fps,
            Denominator: 1,
        };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.width,
            InputHeight: input.height,
            OutputFrameRate: rate,
            OutputWidth: output.width,
            OutputHeight: output.height,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let fit = input.fit(output);
        let (left, top) = fit.offset_in(output);
        let (left, top) = (left as i32, top as i32);
        let target = RECT {
            left,
            top,
            right: left + fit.width as i32,
            bottom: top + fit.height as i32,
        };
        let background = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    A: 1.0,
                    ..Default::default()
                },
            },
        };

        unsafe {
            let context: ID3D11VideoContext1 = device.GetImmediateContext()?.cast()?;
            let mode = video.CreateVideoProcessorEnumerator(&desc)?;
            let processor = video.CreateVideoProcessor(&mode, 0)?;
            context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&target));
            context.VideoProcessorSetOutputBackgroundColor(&processor, false, &background);
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            Ok(Self {
                device: video,
                context,
                mode,
                processor,
                scratch: None,
                input,
                output,
                frame_number: 0,
            })
        }
    }

    fn input_view(&self, texture: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView> {
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut view = None;
        unsafe {
            self.device.CreateVideoProcessorInputView(
                texture,
                &self.mode,
                &desc,
                Some(&mut view),
            )?;
        }
        view.context("Missing D3D11 input view")
    }

    fn source(&mut self, bgra: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView> {
        if self.scratch.is_none() {
            if let Ok(view) = self.input_view(bgra) {
                return Ok(view);
            }
            let device: ID3D11Device = self.device.cast()?;
            let copy = texture(&device, self.input, DXGI_FORMAT_B8G8R8A8_UNORM, false)?;
            self.scratch = Some((copy.clone(), self.input_view(&copy)?));
        }
        let (copy, view) = self
            .scratch
            .as_ref()
            .context("Missing D3D11 scratch surface")?;
        let context: ID3D11DeviceContext = self.context.cast()?;
        unsafe {
            context.CopyResource(copy, bgra);
        }
        Ok(view.clone())
    }

    fn destination(
        &self,
        nv12: &ID3D11Texture2D,
        index: u32,
    ) -> Result<ID3D11VideoProcessorOutputView> {
        let mut info = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            nv12.GetDesc(&mut info);
        }
        ensure!(
            info.Format == DXGI_FORMAT_NV12
                && info.Width == self.output.width
                && info.Height == self.output.height
                && info.MipLevels == 1
                && info.MiscFlags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32 == 0
                && index < info.ArraySize,
            "Unexpected encoder input texture"
        );
        let desc = if info.ArraySize == 1 {
            D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            }
        } else {
            D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2DArray: D3D11_TEX2D_ARRAY_VPOV {
                        MipSlice: 0,
                        FirstArraySlice: index,
                        ArraySize: 1,
                    },
                },
            }
        };
        let mut view = None;
        unsafe {
            self.device
                .CreateVideoProcessorOutputView(nv12, &self.mode, &desc, Some(&mut view))?;
        }
        view.context("Missing D3D11 encoder view")
    }

    pub fn blit(
        &mut self,
        bgra: &ID3D11Texture2D,
        nv12: &ID3D11Texture2D,
        index: u32,
    ) -> Result<()> {
        let dst = self.destination(nv12, index)?;
        let mut inputs = [D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            InputFrameOrField: self.frame_number,
            pInputSurface: ManuallyDrop::new(Some(self.source(bgra)?)),
            ..Default::default()
        }];
        unsafe {
            let result =
                self.context
                    .VideoProcessorBlt(&self.processor, &dst, self.frame_number, &inputs);
            self.frame_number = self.frame_number.wrapping_add(1);
            // The FFI struct doesn't run Drop for its interface members.
            ManuallyDrop::drop(&mut inputs[0].pInputSurface);
            result.context("D3D11 video conversion failed")
        }
    }
}
