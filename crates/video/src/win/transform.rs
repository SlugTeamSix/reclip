//! Media Foundation encoder discovery and negotiation. A candidate must
//! accept the same DXGI device as WGC before it can be a hardware path.

use std::{ptr, slice, thread, time::Duration};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Graphics::{Direct3D11::ID3D11Device, Dxgi::IDXGIDevice},
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::VARIANT},
    },
    core::{GUID, Interface},
};

use super::samples::{Inputs, attributes};
use crate::timing::{Format, Size};

fn adapter_attributes(device: &ID3D11Device) -> Result<IMFAttributes> {
    unsafe {
        let luid = device
            .cast::<IDXGIDevice>()?
            .GetAdapter()?
            .GetDesc()?
            .AdapterLuid;
        let id = (u64::from(luid.HighPart as u32) << 32) | u64::from(luid.LowPart);
        let attrs = attributes(1)?;
        attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, &id.to_le_bytes())?;
        Ok(attrs)
    }
}

fn encoders(hardware: bool, adapter: Option<&IMFAttributes>) -> Result<Vec<IMFActivate>> {
    let kind = if hardware {
        MFT_ENUM_FLAG_HARDWARE
    } else {
        MFT_ENUM_FLAG_SYNCMFT
    };
    let flags = kind | MFT_ENUM_FLAG_TRANSCODE_ONLY | MFT_ENUM_FLAG_SORTANDFILTER;
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let mut items = ptr::null_mut();
    let mut count = 0;
    unsafe {
        if let Some(attrs) = adapter {
            MFTEnum2(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                None,
                Some(&output),
                attrs,
                &mut items,
                &mut count,
            )?;
        } else {
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                None,
                Some(&output),
                &mut items,
                &mut count,
            )?;
        }
        if items.is_null() {
            return Ok(Vec::new());
        }
        // Move every COM reference out before freeing the COM-allocated
        // pointer array. Unselected activation objects then drop normally.
        let list = slice::from_raw_parts_mut(items, count as usize)
            .iter_mut()
            .filter_map(Option::take)
            .collect();
        CoTaskMemFree(Some(items.cast()));
        Ok(list)
    }
}

fn media_type(format: Format, subtype: GUID) -> Result<IMFMediaType> {
    let pack = |hi: u32, lo: u32| (u64::from(hi) << 32) | u64::from(lo);
    unsafe {
        let ty = MFCreateMediaType()?;
        ty.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        ty.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        ty.SetUINT64(
            &MF_MT_FRAME_SIZE,
            pack(format.size.width, format.size.height),
        )?;
        ty.SetUINT64(&MF_MT_FRAME_RATE, pack(format.fps, 1))?;
        ty.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        ty.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        ty.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        ty.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        ty.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        ty.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        if subtype == MFVideoFormat_H264 {
            ty.SetUINT32(&MF_MT_AVG_BITRATE, format.bitrate)?;
        }
        Ok(ty)
    }
}

fn configure(codec: &ICodecAPI, format: Format, hardware: bool) {
    // Implemented properties vary by vendor. Set these before type negotiation.
    let set = |key: &GUID, value: VARIANT| {
        let _ = unsafe { codec.SetValue(key, &value) };
    };
    set(&CODECAPI_AVLowLatencyMode, true.into());
    set(
        &CODECAPI_AVEncCommonRateControlMode,
        (eAVEncCommonRateControlMode_CBR.0 as u32).into(),
    );
    set(&CODECAPI_AVEncCommonMeanBitRate, format.bitrate.into());
    set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0u32.into());
    set(&CODECAPI_AVEncMPVGOPSize, format.fps.into());
    if !hardware {
        set(&CODECAPI_AVEncNumWorkerThreads, 2u32.into());
        set(&CODECAPI_AVEncCommonQualityVsSpeed, 20u32.into());
    }
}

fn device_manager(device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    let mut token = 0;
    let mut manager = None;
    unsafe {
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.context("Missing DXGI manager")?;
        manager.ResetDevice(device, token)?;
        Ok(manager)
    }
}

pub(super) struct Transform {
    pub mft: IMFTransform,
    pub input: u32,
    pub output: u32,
    pub events: Option<IMFMediaEventGenerator>,
    pub codec: Option<ICodecAPI>,
    activation: IMFActivate,
    manager: Option<IMFDXGIDeviceManager>,
    streaming: bool,
}

