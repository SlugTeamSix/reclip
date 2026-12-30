# Reclip

Press **F8** to keep the last few seconds of a game. Trim the clip and press **Ctrl+Shift+E** to copy a new MP4 for a friend. Reclip runs locally on Windows 11 x64. Recording and the native gallery are written in Rust.

[Windows releases](https://github.com/ihyajb/reclip/releases) · [Build and test locally](docs/testing.md) · [Performance and quality research](docs/research.md)

![Reclip showing three clips, a large preview and a trim selection](docs/gallery.png)

*The gallery with original test footage, rendered on a Linux development desktop with the Windows title bar and border controls enabled. The Windows build also has **Test recording** and **Copy file**. See [settings](docs/settings.png), [shortcuts](docs/shortcuts.png) and the [export menu](docs/export.png).*

## First clip

1. Extract the entire ZIP. Keep the two programs together and open **reclip.exe**. The preview is portable and unsigned. To upgrade, quit Reclip in the tray before replacing both programs. Most Windows 11 PCs have the required media components. **Windows 11 N** needs Microsoft's [Media Feature Pack](https://support.microsoft.com/en-us/windows/experience/platform-variants/media-feature-pack-for-windows-n) and a restart.
2. For a quick hardware check before opening a game, click the gear and choose **Test recording**. Keep the test window visible. Reclip records five seconds of its own animation and plays a quiet tone if sound is enabled. The result shows the encoder, H.264 profile, compression mode, video bitrate, average frame rate, longest gap between frames, sound check, file size and save time.
3. Launch a game. Reclip starts buffering when it sees a [known executable](crates/core/src/lib.rs). For another game, go to **Settings → Open windows**. Use **+** to remember its executable or **Record** to capture this window once.
4. Press **F8** while playing. The default replay is **30 seconds**. Pressing early saves what's available. To change F8, press **F1** in the gallery. **Save replay** also works in the gallery and tray.
5. Choose a clip in the sidebar and drag the two timeline handles. In a small window, use **Clips** or press **Ctrl+L**. Press **Space** to preview. Open the menu beside **Export MP4** to pick a size. Click **Export MP4** to save, or hold **Shift** while clicking to copy the finished file too. The original stays intact.

**Saving keeps the replay rolling.** With a full 30-second buffer, saving again four seconds later gives you about 26 seconds in common and four new seconds. **Save again** takes a second snapshot even if the previous file is still being written. One save can wait behind the active write.

Drag the dark title bar to move the gallery. Double-click it to maximize or restore. Closing the gallery leaves the recorder in the system tray and releases the gallery's memory. Click the tray icon or launch Reclip again to reopen it. Right-click for **Pause**, **Open clips folder** or **Quit Reclip**. The tray's folder action selects your last saved replay from this session so you can drag it straight into chat.

## Updates

Open [**Settings → Updates**](docs/updates.png) to see your installed version, the last check and **Check now**. Starting with Preview 5, Reclip checks GitHub once a day while the recorder is idle. Preview builds look for newer previews and stable releases. Stable builds only recommend stable releases.

A [small banner](docs/update-reminder.png) and the tray menu let you know when a newer release is available. Close the banner to skip that version. Turn off **Update reminders** to stop background checks and hide both reminders. **Check now** still works. Checks request the public release list and compare versions on your PC. Your clips, game names and settings stay local.

**Updates are always manual.** Select **View on GitHub**, download the Windows ZIP, quit Reclip from the tray and replace both programs together. Preview 4 and earlier need that first manual upgrade before they can show reminders.

## Recording controls

- **Replay length** changes live, in one-second steps from **20 to 120 seconds**. Shortening evicts older footage. Lengthening lets the buffer grow from the footage it still has.
- **Settings → Shortcuts** lets you pick **F6** through **F11** or **Off**. The recorder registers the key only during capture. Rebinding keeps the current replay. If another app owns the key, choose another one or use the tray.
- **Known games** turns automatic detection on or off. Names match the executable in any directory, case-insensitively. Use **Add .exe** to choose a game that's closed. Avoid adding a shared launcher or browser.
- **Window selection** follows the foreground game when several games are open. Alt-tabbing to another app keeps the same game window. A manual selection takes priority until you press **Stop**, close that window or quit Reclip. **Resume** checks that the window still belongs to the same process.
- **Settings → Recorder → Hide capture border** asks Windows for permission to hide the yellow outline around the recorded window. The outline stays on by default. Changing this option keeps the replay. Use **Windows settings** beside the checkbox to inspect screenshot border permissions. [Another recorder](https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.isborderrequired) or [workplace policy](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-privacy#letappsaccessgraphicscapturewithoutborder) may require the outline.
- **Pause** clears the unsaved replay and persists across restarts. Minimizing the selected game suspends that capture. Restoring it starts a fresh replay. Switching games, changing quality or switching audio also starts fresh. Save first. A capture interruption longer than three seconds can also start a new buffer.
- **Audio source** defaults to **Game only**, including child processes. **All apps** includes calls and alerts on the default output. Reclip asks Windows to follow changes to that output. If switching devices leaves the sound behind, pause and resume. **Off** saves silent video. Failure to capture game sound never switches to system audio. There is no microphone capture.
- **Clips folder** starts at `Videos\Reclip`. Changing it switches the gallery and future saves, leaving older files in place. Use the folder icon to open it. Settings live in `%LOCALAPPDATA%\Reclip\settings.json`.

| Preset | Maximum height | Target frame rate | Target video bitrate |
| --- | ---: | ---: | ---: |
| Performance | 720p | 30 fps | 5 Mbps |
| Balanced (default) | 1080p | 60 fps | 12 Mbps |
| High | 1440p | 60 fps | 20 Mbps |

These rates are ceilings for small windows. For instance, Balanced targets about 6.9 Mbps at 640 × 360. The recorder sets its output dimensions when capture starts. If a small game launcher grows to fill the screen, save any replay you want to keep, then pause and resume to pick up the larger size.

The recorder tries GPU encoding first. If needed it tries a smaller format, then a CPU encoder capped at 720p30. Check **Settings → Recorder** while recording for the active encoder and resolution. Use **Performance** if game frame times suffer.

The replay slider estimates how much memory the selected length, quality and audio will use. The rolling buffer holds compressed video and stereo PCM in memory. At the target rates, 30 seconds on Balanced uses about 51 MB of media, and two minutes on High uses about 323 MB. These estimates exclude the programs, graphics surfaces, keyframe alignment and any saves in progress. Clips normally start on a nearby keyframe and can include up to three extra seconds. If the keyframe is farther back, the writer can trim the extra footage before saving. That uncommon case takes more time and temporary disk space.

## Deleting a clip

Click the trash icon beside the playback controls or press **Delete**. You can also open **Ctrl+L** and use the trash icon on any row. Check the [filename and size](docs/delete.png) before choosing **Move to Recycle Bin**. **Esc** cancels. This moves the **whole MP4**, including footage outside the trim. Separate exports stay where they are. Wait for any active export to finish or cancel it first.

To undo the move, restore the file from the Windows Recycle Bin and press **F5**. Reclip requires a local drive that supports hard links, such as NTFS. If it can't confirm a safe move, it reports the problem. See [recovery details](docs/testing.md#deleting-and-restoring-files).

## Trimming and sharing

Click the time ruler or drag the orange playhead to inspect any part of a clip. Press **I** to mark the start and **O** to mark the end. You can scrub past either handle to extend a cut. Playback and export use only the selection.

**Ctrl+Z** undoes a trim. **Ctrl+Y** or **Ctrl+Shift+Z** restores it. A drag counts as one change. The last 20 changes for the open clip are available until you change clips or close the gallery.

| Export | When to use it |
| --- | --- |
| **Source** | Keep the original dimensions. A complete clip copies directly. A cut is encoded again for precise boundaries. |
| **Compact** | Share a smaller H.264 MP4 at up to 720p30, 3 Mbps video and 128 kbps AAC. |
| **10 MB limit** or **20 MB limit** | Meet an attachment limit. Reclip budgets for the selection, checks the finished size and retries once if needed. It never publishes an oversized result. |
| **10 MB detail** or **20 MB detail** | Keep text and fine detail at up to 1080p30. Appears only when the regular limit would favor smoother motion at a lower resolution. |
| **HEVC** or **AV1** | Try a smaller file if both computers support the format. These can be slow. Reclip checks for both encoding and playback support. An AV1 playback extension alone may leave export unavailable. Hover for the reason. |

The menu shows the planned height, frame rate and size. **~** marks an estimate. Hover the size beside Export to compare it with the whole original file, including the effect of trimming. For long clips, the hint shows how much to trim for a sharper picture. For example, a 1080p recording with sound can keep 720p at 10 MB by trimming to 44 seconds or less.

A full clip already under a size limit copies unchanged, including its original codec and tracks. Limits count decimal MB. If a file cannot fit, trim it shorter or pick a larger limit.

**Remove audio from exports** strips audio from every new export while checked, even when the whole original would fit. The setting lasts until unchecked or the gallery closes. **M** affects preview sound only. Copying an existing file from **Clip library** always copies that file as it is.

For imported clips with multiple audio tracks, a [notice above the timeline](docs/multitrack.png) tells you what will be shared. A complete file copy includes every track, even a separate mic recording you might not hear in preview. Re-encoding uses the first track. Choose **Remove all audio** there to share a silent copy.

**Ctrl+Shift+E** exports and puts the finished file on the Windows clipboard. If you copy something else while it runs, Reclip checks for that change and offers **Copy file** instead. Press **Ctrl+V** in a chat app that accepts pasted files. **Show in folder** lets you drag the MP4 into chat.

The [export progress bar](docs/progress.png) replaces the export controls until the job finishes. It shows the stage, elapsed time, **Cancel** and a percentage when available. If an encoder goes quiet, the clock keeps running and a message explains the delay. You can browse other clips. Closing the window lets the export finish. Files stay local.

| Key | Action |
| --- | --- |
| F8 by default | Save the replay during capture |
| F1 | View shortcuts and change the save key |
| Space | Play or pause |
| Left / Right | Step by a frame, or hold Shift to move a second |
| I / O | Mark the selection start or end |
| Home / End | Jump to either edge of the selection |
| L / R | Toggle looping or reset the selection |
| M | Mute preview audio |
| Ctrl+Z / Ctrl+Y | Undo or redo a trim |
| Ctrl+L | Open the full clip library |
| Delete | Confirm moving the open clip to the Recycle Bin |
| Ctrl+E | Export a new MP4 |
| Ctrl+Shift+E | Export and copy the file on Windows |
| Ctrl+O | Open the clips folder |
| Ctrl+, | Open recording settings |
| F5 | Refresh the gallery or open window list |
| Esc | Dismiss the current panel |

## Preview limitations

Reclip targets a single capturable game window and SDR video. Protected content and some exclusive fullscreen games may show black frames or block capture. Try borderless windowed mode. Real Windows GPU performance, game audio synchronization and Windows-native editing need testing on your machine. See the [verification notes](docs/testing.md) for what's been exercised so far.

## License

Reclip is available under the [MIT License](LICENSE). You can use, modify, redistribute and sell it. Keep the copyright and permission notice in copies or substantial portions of the software. Third-party components have their own licenses, included in `THIRD-PARTY-NOTICES.txt` in the Windows ZIP.
