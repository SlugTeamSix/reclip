//! Audio-only Source Reader. Deselect video and unused audio before asking
//! for any sample so Media Foundation never buffers a queue of unread frames.
use std::{ffi::c_void, mem::transmute, path::Path, ptr::null_mut, sync::OnceLock};

use anyhow::{Context, Result, ensure};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{HRESULT, HSTRING, Interface, PCWSTR, s, w},
};

use super::Apartment;
use crate::waveform::Block;

type Export = unsafe extern "system" fn() -> isize;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type MediaType = unsafe extern "system" fn(*mut *mut c_void) -> HRESULT;
type SourceReader = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT;

struct Api {
    start: Startup,
    shutdown: Shutdown,
    media_type: MediaType,
    reader: SourceReader,
}

impl Api {
    // On Windows N, an eager import of either DLL would prevent even
    // --version or opening the recorder's Media Feature Pack guidance.
    fn get() -> Result<&'static Self> {
        static API: OnceLock<Result<Api>> = OnceLock::new();
        // SAFETY: Only fixed system modules are loaded and pinned for the
        // process lifetime. These four names and ABIs match mfapi.h and
        // mfreadwrite.h. All subsequent COM calls use the SDK bindings.
        let api = API.get_or_init(|| unsafe {
            let platform = LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let reader = LoadLibraryExW(w!("mfreadwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)?;
            let get = |dll, name| GetProcAddress(dll, name).context("Missing media function");
            Ok(Self {
                start: transmute::<Export, Startup>(get(platform, s!("MFStartup"))?),
                shutdown: transmute::<Export, Shutdown>(get(platform, s!("MFShutdown"))?),
                media_type: transmute::<Export, MediaType>(get(platform, s!("MFCreateMediaType"))?),
                reader: transmute::<Export, SourceReader>(get(
                    reader,
                    s!("MFCreateSourceReaderFromURL"),
                )?),
            })
        });
        api.as_ref()
            .map_err(|error| anyhow::anyhow!("Waveform decoder unavailable: {error}"))
    }
}

struct Runtime(&'static Api);

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: Each successful startup is balanced on its own worker,
        // after the reader has been dropped but before leaving the MTA.
        unsafe {
            let _ = (self.0.shutdown)();
        }
    }
}

pub(crate) struct AudioReader {
    reader: IMFSourceReader,
    index: u32,
    pub rate: u32,
    channels: usize,
    _runtime: Runtime,
    _apartment: Apartment,
}

impl AudioReader {
    /// Open one track by its place in the file. `split` is the number of
    /// tracks in a recognized Reclip recording.
    pub fn open(
        path: &Path,
        ordinal: u32,
        split: Option<usize>,
        _duration_ms: u64,
    ) -> Result<Self> {
        let path = HSTRING::from(std::path::absolute(path)?.as_path());
        let apartment = Apartment::enter()?;
        let api = Api::get()?;
        // SAFETY: The full local filename lives through creation. Successful
        // factories return one owned COM reference each. All calls run on
        // this background thread within the initialized runtime.
        unsafe {
            (api.start)(MF_VERSION, MFSTARTUP_NOSOCKET).ok()?;
            let runtime = Runtime(api);
            let mut raw = null_mut();
            (api.reader)(PCWSTR(path.as_ptr()), null_mut(), &mut raw).ok()?;
            ensure!(!raw.is_null(), "Missing Windows source reader");
            let reader = IMFSourceReader::from_raw(raw);
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            let index = stream(&reader, ordinal, split)?;
            reader.SetStreamSelection(index, true)?;
            let mut raw = null_mut();
            (api.media_type)(&mut raw).ok()?;
            ensure!(!raw.is_null(), "Missing Windows audio media type");
            let pcm = IMFMediaType::from_raw(raw);
            pcm.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            pcm.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            pcm.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            reader.SetCurrentMediaType(index, None, &pcm)?;
            let (rate, channels) = format(&reader, index)?;
            if ordinal > 0 {
                ensure!(
                    rate == 48_000 && channels == if ordinal == 2 { 1 } else { 2 },
                    "Invalid decoded Reclip stem"
                );
            }
            Ok(Self {
                reader,
                index,
                rate,
                channels,
                _runtime: runtime,
                _apartment: apartment,
            })
        }
    }

