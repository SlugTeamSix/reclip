# Recorder memory in Preview 9

After warmup, median private resident memory rose by **1.55 MiB** with a 30-second replay and **2.41 MiB** with a 120-second replay in separate 20-minute tests. The buffer retained a fixed amount of data in the 24-hour simulations below. Slower growth and Windows driver memory still need testing on a physical PC.

## Continuous recording and saves

The Windows x64 test build ran under Wine 11 with the gallery closed. A six-second H.264 loop from FFmpeg’s `testsrc2` replaced game capture and video encoding. It used 9 MiB plus fresh allocations for each 1080p60 frame at 12.6 Mbps, with one keyframe per second. Virtual WASAPI devices supplied 48 kHz game and mic audio. The tray controller, buffer, F8 shortcut, AAC encoder, MP4 writer, library and save overlay ran normally.

| Replay and audio | Saves | 6–7 min | 19–20 min | Change | Peak observed |
| --- | ---: | ---: | ---: | ---: | ---: |
| 30 s, mix and separate tracks | 40 | 85.44 | 86.99 | +1.55 | 89.90 |
| 120 s, mix only | 12 | 262.91 | 265.32 | +2.41 | 267.06 |

The table compares one-minute medians in MiB. We sampled Linux `smaps_rollup` private clean plus private dirty memory every 0.11–0.12 seconds on average, including saves. Peaks can fall between samples. Both processes settled at nine threads and 52 host file descriptors. Wine returned zero for the Windows handle counters, so we excluded those readings.

The test sent F8 in pairs four seconds apart. With a 30-second replay, clips lasted 30.35–30.50 seconds and overlapped by 26.35–26.47 seconds. At 120 seconds, they lasted 120.00–120.97 seconds and overlapped by 116.90–117.00 seconds. All 52 overlays received the correct duration to the nearest millisecond.

## Isolating memory growth

- With no saves and a 30-second replay, the median stayed at 84.06 MiB in minutes 6–7 and 15–16.
- Two runs counted live Rust allocations before each keyframe. After subtracting video and audio payloads, medians changed from 9.562 to 9.568 MiB at 30 seconds (minutes 6–7 vs. 13–14) and 10.937 to 10.950 MiB at 120 seconds (minutes 2–3 vs. 5–6). These figures include packet metadata and the source loop, and exclude native driver allocations.
- Between two full replays, we ran 100 short sessions with mic mute and unmute. All 102 starts had zero buffered packets. Live Rust allocations across those starts varied by 2,217 bytes. Both long pauses returned to six threads and 41 host file descriptors, with private resident medians of 79.57 and 86.99 MiB. Freed memory can stay resident for reuse.

The two instrumented runs showed how much packet counts affected the totals. On this x64 build the allocator requested 64 bytes per video `Arc` and 48 per audio `Arc` in addition to the payload. Subtracting both allocations per buffered packet, the median for **every full minute** after filling was 9,630,888 bytes in 453 other allocations at 30 seconds and 9,877,421 bytes in 543 at 120 seconds.

### Rapid saves

In a fresh three-minute run, F8 saved 40 clips at three-second intervals with a 30-second replay and separate tracks. We sampled about two seconds after each press, after publication. From saves 2–40, the recorder returned to 453 live Rust allocations outside buffered packets, varying by only 437 bytes. From saves 10–40, total resident memory held at 108.895 MiB and anonymous memory at 85.832 MiB. Private resident memory moved from 86.465 to 88.887 MiB in that span. Private page counts can change when memory is shared. This test found no accumulation of live Rust allocations between saves.

[Per-save data](measurements/preview9-rapid-saves.csv) gives half-second medians for process counters, one-second medians for anonymous memory and the corresponding keyframe’s Rust sample.

[Minute-by-minute data](measurements/preview9-recorder.csv) includes sample counts, medians and peaks. Blank Rust fields indicate runs without allocator instrumentation.

Across the five runs with saves, all 136 MP4s matched the source sequence byte for byte across 400,751 video samples, with correct timestamps and keyframe positions. FFmpeg decoded all 352 AAC streams and the full video of 18 files. A 1.2-second sample per audio track confirmed 500 Hz mic and 1 kHz playback tones in the mix and on the corresponding separate tracks.

## Reproduce the accelerated test

[The opt-in test](../crates/recorder/src/replay/soak.rs) needs no game, FFmpeg or audio device. It advances packet timestamps as fast as possible. The default covers 600 seconds per configuration. Allow about 450 MiB for the test process with the longer replay and pending snapshots. To repeat the full run in PowerShell, use the following commands.

```powershell
$env:RECLIP_SOAK_SECONDS = '86400'
cargo test --locked --release -p reclip-recorder replay::soak -- --ignored --nocapture --test-threads=1
Remove-Item Env:RECLIP_SOAK_SECONDS
```

Linux and the Windows x64 test binary under Wine 11 each passed **24 simulated hours per setting**. The test varies packet sizes at the configured video rate and interleaves 10 ms packets of stereo game audio and mono microphone audio. After the replay filled, it checked allocated packet capacity and the number of frames and audio packets at every whole second.

| Setting | Payload at each check | Snapshots |
| --- | ---: | ---: |
| Balanced, 30 s | 53,640,000 bytes | 21,593 |
| High, 120 s | 334,560,000 bytes | 21,571 |

Every four seconds the test took another snapshot, keeping up to two outstanding. It checked that overlapping frames shared their original allocations and that each expired snapshot released its oldest video, playback and mic packets. The payload totals exclude queue metadata, spare allocator pages and packets held only by pending saves. This test skips decoding, encoding and file output.

## Check a physical Windows PC

Use the [local measurement script](../tools/Measure-Reclip.ps1) in an ordinary game session. For a two-hour recording at ten-second intervals, run this in PowerShell from the repository root.

```powershell
.\tools\Measure-Reclip.ps1 -Seconds 7200 -IntervalSeconds 10 -PrivateWorkingSet -Csv .\tray-session.csv | Out-Null
```

Close the gallery and keep the same replay length, game, recording quality and audio settings. Save occasionally and note the times. Compare the first and last few minutes **after** the buffer has filled. A rise in committed memory, private working set, handles or threads that repeats with each identical operation is worth investigating. Include a separate run with the gallery open using `-Gallery` and a different CSV path.
