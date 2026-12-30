//! Event-driven WASAPI. Process loopback includes the target’s children
//! only. Failure never broadens the capture scope to system audio.
mod inputs;
mod sessions;
pub use inputs::devices;
pub use sessions::sound_apps;

use anyhow::{Context, Result, ensure};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use wasapi::{
    AudioCaptureClient, AudioClient, DeviceEnumerator, Direction, Handle, SampleType, StreamMode,
    WaveFormat,
};
use windows_sys::Win32::System::{
    Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
};

use super::{
    audio_clock::{Packet, PacketClock, take_pcm},
    audio_route::{self, AudioSource, Device, Route},
};
use crate::replay::{MIC_FRAME, PCM_FRAME, SAMPLE_RATE, SECOND, Sound};

struct Apartment;

impl Apartment {
    fn enter() -> Result<Self> {
        let result = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
        ensure!(result >= 0, "Cannot initialize audio COM (0x{result:08X})");
        Ok(Self)
    }
}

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

fn direction(device: Device) -> Direction {
    match device {
        Device::Input => Direction::Capture,
        Device::Output => Direction::Render,
    }
}

fn automatic_client(route: Route) -> Result<AudioClient> {
    Ok(match route {
        Route::Process(pid) => AudioClient::new_application_loopback_client(pid, true)
            .join()
            .context("Recording one app requires a Windows version with process loopback")?,
        // Let Windows follow a change to the default input or output.
        Route::FollowDefault(device) => {
            AudioClient::new_default_device_client(direction(device)).join()?
        }
        Route::FixedDefault(device) => DeviceEnumerator::new()?
            .get_default_device(direction(device))?
            .get_iaudioclient()?,
    })
}

fn start_stream(
    mut client: AudioClient,
    stop: &AtomicBool,
    format: &WaveFormat,
) -> Result<Option<Stream>> {
    if stop.load(Ordering::Acquire) {
        return Ok(None);
    }
    let mode = StreamMode::EventsShared {
        autoconvert: true,
        buffer_duration_hns: 0,
    };
    client.initialize_client(format, Direction::Capture, mode, None)?;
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
    source: AudioSource,
    device: Option<&str>,
    stop: &AtomicBool,
    ready: impl FnOnce(),
    mut push: impl FnMut(Sound),
) -> Result<()> {
    if stop.load(Ordering::Acquire) {
        return Ok(());
    }
    let _apartment = Apartment::enter()?;
    let mut frequency = 0i64;
    ensure!(
        unsafe { QueryPerformanceFrequency(&mut frequency) } != 0 && frequency > 0,
        "Cannot read audio clock"
    );
    // The default one-channel mask in wasapi is front left. Explicitly
    // request center so Windows downmixes multi-channel inputs to mono.
    let (frame, mask) = if source == AudioSource::Microphone {
        (MIC_FRAME, Some(wasapi::SPEAKER_FRONT_CENTER))
    } else {
        (PCM_FRAME, None)
    };
    let format = WaveFormat::new(
        16,
        16,
        SampleType::Int,
        SAMPLE_RATE as usize,
        frame / 2,
        mask,
    );
    let open = |client| start_stream(client, stop, &format);
    let stream = match (source, device) {
        // A chosen input must never switch to another microphone on failure.
        (AudioSource::Microphone, Some(id)) => {
            let input = inputs::selected(id).context("Selected microphone unavailable")?;
            open(input.get_iaudioclient()?)?
        }
        _ => audio_route::start(source, stop, |route| open(automatic_client(route)?))?,
    };
    let Some(stream) = stream else {
        return Ok(());
    };
    ready();
    let mut last_packet = Instant::now();
    let mut clock = PacketClock::default();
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
            ensure!(frames <= SAMPLE_RATE, "Invalid audio packet size");
            pcm.resize(frames as usize * frame, 0);
            let (read, info) = stream.packets.read_from_device(&mut pcm)?;
            if read == 0 {
                break;
            }
            pcm.truncate(read as usize * frame);
            batch.push(Packet {
                position: info.index,
                discontinuity: info.flags.data_discontinuity,
                timestamp: (!info.flags.timestamp_error).then_some(info.timestamp),
                frames: read,
                pcm: take_pcm(&mut pcm, info.flags.silent, read as usize),
            });
            total += read;
        }
        if !batch.is_empty() {
            last_packet = Instant::now();
            let mut now = 0i64;
            ensure!(
                unsafe { QueryPerformanceCounter(&mut now) } != 0,
                "Audio clock stopped"
            );
            let tick = (i128::from(now) * i128::from(SECOND) / i128::from(frequency)) as u64;
            clock.deliver(&mut batch, tick, &mut push);
        } else if source == AudioSource::Microphone
            && last_packet.elapsed() >= Duration::from_secs(3)
        {
            // Device loss can stop delivery without signaling an error.
            // Even a silent mic normally delivers packets. Loopback can
            // legitimately stop delivering while the game is quiet.
            anyhow::bail!("Microphone stopped delivering packets");
        }
    }
    stream.client.stop_stream()?;
    Ok(())
}
