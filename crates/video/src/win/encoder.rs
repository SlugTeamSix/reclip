//! Asynchronous MFTs grant an input credit per METransformNeedInput and permit
//! exactly one ProcessOutput per METransformHaveOutput. Never block on GetEvent,
//! even if a driver stops sending events during minimize or device removal.

use std::{
    mem::ManuallyDrop,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use windows::Win32::{Graphics::Direct3D11::ID3D11Device, Media::MediaFoundation::*};

use super::{
    capture::Frame,
    samples::{Inputs, Locked},
    transform::Transform,
};
use crate::{
    Event,
    bitstream::AccessUnits,
    timing::{Format, SECOND, Size, Timeline, wait_for_input},
};

pub(super) struct Encoder {
    // Release the MFT's references to input samples before dropping the allocator.
    transform: Transform,
    inputs: Inputs,
    output: Option<IMFSample>,
    headers: AccessUnits,
    format: Format,
    credits: u32,
    submitted: Option<Instant>,
    took: Duration,
    timeline: Timeline,
    received: bool,
    next_idr: u64,
    without_output: u32,
    without_key: u32,
}

impl Encoder {
    pub fn new(device: &ID3D11Device, size: Size, format: Format, hardware: bool) -> Result<Self> {
        let (transform, inputs) = Transform::open(device, size, format, hardware)?;
        let output = output_sample(&transform, format)?;
        Ok(Self {
            transform,
            inputs,
            output,
            format,
            headers: AccessUnits::default(),
            credits: 0,
            submitted: None,
            took: Duration::ZERO,
            timeline: Timeline::default(),
            received: false,
            next_idr: 0,
            without_output: 0,
            without_key: 0,
        })
    }

    pub fn started(&self, hardware: bool) -> Event {
        Event::Started {
            encoder: self.transform.display_name(),
            hardware,
            width: self.format.size.width,
            height: self.format.size.height,
            fps: self.format.fps,
        }
    }

    /// START_OF_STREAM is already sent. Wait for the first asynchronous
    /// input credit before starting WGC, since a static window may send
    /// only one frame. Never wait for credits during normal recording.
    pub fn ready_to_start(
        &mut self,
        running: impl Fn() -> bool,
        emit: &mut impl FnMut(Event),
    ) -> Result<bool> {
        if self.transform.events.is_none() {
            return Ok(running());
        }
        wait_for_input(Duration::from_secs(2), running, || {
            self.pump(emit)?;
            Ok(self.credits > 0)
        })
    }

    pub fn frame(&mut self, frame: Frame, emit: &mut impl FnMut(Event)) -> Result<()> {
        // Count only live capture opportunities. A minimized or static window
        // can legitimately send no frames for a long time.
        self.without_output += 1;
        ensure!(
            self.without_output <= (self.format.fps * 3).max(12),
            "The H.264 encoder stopped responding"
        );
        if self.transform.events.is_some() && self.credits == 0 {
            return Ok(());
        }
        let qpc = frame.qpc;
        let sample = self.inputs.convert(&frame.texture()?, frame.size)?;
        drop(frame);
        if let Some(sample) = sample {
            self.submit(sample, qpc, emit)?;
        }
        Ok(())
    }

    fn submit(&mut self, sample: IMFSample, qpc: u64, emit: &mut impl FnMut(Event)) -> Result<()> {
        let idr = qpc >= self.next_idr;
        if idr {
            // Frame-count GOPs can span several seconds in a slow or static
            // game. Also request an IDR on a wall-clock boundary.
            self.transform.request_idr();
        }
        let accepted = self.timeline.submit(qpc, |ticks| unsafe {
            sample.SetSampleTime(ticks)?;
            sample.SetSampleDuration(self.format.frame_ticks() as i64)?;
            let result = self
                .transform
                .mft
                .ProcessInput(self.transform.input, &sample, 0);
            // Some drivers apply backpressure even after a NeedInput event.
            // Drop just this frame and drain ready output. Keep the credit,
            // the keyframe request and the existing replay for the next frame.
            if matches!(&result, Err(e) if e.code() == MF_E_NOTACCEPTING) {
                return Ok(false);
            }
            result.context("Submitting NV12 frame")?;
            Ok(true)
        })?;
        if accepted && idr {
            self.next_idr = qpc + SECOND;
        }
        if self.transform.events.is_some() {
            if accepted {
                self.credits -= 1;
                self.submitted.get_or_insert_with(Instant::now);
            } else {
                self.pump(emit)?;
            }
        } else {
            // Synchronous transforms are pulled until they need another input.
            for _ in 0..64 {
                if !self.read(emit)? {
                    return Ok(());
                }
            }
            bail!("Unexpected number of synchronous H.264 outputs");
        }
        Ok(())
    }

    /// How long the newest frame took, or has been in the works so far. The
    /// GPU has to finish scaling it before the encoder can start.
    pub fn waited(&self) -> Duration {
        self.submitted.map_or(self.took, |at| at.elapsed())
    }

    pub fn pump(&mut self, emit: &mut impl FnMut(Event)) -> Result<()> {
        for _ in 0..64 {
            let Some(events) = &self.transform.events else {
                break;
            };
            let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => break,
                Err(e) => return Err(e.into()),
            };
            let kind = unsafe {
                event.GetStatus()?.ok()?;
                event.GetType()? as i32
            };
            if kind == METransformNeedInput.0 {
                self.credits = self.credits.saturating_add(1);
                if let Some(at) = self.submitted.take() {
                    self.took = at.elapsed();
                }
            } else if kind == METransformHaveOutput.0 {
                self.read(emit)?;
            } else if kind == MEError.0 {
                bail!("Hardware H.264 encoder reported an error");
            }
        }
        Ok(())
    }

    /// False indicates MF_E_TRANSFORM_NEED_MORE_INPUT.
    fn read(&mut self, emit: &mut impl FnMut(Event)) -> Result<bool> {
        let stream = self.transform.output;
        if let Some(sample) = &self.output {
            unsafe {
                sample.DeleteAllItems()?;
                sample.SetSampleTime(-1)?;
                sample.GetBufferByIndex(0)?.SetCurrentLength(0)?;
            }
        }
        let mut slot = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: stream,
            pSample: ManuallyDrop::new(self.output.clone()),
            ..Default::default()
        }];
        let mut status = 0;
        let (result, sample) = unsafe {
            let result = self.transform.mft.ProcessOutput(0, &mut slot, &mut status);
            // Both fields use ManuallyDrop in the bindings. Release in-band
            // events and any sample even on NEED_MORE_INPUT or format change.
            drop(ManuallyDrop::take(&mut slot[0].pEvents));
            (result, ManuallyDrop::take(&mut slot[0].pSample))
        };
        match result {
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                self.update_output_type()?;
                return Ok(true);
            }
            Err(e) => return Err(e.into()),
            Ok(()) => {}
        }
        let no_sample = MFT_OUTPUT_DATA_BUFFER_NO_SAMPLE.0 as u32;
        if slot[0].dwStatus & no_sample != no_sample
            && let Some(sample) = sample
        {
            self.deliver(&sample, emit)?;
        }
        Ok(true)
    }

    fn update_output_type(&mut self) -> Result<()> {
        let stream = self.transform.output;
        let mft = &self.transform.mft;
        unsafe {
            let next = mft.GetOutputAvailableType(stream, 0)?;
            let geometry = next.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let size = self.format.size;
            ensure!(
                next.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_H264
                    && geometry == (u64::from(size.width) << 32 | u64::from(size.height)),
                "The encoder changed its frame format during capture"
            );
            mft.SetOutputType(stream, &next, 0)?;
        }
        self.output = output_sample(&self.transform, self.format)?;
        if let Ok(header) = self.transform.sequence_header() {
            self.headers.sequence_header(&header)?;
        }
        Ok(())
    }

    fn deliver(&mut self, sample: &IMFSample, emit: &mut impl FnMut(Event)) -> Result<()> {
        if !self.received
            && let Ok(header) = self.transform.sequence_header()
        {
            self.headers.sequence_header(&header)?;
        }
        let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
        let packet = self.headers.packet(Locked::new(&buffer)?.bytes())?;
        let Some((key, data)) = packet else {
            return Ok(());
        };

        let pts = self
            .timeline
            .receive(unsafe { sample.GetSampleTime().ok() })?;
        self.received = true;
        if key {
            self.next_idr = self.next_idr.max(pts + SECOND);
        }
        self.without_output = 0;
        self.without_key = if key { 0 } else { self.without_key + 1 };
        ensure!(
            self.without_key <= self.format.fps * 5,
            "The encoder stopped producing keyframes"
        );
        emit(Event::Packet {
            pts_100ns: pts,
            duration_100ns: self.format.frame_ticks(),
            key,
            data,
        });
        Ok(())
    }
}

fn output_sample(transform: &Transform, format: Format) -> Result<Option<IMFSample>> {
    unsafe {
        let info = transform.mft.GetOutputStreamInfo(transform.output)?;
        let provides =
            MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        if info.dwFlags & provides as u32 != 0 {
            return Ok(None);
        }
        // Reuse one compressed output scratch allocation. Replay storage owns
        // a compact copy by the time the next ProcessOutput call runs.
        let sample = MFCreateSample()?;
        let size = if info.cbSize == 0 {
            format.size.width * format.size.height * 2
        } else {
            info.cbSize
        };
        let align = if info.cbAlignment.is_power_of_two() {
            info.cbAlignment - 1
        } else {
            info.cbAlignment
        };
        let buffer = MFCreateAlignedMemoryBuffer(size, align)?;
        sample.AddBuffer(&buffer)?;
        Ok(Some(sample))
    }
}

#[cfg(test)]
mod smoke;
