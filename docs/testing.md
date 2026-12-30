# Building and testing Reclip

## Run the preview

Extract the ZIP and keep both executables together. Double-click `reclip.exe`. It starts the tray process and opens the gallery. A second launch reopens the existing instance. No installer, browser runtime, FFmpeg download or administrator rights are required for the Windows app. Windows 11 N needs the [Media Feature Pack](https://support.microsoft.com/en-us/windows/experience/platform-variants/media-feature-pack-for-windows-n) and a restart. Quit older copies in the tray before updating both executables.

| PowerShell command | Effect |
| --- | --- |
| `.\reclip.exe` | Open the gallery |
| `.\reclip.exe --tray` | Start quietly in the tray |
| `.\reclip.exe --check` | Record a short moving test window and check for sound |
| `.\reclip.exe --exit` | Quit the recorder and finish any pending saves |

The **Test recording** button in **Settings → Recorder** runs the same check when idle or paused. It captures only its own window and process sound, even with **All apps** selected. **Off** skips the tone and audio capture. The check writes a five-second MP4 into the configured clips folder. Close the test window early to cancel.

## Check versions and reminders

Starting with Preview 5, open **Settings → Updates**. Compare the installed version with **Properties → Details → Product version** for each executable. To read both versions in PowerShell without opening the gallery or starting the recorder, pipe the output from these Windows GUI programs.

```powershell
.\reclip.exe --version | Out-String
.\reclip-gallery.exe --version | Out-String
```

1. Press **Check now**. A current build should show the check time and **No newer release found**. With an older build, **View on GitHub** should open the matching release page only when clicked. No ZIP should appear until you choose to download it yourself.
2. Close the banner and reopen Reclip. The same version stays quiet, even after another check. The release is still accessible from **Settings → Updates**. A new version can show a fresh reminder.
3. Turn off **Update reminders** and restart. Check that the box stays unchecked, the tray and gallery stay quiet and no automatic request goes to `api.github.com`. **Check now** should still work. Try it offline to verify the error message. A failed check preserves the last successful check time.
4. While recording, switch the setting on or off and try a manual check. Confirm the active encoder and replay length stay intact. Automatic checks wait for recording, shutdown of the capture session and replay writes to finish.

### Preparing a version

Change `workspace.package.version` in [Cargo.toml](../Cargo.toml), run `cargo check --workspace` to refresh Cargo.lock and build both programs. The [Windows resources](../assets/windows/build.rs), command line, gallery and recorder use that same version. Use the matching tag when publishing a GitHub release, such as `v0.1.0-preview.5` for `0.1.0-preview.5`. A Git tag alone won't trigger a reminder.

The [checker](../crates/recorder/src/updates.rs) compares [semantic versions](https://semver.org/) in the first 100 public [GitHub releases](https://docs.github.com/en/rest/releases/releases#list-releases). It skips drafts and invalid tags. A preview accepts stable and prerelease versions. A stable build skips both prerelease tags and releases marked as prereleases on GitHub. The highest eligible version wins regardless of publication order. The [release link](../crates/core/src/updates.rs) is built from the validated tag and a fixed repository URL.

On Windows, a short-lived [copy of the recorder](../crates/recorder/src/updates/query.rs) uses [WinHTTP](../crates/recorder/src/updates/winhttp.rs). It runs at lower priority and exits after returning a small comparison result through a private pipe. The recorder stops that copy on cancellation, shutdown or a 25-second timeout. Linux development builds use `curl`. Automatic checks are on by default. The first eligible check waits at least 15 seconds after launch. Later attempts wait 24 hours, including across restarts. Reclip caches the result, dismissal and [conditional request](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests-if-appropriate) tag separately from preferences in `%LOCALAPPDATA%\Reclip\updates.json`. An installed version change invalidates that comparison. No sign-in or GitHub token is needed.

The default tests use local data. Run the optional live test separately when online. It makes two requests to the public repository and expects GitHub to confirm that the release list hasn't changed.

```powershell
cargo test --locked -p reclip-recorder github_conditional_check -- --ignored
```

## First run on a gaming PC

1. Run **Test recording**. Check that the stripe moves in the saved video. With audio enabled, listen for the short tone. Note the encoder, H.264 profile, compression mode (CAVLC or CABAC), average video bitrate, average fps, longest frame gap, save time and sound result. These measurements describe the small test window. Game recording can behave differently.
2. Open a game in borderless mode. Confirm **Settings → Recorder** names the correct game and shows an encoder. If needed, add its executable under **Open windows**. Check that closing the gallery leaves the tray icon active.
3. With the replay set to 20 seconds, press **F8** after a few seconds and again after 25 seconds. Right-click the tray icon and choose **Open clips folder**. The second file should be selected. Open both files. Expect a short first clip and roughly 20 seconds in the second. Listen for sync on a visible sound cue.
4. Alt-tab to another app, minimize the game, restore it, then close it. Reclip should keep the game as its source across an ordinary alt-tab, suspend on minimize, refill after restore, and return to idle when the last known game closes. Test **Pause** and **Resume** in the tray.
5. Open **Shortcuts** with **F1**, select another free key and check that the replay stays full. Save once, then select **Off**. Confirm the tray can still save. If another app owns F8, check the warning, try F9 and verify the selected key after restarting.
6. With **Game only**, play a separate sound in another process during a test. Only the game and its children should be audible. With **All apps**, repeat the check, then switch the default output from speakers to a headset during play. Test a 44.1 to 48 kHz change if possible. Check for silence, gaps or drift. A PC that requires the fixed-device fallback may need pause and resume after switching.
7. Compare the same in-game scene with recording paused, then with **Performance** and **Balanced**. Keep the gallery closed for all three runs. Check frame times, GPU video encode load, CPU load and memory once the buffer is full. Repeat at 120 seconds and press F8 during play.

If the game fails to record, check whether the built-in test works, whether Windows can capture the game in windowed mode, and which encoder Reclip selected. Note the exact message, Windows edition, GPU and driver version, resolution and preset. Keep personal paths and unrelated window titles out of bug reports.

## Check the rolling replay and capture border

1. Set **Replay length** to 30 seconds. Record a window with a visible running clock and continuous motion. Use **Save replay** or **F8** at 30, 34, 60 and 64 seconds. All four files should cover about 30 seconds, allowing a little extra time at a keyframe. Check that the second file includes the first clip's final 26 seconds and the next four. A save takes its snapshot at the time of the request, even when another file is still being written.
2. Repeat with a window which changes only a couple of times a second. With a driver that spaces out keyframes, saving may take longer. Use **Save again** or **F8** while the first file is being written. Check both results. A third save must wait for one to finish. A genuine interruption of more than three seconds, a minimized target, a new encoder or a change of source can begin a new replay.
3. With a window you have permission to record, select **Settings → Recorder → Hide capture border**. Accept or deny the Windows request if prompted. Verify the live replay time continues. If allowed and no other recorder requires the border, check the outline clears, then disable the option and check the outline returns. Denial should leave capture running. Use **Windows settings** next to the checkbox to check the machine's screenshot border permissions. On a managed PC, leave policy in place.

## Check the gallery

1. Open a folder with enough clips to scroll. Pick a clip near the end, press **Ctrl+L**, and pick another. The sidebar should follow your selection. Narrow the window until the sidebar collapses, then open **Clips**. Long filenames should truncate without pushing recording controls off screen.
2. Drag both handles, then click the ruler just outside the selection. Press **I** or **O** to extend the cut. **Space** should play only the selection. Export, check the original file, and confirm that the notification leaves the trim controls accessible.
3. In **Settings → Recorder**, drag the replay slider to 120 seconds and press the left arrow once. Check for 119 seconds. Try the 20-second preset and confirm all controls remain reachable at minimum window size.
4. Disable automatic detection and select a window manually. Pause and resume with that window open. Pause again and close the window. Resuming should leave Reclip idle. Restore automatic detection if desired.
5. Drag the title bar and double-click its empty space. Try minimize, maximize, restore and close with the editor and with settings visible. On Windows 11 try snapping, then restoring across displays at different scales. Pressing the title bar buttons should leave the trim unchanged. Closing the gallery leaves the recorder in the tray.

### Deleting and restoring files

Use a disposable copy of the sample in a local NTFS clips folder. Press **Delete**, check the filename and size, then press **Esc**. The file and trim should remain intact. Repeat using the trash icon and select **Move to Recycle Bin**. The editor should load a neighboring clip or the empty state. Restore the MP4 from the Recycle Bin and press **F5**. Repeat with an unselected file in **Ctrl+L**.

Reclip checks the file, releases its playback and thumbnail readers and asks the [Windows shell](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperationprogresssink-postdeleteitem) to recycle it. The [Windows implementation](../crates/core/src/library/recycle.rs) creates a temporary hard link in the same directory to protect the original if Windows cannot confirm the move. Network paths, junctions, read-only files and drives without hard links are unsupported. If a move fails, read the dialog before closing it.

After a forced shutdown during a move, check the clips folder for a file named `.reclip-restore-*.mp4`. Reclip omits these recovery links from the gallery. If the original is missing, give the recovery link a new filename without the leading dot, then press **F5**. Keep it until you verify the original or a restored copy plays.

## Check sharing

Use the sample MP4 from the release to check playback and timeline controls without opening a game. Copy it to the active clips folder and press **F5**. Use a longer, high-motion recording for size tests.

1. Set **I** and **O** between keyframes. Try a drag and several keyboard edits. Check **Ctrl+Z**, **Ctrl+Y** and **Ctrl+Shift+Z**. An entire drag takes one undo. Confirm **R** is also undoable.
2. Export **Source**, **Compact**, **10 MB limit** and **20 MB limit**. Hover the size beside Export to see the estimated change from the original file. On a 120-second 1080p clip with audio, check for a hint to trim to 44 seconds for 720p at 10 MB, or 88 seconds at 20 MB. Removing audio should raise the thresholds to 47 and 94 seconds. Compare the displayed sizes with file properties. The hard limits are 10,000,000 and 20,000,000 bytes. A complete, already-small source should copy unchanged. Check a sharp motion cue at the cut and listen for sync.
3. Use about 30 seconds of 1080p60 footage larger than 20 MB. Compare **20 MB limit** with **20 MB detail** in motion and on text. The detail choice disappears when the two plans would be the same. Open the optional codec rows to see availability. If available, check the result on the intended recipient's player.
4. Toggle **M** and verify that the next export still has sound. Check **Remove audio from exports**, export again and confirm it contains no audio track. Uncheck it when finished. With an imported MP4 containing several audio tracks, compare a full **Source** copy with a cut. Expect all tracks on the copy and only the first on the cut. Test **Remove all audio** in the notice above the timeline. The clip library's file copy action always copies the file as stored.
5. Start a long encode, open another clip and check the progress row by the export controls. Look for the codec, elapsed time, progress when available and a waiting message after eight seconds without an encoder update. A size retry has its own label. Click **Cancel**. Check the source, destination folder and clipboard. No partial MP4 should appear. A busy driver can take time to stop. Start a second export and close the gallery. This time the export should finish.
6. Press **Ctrl+Shift+E** and paste into an empty Explorer folder. Repeat, but copy other text before the encode finishes. The newer clipboard content should remain. Switch the clips folder and confirm the change survives restart.

## Measure a game locally

The optional [PowerShell script](../tools/Measure-Reclip.ps1) samples one running process roughly once per second. Start Reclip first and close any recording check. Run from the repository root. Keep the scene, display settings, frame cap and game version fixed. Use new CSV filenames on each run.

```powershell
.\tools\Measure-Reclip.ps1 -Seconds 30 -Gpu -Csv .\paused.csv
.\tools\Measure-Reclip.ps1 -Seconds 30 -Gpu -Csv .\balanced.csv
.\tools\Measure-Reclip.ps1 -Gallery -Seconds 15 -Gpu -Csv .\playback.csv
```

Pause recording for the first sample. For the second, resume on Balanced, close the gallery and wait for the replay to fill. For the third, reopen the gallery and play a clip. Repeat each condition and compare the same scene with Reclip fully quit using your game's frame-time graph. This script records **Reclip's process cost**, so the game itself, drivers, other processes and frame-time impact need separate measurement.

- CPU is the percentage of all logical processors available to PowerShell. Working set is resident process memory. Private MiB measures committed private memory. Neither is a measure of VRAM.
- **-Gpu** queries Windows [GPU engine counters](https://devblogs.microsoft.com/directx/gpus-in-the-task-manager/) for the selected PID. Columns report the highest utilization in each category. Engines overlap, so do not sum their percentages. Blank means unavailable or absent. Omit **-Gpu** if the provider is slow.
- The script writes no process names, game titles or recording paths into the CSV. It never uploads results. Choose an unused destination to avoid overwriting an earlier run.

## Build from source on Windows

Use current stable x64 Rust with the MSVC toolchain, the Visual Studio C++ desktop build tools and a Windows SDK with `fxc.exe`. These commands run locally from the repository root in a Developer PowerShell.

```powershell
cargo build --locked --release --workspace
.\target\release\reclip.exe
```

Build both binaries together so the recorder can find the gallery beside it. The MSVC build uses the SDK's delay-load support for Media Foundation and WinHTTP. For a GNU cross-build, the [target configuration](../.cargo/config.toml) needs LLVM's `llvm-dlltool` and LLD alongside the MinGW compiler. If GPUI cannot find the SDK shader compiler, set `GPUI_FXC_PATH` to the full path to `fxc.exe` and rebuild. The release profile uses thin link-time optimization, which makes the first build slower and the executables smaller.

```powershell
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
```

Run the Windows-only device checks on an interactive desktop with Reclip closed and F8 and F9 free. The video tests include real hardware and software H.264 negotiation. A missing encoder can fail its corresponding test even if the other path works.

```powershell
cargo test --locked -p reclip-video win:: -- --ignored --test-threads=1
cargo test --locked -p reclip-recorder tray_hotkey_lifecycle -- --ignored
cargo test --locked -p reclip-recorder restore_invalidates_cached_window -- --ignored
```

The separate ignored test `copied_file_survives_worker_exit` replaces the Windows clipboard. Run it only on an isolated test desktop.

The media fixtures require `ffmpeg` with libx264 and `ffprobe` on PATH. They create short synthetic videos, cut between keyframes, check timestamps and audio, and independently decode the MP4s.

```powershell
cargo test --locked -p reclip-media --test mp4 -- --ignored --test-threads=1
cargo test --locked -p reclip-recorder mp4_roundtrip -- --ignored
cargo test --locked -p reclip-video cuts_decode -- --ignored
```

### Compare exports with the local Windows codecs

```powershell
cargo run --locked --release -p reclip-media --example compare -- --codecs
cargo run --locked --release -p reclip-media --example compare -- --codecs .\game.mp4 .\copies
```

The first command lists optional codec support. The second reports dimensions, fps, duration, audio, size and elapsed time for each applicable choice. It includes a detail variant when the selection supports it. Omit **--codecs** to skip HEVC and AV1, or omit the output directory to discard temporary copies. Use a local clip you are comfortable testing. Results depend on the installed drivers and codecs.

### Linux development

Non-Windows builds are a development environment for the gallery, media and replay tests. The Linux gallery uses X11, FFmpeg and SDL2. It does not capture games. Run the offline Linux suite, including FFmpeg integrations, with `SDL_AUDIODRIVER=dummy cargo test --locked --workspace -- --include-ignored --skip github_conditional_check`.

## How the recorder works

- [Window selection](../crates/recorder/src/selection.rs) matches executable names and rechecks the process ID and window handle. While idle in the tray, the recorder compares the foreground handle every 750 ms and checks for background launches every six seconds. The active capture cache also checks minimization and PID. Only the visible Open windows picker requests other window titles. The recorder skips the capture pipeline when there's no target.
- [Video](../crates/video/src/win) binds [Windows Graphics Capture to a window](https://learn.microsoft.com/en-us/windows/win32/api/windows.graphics.capture.interop/nf-windows-graphics-capture-interop-igraphicscaptureiteminterop-createforwindow). The preferred path scales the D3D11 texture into an NV12 surface for a hardware Media Foundation H.264 encoder. If the encoder falls behind, it skips frames to bound latency.
- [Audio](../crates/recorder/src/platform/audio.rs) uses WASAPI [process loopback](https://learn.microsoft.com/en-us/windows/win32/api/audioclientactivationparams/ns-audioclientactivationparams-audioclient_process_loopback_params) or the default output. The recorder matches audio [packet timestamps](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer) to compositor timestamps.
- [Replay](../crates/recorder/src/replay.rs) groups video packets by keyframe and bounds retained media by time, count and bytes. F8 takes a snapshot of shared packet references. A lower-priority [writer](../crates/recorder/src/mux.rs) encodes the saved audio to AAC and normally packages the existing H.264 stream. When a keyframe is too far back, it decodes from a temporary input, cuts away the excess and stages the result on the destination drive. Temporary files are removed on normal completion and handled errors. A forced process kill can leave a temporary file behind. Publication never overwrites an existing file. One additional save may wait behind the active write.
- [The GPUI gallery](../crates/gallery/src) lives in its own process. It exchanges state and commands with the recorder over standard pipes. [Windows playback and editing](../crates/media/src/windows) use native media APIs. The gallery loads the selected clip and visible thumbnails on demand. The sidebar, expanded library, game list and window list render only the visible rows.

## Preview verification

### Preview 5

The Windows x64 ZIP was cross-compiled on Linux with the GNU toolchain and LLD. The Rust workspace passed formatting and Clippy, including a Windows MSVC Clippy pass. The offline suites passed 140 tests on Linux and 133 Windows tests under Wine 11, including the four desktop and graphics checks described for Preview 4. The optional live GitHub test also passed on both platforms. All builds and tests ran locally.

- Both executables reported `0.1.0-preview.5` through the command line and Windows version APIs. The ZIP passed integrity, import table, license, startup and shutdown checks. With WinHTTP unavailable, the recorder stayed running and reported a failed release check. The missing Media Foundation test still produced the installation prompt.
- An isolated build with its version set to `0.1.0-preview.3` detected the public `v0.1.0-preview.4` release. The [example banner](update-reminder.png) shows that test. The Preview 5 build correctly found no newer version on the same list. Repeating the check with GitHub's entity tag returned a 304 response.
- The development gallery exercised the reminder link, dismissal across restarts and a newer release after dismissal. Simulated failures covered offline operation, request limits, duplicate clicks during a slow request and turning reminders off before it finished. The Windows recorder paired with the test-only Wine gallery also kept the off switch on restart, skipped its automatic check and completed a manual one.
- An isolated Windows build delayed the request for 70 seconds. Disabling reminders stopped the child process and kept the previous check time. Quitting ended both processes. A third trial timed out at about 25 seconds and the recorder stayed available.
- A [simulated recording](research.md#release-checks) exercised overlapping saves during a slow manual check. Use [the Windows checks above](#check-versions-and-reminders) to verify the unmodified gallery, real capture and browser handoff on a physical PC.

### Preview 4

Preview 4 was cross-compiled for Windows x64 on Linux. The Windows ZIP uses the GNU toolchain with LLD and the standard GPUI Windows backend. The MSVC target was type-checked. All builds and tests ran locally.

- Formatting and Clippy ran on the Rust workspace, including a Windows MSVC Clippy pass. There were 127 Linux tests including the optional integrations. Wine ran 115 ordinary Windows tests plus four checks covering D3D11 color conversion, hotkey conflicts and queue availability, restoring a minimized window and file clipboard transfer.
- A separate test build fed prerecorded H.264 packets through the recording session, rolling buffer, gallery button and MP4 writer. The writer was delayed eight seconds and the button was clicked about four seconds apart. Both normal saves decoded and matched the expected source frames. With two source updates per second, the second save covered 30 seconds and retained the final picture. The [research notes](research.md#rolling-replay-tests) include the method.
- The development gallery exported AV1 with an 11-second delay before the first progress report. The clock advanced, the waiting message appeared and the completed MP4 decoded with audio. A cancellation test left the source intact. Three disposable clips moved to Linux Trash through the editor and the expanded library with matching SHA-256 hashes.
- A separate **test-only Windows build** in Wine 11 exercised dragging, maximizing, restoring, minimizing, closing and reopening from the tray. The build substituted font lookup and a missing ICU string function and disabled touch gestures and DirectComposition. None of those substitutions ship. Wine's unsupported border permission and Recycle Bin APIs exercised the failure paths. The sample stayed intact. Windows tests also simulated a confirmed recycle, a failed move, a replacement file and restoring a recovery link.
- The release checks verify ZIP contents, executable imports, sample playback and the tray startup and exit commands. With Media Foundation disabled in Wine, the recorder reports the missing component.

On Windows hardware, verify capture and the live border permission prompt, a real Recycle Bin move and restore, native codec progress and the GPU and audio checks above. Wine cannot establish these results.

A synthetic stress run fed 150 seconds of 1440p60 H.264 and stereo PCM through the buffer and writer. The last 120 seconds decoded successfully with 7,200 frames. This exercises storage and timing. It cannot establish the cost of live encoding or predict in-game frame rates. Wine lacks the Windows Graphics Capture, encoder and WinRT media behavior needed for a complete gaming test. The interactive checks above remain important.