    pub fn read(&mut self, block: &mut Block, stop: &dyn Fn() -> bool) -> Result<bool> {
        // SAFETY: A synchronous reader writes into live stack slots. Only
        // inspect returned samples while the reader and runtime are live.
        unsafe {
            while !stop() {
                let mut flags = 0;
                let mut timestamp = 0;
                let mut sample = None;
                self.reader.ReadSample(
                    self.index,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )?;
                ensure!(
                    flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0,
                    "Audio decoder failed"
                );
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    return Ok(false);
                }
                if flags
                    & (MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0
                        | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) as u32
                    != 0
                {
                    ensure!(
                        format(&self.reader, self.index)? == (self.rate, self.channels),
                        "Audio format changed"
                    );
                }
                // STREAMTICK signals a gap, not end of stream. Timestamp
                // each new block independently in 100 ns presentation units.
                if let Some(sample) = sample {
                    let frame = (i128::from(timestamp) * i128::from(self.rate) + 5_000_000)
                        .div_euclid(10_000_000) as i64;
                    read_pcm(&sample, frame, self.channels, block)?;
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

fn stream(reader: &IMFSourceReader, ordinal: u32, split: Option<usize>) -> Result<u32> {
    let Some(tracks) = split else {
        ensure!(ordinal == 0, "This clip has no separate tracks");
        return Ok(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32);
    };
    // 'marked_split' has verified the MP4 track IDs, order and labels.
    // Require the same audio layout from this decoder before using any
    // track. Never fall back to the mix for a solo stem.
    let (mut streams, mut formats) = (Vec::new(), Vec::new());
    // SAFETY: Query a few streams while the validated reader is alive.
    unsafe {
        for index in 0..=tracks as u32 {
            let ty = reader.GetNativeMediaType(index, 0)?;
            if ty.GetGUID(&MF_MT_MAJOR_TYPE)? == MFMediaType_Audio {
                ensure!(
                    ty.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? == 48_000,
                    "Unexpected Reclip audio layout"
                );
                streams.push(index);
                formats.push((
                    ty.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?,
                    ty.GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)?
                        .saturating_mul(8),
                ));
                // Some source handlers expose only decodable streams.
                // The video track isn't needed once all of them are present.
                if streams.len() == tracks {
                    break;
                }
            }
        }
    }
    let order = crate::track_order(&formats, tracks)?;
    let position = order.get(ordinal as usize).context("Missing audio track")?;
    Ok(streams[*position as usize])
}

fn format(reader: &IMFSourceReader, index: u32) -> Result<(u32, usize)> {
    // SAFETY: Validate the actual decoded format before interpreting bytes.
    unsafe {
        let ty = reader.GetCurrentMediaType(index)?;
        let channels = ty.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
        let rate = ty.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
        ensure!(
            ty.GetGUID(&MF_MT_SUBTYPE)? == MFAudioFormat_PCM
                && ty.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)? == 16
                && (1..=8).contains(&channels)
                && (8_000..=192_000).contains(&rate)
                && ty.GetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT)? == 2 * channels,
            "Unsupported Windows waveform format"
        );
        Ok((rate, channels as usize))
    }
}

fn read_pcm(sample: &IMFSample, start: i64, channels: usize, block: &mut Block) -> Result<()> {
    // SAFETY: The slice is bounded by the valid byte count of the locked
    // buffer and cannot outlive the lock. Copy into the reusable block and
    // release even if the sample is malformed.
    unsafe {
        ensure!(
            sample.GetTotalLength()? <= 1024 * 1024,
            "Oversized audio sample"
        );
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = null_mut();
        let mut capacity = 0;
        let mut len = 0;
        buffer.Lock(&mut data, Some(&mut capacity), Some(&mut len))?;
        let result = if !data.is_null() && len <= capacity && len <= 1024 * 1024 {
            block.set(
                start,
                channels,
                std::slice::from_raw_parts(data, len as usize),
            )
        } else {
            Err(anyhow::anyhow!("Invalid waveform samples"))
        };
        buffer.Unlock()?;
        result
    }
}
