//! Event-driven WASAPI loopback. Process capture includes the target's children
//! only. Failure never broadens the capture scope to system audio.
use anyhow::{Context, Result, ensure};
use reclip_core::Audio;
use std::sync::atomic::{AtomicBool, Ordering};
use wasapi::{
    AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, Handle, SampleType, StreamMode,
    WaveFormat,
};
use windows_sys::Win32::System::{
    Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
};

use super::{
    audio_clock::{Packet, deliver, take_pcm},
    audio_route::{self, Route},
};
use crate::replay::{PCM_FRAME, SAMPLE_RATE, SECOND, Sound};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Stream {
    // Release the capture service before its client, then close the event.
    packets: AudioCaptureClient,
    client: AudioClient,
    event: Handle,
}

fn start_stream(route: Route, stop: &AtomicBool) -> Result<Option<Stream>> {
    let mut client = match route {
        Route::Game(pid) => AudioClient::new_application_loopback_client(pid, true)
            .join()
            .context("Game audio requires a Windows version with process loopback")?,
        // Activate the render interface class so Windows can move this shared
        // loopback stream when the user changes the default playback device.
        Route::FollowDefault => AudioClient::new_default_device_client(Direction::Render).join()?,
        Route::FixedDefault => DeviceEnumerator::new()?
            .get_default_device(Direction::Render)?
            .get_iaudioclient()?,
    };
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let format = WaveFormat::new(16, 16, SampleType::Int, SAMPLE_RATE as usize, 2, None);
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: 0,
    };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let event = client.set_get_eventhandle()?;
    let stream = Stream {
        packets: client.get_audiocaptureclient()?,
        client,
        event,
    };
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    stream.client.start_stream()?;
    Ok(Some(stream))
}

pub fn capture_audio(
    pid: u32,
    scope: Audio,
    stop: &AtomicBool,
    mut push: impl FnMut(Sound),
) -> Result<()> {
    if scope == Audio::Off || stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let result = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
    ensure!(result >= 0, "Cannot initialize audio COM (0x{result:08X})");
    let _apartment = Apartment;
    let mut frequency = 0i64;
    ensure!(
        unsafe { QueryPerformanceFrequency(&mut frequency) } != 0 && frequency > 0,
        "Cannot read audio clock"
    );
    let Some(stream) = audio_route::start(pid, scope, stop, |route| start_stream(route, stop))?
    else {
        return Ok(());
    };
    let mut batch = Vec::with_capacity(8);
    let mut pcm = Vec::new();
    while !stop.load(Ordering::Acquire) {
        // A silent output need not signal. Poll once on timeout too, since
        // invalidated devices may stop signaling without sending a final event.
        let _ = stream.event.wait_for_event(200);
        let mut total = 0;
        while !stop.load(Ordering::Acquire) && total < SAMPLE_RATE {
            let frames = stream.packets.get_next_packet_size()?.unwrap_or(0);
            if frames == 0 {
                break;
            }
            ensure!(frames <= SAMPLE_RATE, "Invalid loopback packet size");
            pcm.resize(frames as usize * PCM_FRAME, 0);
            let (read, info) = stream.packets.read_from_device(&mut pcm)?;
            if read == 0 {
                break;
            }
            pcm.truncate(read as usize * PCM_FRAME);
            batch.push(Packet {
                timestamp: (!info.flags.timestamp_error).then_some(info.timestamp),
                frames: read,
                pcm: take_pcm(&mut pcm, info.flags.silent),
            });
            total += read;
        }
        if !batch.is_empty() {
            let mut now = 0i64;
            ensure!(
                unsafe { QueryPerformanceCounter(&mut now) } != 0,
                "Audio clock stopped"
            );
            let tick = (i128::from(now) * i128::from(SECOND) / i128::from(frequency)) as u64;
            deliver(&mut batch, tick, &mut push);
        }
    }
    stream.client.stop_stream()?;
    Ok(())
}
