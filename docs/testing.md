# Building and testing Reclip

## Run the preview

Extract the ZIP and keep both executables together. Double-click `reclip.exe`. It starts the tray process and opens the gallery. A second launch reopens the existing instance. No installer, browser runtime, FFmpeg download or administrator rights are required for the Windows app.

| PowerShell command | Effect |
| --- | --- |
| `.\reclip.exe` | Open the gallery |
| `.\reclip.exe --tray` | Start quietly in the tray |
| `.\reclip.exe --check` | Record a short moving test window and check for sound |
| `.\reclip.exe --exit` | Quit the recorder and finish any pending saves |

The **Test recording** button in **Settings → Recorder** runs the same check when idle or paused. It captures only its own window and process sound, even with **All apps** selected. **Off** skips the tone and audio capture. The check writes a five-second MP4 into the configured clips folder. Close the test window early to cancel.

## First run on a gaming PC

1. Run **Test recording**. Check that the stripe moves in the saved video. With audio enabled, listen for the short tone. Note the encoder and the reported frame count.
2. Open a game in borderless mode. Confirm **Settings → Recorder** names the correct game and shows an encoder. If needed, add its executable under **Open windows**. Check that closing the gallery leaves the tray icon active.
3. With the replay set to 20 seconds, press **F8** after a few seconds and again after 25 seconds. Open both files. Expect a short first clip and roughly 20 seconds in the second. Listen for sync on a visible sound cue.
4. Alt-tab to another app, minimize the game, restore it, then close it. Reclip should keep the game as its source across an ordinary alt-tab, suspend on minimize, refill after restore, and return to idle when the last known game closes. Test **Pause** and **Resume** in the tray.
5. Open a clip, set **I** and **O** between keyframes and export both sizes. Confirm the new files play, that **Copy file** pastes the exported file into Explorer, and that the original is intact. Switch the clips folder and verify the change survives restart.
6. Compare the same in-game scene with recording paused, then with **Performance** and **Balanced**. Keep the gallery closed for all three runs. Check frame times, GPU video encode load, CPU load and memory once the buffer is full. Repeat at 120 seconds and press F8 during play.

If the game fails to record, check whether the built-in test works, whether Windows can capture the game in windowed mode, and which encoder Reclip selected. Note the exact message, Windows edition, GPU and driver version, resolution and preset. Keep personal paths and unrelated window titles out of bug reports.

## Check the gallery

1. Open a folder with enough clips to scroll. Pick a clip near the end, press **Ctrl+L**, and pick another. The sidebar should follow your selection. Narrow the window until the sidebar collapses, then open **Clips**. Long filenames should truncate without pushing recording controls off screen.
2. Drag both handles, then click the ruler just outside the selection. Press **I** or **O** to extend the cut. **Space** should play only the selection. Export, check the original file, and confirm that the notification leaves the trim controls accessible.
3. In **Settings → Recorder**, drag the replay slider to 120 seconds and press the left arrow once. Check for 119 seconds. Try the 20-second preset and confirm all controls remain reachable at minimum window size.
4. Disable automatic detection and select a window manually. Pause and resume with that window open. Pause again and close the window. Resuming should leave Reclip idle. Restore automatic detection if desired.

## Build from source on Windows

Use current stable x64 Rust with the MSVC toolchain, the Visual Studio C++ desktop build tools and a Windows SDK with `fxc.exe`. These commands run locally from the repository root in a Developer PowerShell.

```powershell
cargo build --locked --release --workspace
.\target\release\reclip.exe
```

Build both binaries together so the recorder can find the gallery beside it. If GPUI cannot find the SDK shader compiler, set `GPUI_FXC_PATH` to the full path to `fxc.exe` and rebuild. The release profile uses thin link-time optimization, which makes the first build slower and the executables smaller.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

Run the Windows-only device checks on an interactive desktop with Reclip closed and F8 free. The video tests include real hardware and software H.264 negotiation. A missing encoder can fail its corresponding test even if the other path works.

```powershell
cargo test --locked -p reclip-video win:: -- --ignored --test-threads=1
cargo test --locked -p reclip-recorder tray_hotkey_lifecycle -- --ignored
```

The separate ignored test `copied_file_survives_worker_exit` replaces the Windows clipboard. Run it only on an isolated test desktop.

The media fixtures require `ffmpeg` with libx264 and `ffprobe` on PATH. They create short synthetic videos, cut between keyframes, check timestamps and audio, and independently decode the MP4s.

```powershell
cargo test --locked -p reclip-media --test mp4 -- --ignored --test-threads=1
cargo test --locked -p reclip-recorder mp4_roundtrip -- --ignored
cargo test --locked -p reclip-video cuts_decode -- --ignored
```

Non-Windows builds are a development environment for the gallery, media and replay tests. The Linux gallery uses X11, FFmpeg and SDL2. It does not capture games. Run the full local Linux suite with `SDL_AUDIODRIVER=dummy cargo test --locked --workspace -- --include-ignored`.

## How the recorder works

- [Window selection](../crates/recorder/src/selection.rs) matches executable names and rechecks the process ID and window handle. While idle in the tray, the recorder compares the foreground handle every 750 ms and checks for background launches every six seconds. It skips the capture pipeline when there's no target.
- [Video](../crates/video/src/win) binds [Windows Graphics Capture to a window](https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createforwindow). The preferred path scales the D3D11 texture into an NV12 surface for a hardware Media Foundation H.264 encoder. If the encoder falls behind, it skips frames to bound latency.
- [Audio](../crates/recorder/src/platform/audio.rs) uses WASAPI [process loopback](https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ns-audioclientactivationparams-audioclient_process_loopback_params) or the default output. The recorder matches audio [packet timestamps](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer) to compositor timestamps.
- [Replay](../crates/recorder/src/replay.rs) groups video packets by keyframe and bounds retained media by time, count and bytes. F8 takes a snapshot of shared packet references. A lower-priority [writer](../crates/recorder/src/mux.rs) encodes the saved audio to AAC, packages the existing H.264 stream and publishes the finished MP4 without overwriting an existing file. One additional save may wait behind the active write.
- [The GPUI gallery](../crates/gallery/src) lives in its own process. It exchanges state and commands with the recorder over standard pipes. [Windows playback and editing](../crates/media/src/windows) use native media APIs. The gallery loads the selected clip and visible thumbnails on demand. The sidebar, expanded library, game list and window list render only the visible rows.

## Preview verification

The preview was cross-compiled for Windows x64 on Linux. Local tests covered the replay and muxer, Linux editing and playback, and Windows executables under Wine. The Windows tests included D3D11 color conversion, real F8 registration and file clipboard transfer. A separate test with a simulated window list verified manual pause, resume, stop and rejection of a reused handle. An earlier test build supplied prerecorded frames to check automatic start, F8, suspension, resume and game exit. The ZIP uses the standard GPUI Windows backend and the real capture implementation.

A synthetic stress run fed 150 seconds of 1440p60 H.264 and stereo PCM through the buffer and writer. The last 120 seconds decoded successfully with 7,200 frames. This exercises storage and timing. It cannot establish the cost of live encoding or predict in-game frame rates. Wine lacks the Windows Graphics Capture, encoder and WinRT media behavior needed for a complete gaming test. The interactive checks above remain important.
