//! Event-driven WASAPI loopback. Process capture includes the target's children
//! only. Failure never broadens the capture scope to system audio.
use anyhow::{Context, Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};
use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

use super::audio_clock::{Packet, deliver};
use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

use crate::replay::{PCM_FRAME, SAMPLE_RATE, SECOND, Sound};
use reclip_core::Audio;

pub fn capture_audio(
    pid: u32,
    scope: Audio,
    stop: &AtomicBool,
    mut push: impl FnMut(Sound),
) -> Result<()> {
    let result = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
    ensure!(result >= 0, "Cannot initialize audio COM (0x{result:08X})");
    let _apartment = Apartment;
    let mut client = match scope {
        Audio::Game => AudioClient::new_application_loopback_client(pid, true)
            .join()
            .context("Game audio requires a Windows version with process loopback")?,
        Audio::System => DeviceEnumerator::new()?
            .get_default_device(Direction::Render)?
            .get_iaudioclient()?,
        Audio::Off => return Ok(()),
    };
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let format = WaveFormat::new(16, 16, SampleType::Int, SAMPLE_RATE as usize, 2, None);
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: 0,
    };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let event = client.set_get_eventhandle()?;
    let packets = client.get_audiocaptureclient()?;
    let mut frequency = 0i64;
    ensure!(
        unsafe { QueryPerformanceFrequency(&mut frequency) } != 0 && frequency > 0,
        "Cannot read audio clock"
    );
    let mut batch = Vec::with_capacity(8);
    let mut pcm = Vec::new();
    client.start_stream()?;
    while !stop.load(Ordering::Acquire) {
        // A silent output need not signal. Poll once on timeout too, since
        // invalidated devices may stop signaling without sending a final event.
        let _ = event.wait_for_event(200);
        let mut total = 0;
        while !stop.load(Ordering::Acquire) && total < SAMPLE_RATE {
            let frames = packets.get_next_packet_size()?.unwrap_or(0);
            if frames == 0 {
                break;
            }
            ensure!(frames <= SAMPLE_RATE, "Invalid loopback packet size");
            pcm.resize(frames as usize * PCM_FRAME, 0);
            let (read, info) = packets.read_from_device(&mut pcm)?;
            if read == 0 {
                break;
            }
            pcm.truncate(read as usize * PCM_FRAME);
            batch.push(Packet {
                timestamp: (!info.flags.timestamp_error).then_some(info.timestamp),
                frames: read,
                pcm: if info.flags.silent {
                    Vec::new()
                } else {
                    std::mem::take(&mut pcm)
                },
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
    client.stop_stream()?;
    Ok(())
}
