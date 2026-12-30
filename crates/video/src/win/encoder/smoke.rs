//! Opt-in checks for a real Windows machine. Generate video on the D3D11
//! device and validate the output without opening a game or writing a file.

use std::{
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use windows::Win32::Graphics::{
    Direct3D11::{ID3D11Device, ID3D11Texture2D},
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};

use super::Encoder;
use crate::{
    Event, nal_units,
    timing::{Format, SECOND, Size},
    win::{Runtime, graphics},
};

fn painted(device: &ID3D11Device, size: Size, color: u32) -> Result<ID3D11Texture2D> {
    let texture = graphics::texture(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, false)?;
    let pixels = vec![color; (size.width * size.height) as usize];
    unsafe {
        device.GetImmediateContext()?.UpdateSubresource(
            &texture,
            0,
            None,
            pixels.as_ptr().cast(),
            size.width * 4,
            0,
        );
    }
    Ok(texture)
}

fn exercise(device: &ID3D11Device, hardware: bool) -> Result<()> {
    let wide = Size {
        width: 1280,
        height: 720,
    };
    let tall = Size {
        width: 640,
        height: 480,
    };
    let format = Format {
        size: wide,
        fps: 30,
        bitrate: 4_000_000,
    };
    let mut enc = Encoder::new(device, wide, format, hardware)?;
    assert!(enc.ready_to_start(|| true, &mut |_| panic!(
        "Unexpected output before first input"
    ))?);
    assert!(enc.transform.events.is_none() || enc.credits > 0);
    eprintln!("{:?}", enc.started(hardware));
    let frames = [
        (wide, painted(device, wide, 0xff3154d1)?),
        (wide, painted(device, wide, 0xff2049c5)?),
        (tall, painted(device, tall, 0xff1c8b6a)?),
        (tall, painted(device, tall, 0xff218262)?),
    ];
    let epoch = 5_000 * SECOND;
    let mut sent = 0;
    let mut packets = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sent < 100 {
        ensure!(
            Instant::now() < deadline,
            "Encoder timed out after {sent} submissions"
        );
        enc.pump(&mut |packet| packets.push(packet))?;
        if enc.transform.events.is_some() && enc.credits == 0 {
            thread::sleep(Duration::from_millis(2));
            continue;
        }
        let index = if sent < 50 { 0 } else { 2 };
        let (size, texture) = &frames[index + sent as usize % 2];
        let Some(sample) = enc.inputs.convert(texture, *size)? else {
            thread::sleep(Duration::from_millis(2));
            continue;
        };
        let qpc = epoch + sent * SECOND / u64::from(format.fps);
        enc.submit(sample, qpc, &mut |packet| packets.push(packet))?;
        sent += 1;
    }
    enc.pump(&mut |packet| packets.push(packet))?;
    ensure!(packets.len() > 60, "Only {} outputs", packets.len());
    let mut key_count = 0;
    let mut previous = None;
    for packet in packets {
        let Event::Packet {
            pts_100ns,
            key,
            data,
            ..
        } = packet
        else {
            anyhow::bail!("Unexpected encoder restart")
        };
        assert!(pts_100ns >= epoch && previous.is_none_or(|prev| prev < pts_100ns));
        if key {
            let kinds: Vec<_> = nal_units(&data).map(|nal| nal[0] & 31).collect();
            assert!([5, 7, 8].iter().all(|k| kinds.contains(k)), "{kinds:?}");
            key_count += 1;
        }
        assert!(key_count > 0);
        previous = Some(pts_100ns);
    }
    ensure!(key_count > 1, "The encoder did not repeat IDRs");
    Ok(())
}

#[test]
#[ignore = "requires a Windows H.264 hardware encoder"]
fn hardware_encoder() -> Result<()> {
    let _runtime = Runtime::enter()?;
    let mut last = None;
    for adapter in graphics::adapters() {
        match graphics::device(adapter.as_ref()).and_then(|d| exercise(&d, true)) {
            Ok(()) => return Ok(()),
            Err(err) => last = Some(err),
        }
    }
    Err(last.context("No display adapters")?)
}

#[test]
#[ignore = "requires Windows Media Foundation and a D3D11 device"]
fn software_encoder() -> Result<()> {
    let _runtime = Runtime::enter()?;
    exercise(&graphics::device(None)?, false)
}

#[test]
#[ignore = "requires D3D11 and Media Foundation buffers"]
fn convert_texture_to_nv12() -> Result<()> {
    use super::Locked;
    use windows::Win32::Media::MediaFoundation::MFCreateMediaType;

    let _runtime = Runtime::enter()?;
    let device = graphics::device(None)?;
    let source = Size {
        width: 640,
        height: 360,
    };
    let resized = Size {
        width: 641,
        height: 481,
    };
    let format = Format {
        size: source,
        fps: 30,
        bitrate: 2_000_000,
    };
    let ty = unsafe { MFCreateMediaType()? };
    let mut inputs = super::Inputs::new(&device, source, format, None, &ty, None)?;
    for (size, color, luma) in [(source, 0xffffffff, 235u8), (resized, 0xffff0000, 63)] {
        let texture = painted(&device, size, color)?;
        let output = inputs
            .convert(&texture, size)?
            .context("Missing converted pixels")?;
        let buffer = unsafe { output.GetBufferByIndex(0)? };
        let lock = Locked::new(&buffer)?;
        let data = lock.bytes();
        let plane = (source.width * source.height) as usize;
        assert_eq!(data.len(), plane * 3 / 2);
        let center = (plane + source.width as usize) / 2;
        assert!(data[center].abs_diff(luma) <= 3, "Luma {}", data[center]);
        if size != source {
            // A 4:3 source in the fixed 16:9 canvas should have black bars.
            // Studio black is 16. Some NVIDIA drivers write 0, which players
            // clamp to the same black.
            assert!(data[0] <= 18, "Luma {}", data[0]);
            assert!(data[plane].abs_diff(128) <= 2);
        }
    }
    Ok(())
}
