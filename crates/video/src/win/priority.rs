//! Windows favors the active window on a busy GPU. A game that uses all of it
//! can hold the recorder's small copy and scale jobs back for seconds. Only
//! realtime priority gets past that. NVIDIA's encoder has frozen in realtime
//! with nearly full video memory, so use it only when needed and with room.

use std::time::Duration;

use anyhow::{Result, ensure};
use windows::{
    Wdk::Graphics::Direct3D::*,
    Win32::{
        Foundation::LUID,
        Graphics::{Direct3D11::ID3D11Device, Dxgi::IDXGIDevice},
        System::Threading::GetCurrentProcess,
    },
    core::Interface,
};

use crate::{Event, GpuPriority};

const INTEL: u32 = 0x8086;
/// Several frames at any supported rate. An idle GPU needs under 10 ms.
const HELD_BACK: Duration = Duration::from_millis(100);
/// Leave realtime below the first and return to it above the second.
const LOW_MEMORY: u64 = 512 << 20;
const ENOUGH_MEMORY: u64 = 1024 << 20;

fn next(level: GpuPriority, waited: Duration, free: impl FnOnce() -> Option<u64>) -> GpuPriority {
    match level {
        GpuPriority::High if waited >= HELD_BACK => {
            if free().is_some_and(|free| free >= ENOUGH_MEMORY) {
                GpuPriority::Realtime
            } else {
                GpuPriority::High
            }
        }
        GpuPriority::Realtime if free().is_none_or(|free| free < LOW_MEMORY) => GpuPriority::High,
        level => level,
    }
}

/// Unused video memory across all programs. DXGI only knows our own budget.
fn free_memory(adapter: LUID, total: u64) -> Option<u64> {
    let query = |kind, segment| {
        let mut query = D3DKMT_QUERYSTATISTICS {
            Type: kind,
            AdapterLuid: adapter,
            ..Default::default()
        };
        query.Anonymous.QuerySegment.SegmentId = segment;
        // SAFETY: the kernel fills the result for this query in place.
        let status = unsafe { D3DKMTQueryStatistics(&raw mut query) };
        status.is_ok().then_some(query.QueryResult)
    };
    // SAFETY: each query type fills the union field read here.
    unsafe {
        let segments = query(D3DKMT_QUERYSTATISTICS_ADAPTER, 0)?
            .AdapterInformation
            .NbSegments;
        let mut used = 0;
        for segment in 0..segments {
            let info = query(D3DKMT_QUERYSTATISTICS_SEGMENT, segment)?.SegmentInformation;
            // Aperture segments are system memory.
            if info.Aperture == 0 {
                used += info.BytesResident;
            }
        }
        Some(total.saturating_sub(used))
    }
}

fn set(level: GpuPriority) -> Result<()> {
    let class = match level {
        GpuPriority::Normal => D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL,
        GpuPriority::High => D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH,
        GpuPriority::Realtime => D3DKMT_SCHEDULINGPRIORITYCLASS_REALTIME,
    };
    let status = unsafe { D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), class) };
    ensure!(status.is_ok(), "Windows refused ({:#010x})", status.0);
    Ok(())
}

/// Applies to the whole recorder, which does no other GPU work.
pub(super) struct Priority {
    level: GpuPriority,
    adapter: LUID,
    memory: u64,
}

impl Priority {
    pub fn new(device: &ID3D11Device, emit: &mut impl FnMut(Event)) -> Result<Self> {
        let gpu = unsafe { device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()? };
        let mut priority = Self {
            level: GpuPriority::High,
            adapter: gpu.AdapterLuid,
            memory: gpu.DedicatedVideoMemory as u64,
        };
        // OBS leaves Intel alone too.
        if gpu.VendorId == INTEL {
            priority.change(GpuPriority::Normal, emit);
        } else {
            priority.setup(emit);
        }
        Ok(priority)
    }

    /// Even creating an encoder can wait behind the game. Do that with the
    /// highest priority there is room for, then call `ready`.
    pub fn setup(&mut self, emit: &mut impl FnMut(Event)) {
        self.update(HELD_BACK, emit);
    }

    pub fn ready(&mut self, emit: &mut impl FnMut(Event)) {
        if self.level != GpuPriority::Normal {
            self.change(GpuPriority::High, emit);
        }
    }

    /// `waited` is how long the encoder has needed for a frame.
    pub fn update(&mut self, waited: Duration, emit: &mut impl FnMut(Event)) {
        let level = next(self.level, waited, || {
            free_memory(self.adapter, self.memory)
        });
        if level != self.level {
            self.change(level, emit);
        }
    }

    fn change(&mut self, level: GpuPriority, emit: &mut impl FnMut(Event)) {
        // Don't ask again for each frame if Windows refuses.
        self.level = level;
        emit(Event::Priority(
            set(level).map(|_| level).map_err(|e| format!("{e:#}")),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_needs_a_held_back_encoder_and_free_memory() {
        use GpuPriority::*;
        let ms = Duration::from_millis;
        for (level, waited, free_mb, expected) in [
            (High, 16, Some(8000), High),
            (High, 150, Some(8000), Realtime),
            (High, 150, Some(700), High),
            (High, 150, None, High),
            // It keeps the priority that made the encoder fast again.
            (Realtime, 5, Some(8000), Realtime),
            (Realtime, 5, Some(700), Realtime),
            (Realtime, 5, Some(400), High),
            (Realtime, 5, None, High),
            (Normal, 500, Some(8000), Normal),
        ] {
            let free = free_mb.map(|mb| mb << 20);
            assert_eq!(next(level, ms(waited), || free), expected);
        }
    }
}