impl Transform {
    pub fn open(
        device: &ID3D11Device,
        source: Size,
        format: Format,
        hardware: bool,
    ) -> Result<(Self, Inputs)> {
        let mut choices = Vec::new();
        if hardware && let Ok(adapter) = adapter_attributes(device) {
            choices = encoders(true, Some(&adapter)).unwrap_or_default();
        }
        if choices.is_empty() {
            choices = encoders(hardware, None)?;
        }
        let mut last = anyhow::anyhow!("No compatible H.264 encoder installed");
        for activation in choices {
            match Self::activate(activation, device, source, format, hardware) {
                Ok(result) => return Ok(result),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn activate(
        activation: IMFActivate,
        device: &ID3D11Device,
        source: Size,
        format: Format,
        hardware: bool,
    ) -> Result<(Self, Inputs)> {
        unsafe {
            let mut live = Self {
                mft: activation.ActivateObject()?,
                input: 0,
                output: 0,
                events: None,
                codec: None,
                activation,
                manager: None,
                streaming: false,
            };
            let mft = &live.mft;
            let attrs = mft.GetAttributes().ok();
            if let Some(attrs) = &attrs {
                if hardware || attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                    live.events = Some(mft.cast()?);
                }
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            // E_NOTIMPL means the streams use zero-based consecutive IDs.
            let _ = mft.GetStreamIDs(
                slice::from_mut(&mut live.input),
                slice::from_mut(&mut live.output),
            );
            if hardware {
                let aware = attrs
                    .as_ref()
                    .and_then(|a| a.GetUINT32(&MF_SA_D3D11_AWARE).ok());
                ensure!(
                    aware.is_some_and(|x| x != 0),
                    "Encoder does not accept D3D11 input"
                );
                let manager = device_manager(device)?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
                live.manager = Some(manager);
            }
            if let Ok(codec) = mft.cast::<ICodecAPI>() {
                configure(&codec, format, hardware);
                live.codec = Some(codec);
            }

            // Baseline guarantees no B-pictures. For hardware that only
            // accepts Main or High, the controls above disable reordering.
            let output = media_type(format, MFVideoFormat_H264)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
            if mft.SetOutputType(live.output, &output, 0).is_err() {
                output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
                if mft.SetOutputType(live.output, &output, 0).is_err() {
                    output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
                    mft.SetOutputType(live.output, &output, 0)
                        .context("H.264 output format")?;
                }
            }
            let input = media_type(format, MFVideoFormat_NV12)?;
            if !hardware {
                input.SetUINT32(&MF_MT_DEFAULT_STRIDE, format.size.width)?;
            }
            mft.SetInputType(live.input, &input, 0)
                .context("NV12 input format")?;
            let hints = mft.GetInputStreamAttributes(live.input).ok();
            let samples = Inputs::new(
                device,
                source,
                format,
                live.manager.as_ref(),
                &input,
                hints.as_ref(),
            )?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            live.streaming = true;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok((live, samples))
        }
    }

    pub fn display_name(&self) -> String {
        let mut name = [0u16; 256];
        let mut len = 0;
        if unsafe {
            self.activation
                .GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name, Some(&mut len))
        }
        .is_ok()
            && len > 0
            && len as usize <= name.len()
        {
            String::from_utf16_lossy(&name[..len as usize])
        } else {
            "H.264".to_string()
        }
    }

    pub fn sequence_header(&self) -> Result<Vec<u8>> {
        unsafe {
            let media = self.mft.GetOutputCurrentType(self.output)?;
            let len = media.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)?;
            ensure!(len <= 1 << 20, "Oversized H.264 sequence header");
            let mut header = vec![0; len as usize];
            media.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
            Ok(header)
        }
    }

    pub fn request_idr(&self) {
        if let Some(codec) = &self.codec {
            unsafe {
                let _ = codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &1u32.into());
            }
        }
    }
}

impl Drop for Transform {
    fn drop(&mut self) {
        // Unsaved frames belong to this game only. Flushing avoids waiting
        // for driver events when capture is paused or the window closes.
        unsafe {
            if self.streaming {
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            }
            if self.manager.is_some() {
                let _ = self.mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            }
            let _ = self.activation.ShutdownObject();
        }
        // An NVIDIA worker can still be returning from QueueEvent after
        // ShutdownObject. Hold the COM references a little longer for
        // asynchronous streams. Format negotiation can reject several
        // candidates before BEGIN_STREAMING and needs no per-candidate wait.
        if self.streaming && self.events.is_some() {
            thread::sleep(Duration::from_millis(250));
        }
    }
}
