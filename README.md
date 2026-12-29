# Reclip

Press **F8** to keep the last few seconds of a game. Trim the clip, open it in Explorer and send the MP4 to a friend. Reclip runs locally on Windows 11 x64. Recording and the native gallery are written in Rust.

[Download the Windows preview](https://github.com/ihyajb/reclip/releases/tag/v0.1.0-preview.2) · [Build and test locally](docs/testing.md) · [Recorder source](crates/recorder/src)

![Reclip showing three clips, a large preview and an 8.5-second selection](docs/gallery.png)

*Reclip running on a development desktop with original test footage. [View the recorder settings](docs/settings.png).*

## First clip

1. Extract the entire ZIP. Keep the two programs together and open **reclip.exe**. The preview is portable and unsigned. On Windows N, install Microsoft's [Media Feature Pack](https://support.microsoft.com/en-us/windows/experience/platform-variants/media-feature-pack-for-windows-n) first.
2. For a quick hardware check before opening a game, click the gear and choose **Test recording**. Keep the test window visible. Reclip records five seconds of its own animation and plays a quiet tone if sound is enabled. The result names the encoder and reports whether it heard the tone.
3. Launch a game. Reclip starts buffering when it sees a [known executable](crates/core/src/lib.rs). For another game, go to **Settings → Open windows**. Use **+** to remember its executable or **Record** to capture this window once.
4. Press **F8** while playing. The default replay is **30 seconds**. Pressing early saves what's available. If F8 is already taken, use **Save replay** in the gallery or tray.
5. Choose a clip in the sidebar and drag the two timeline handles. In a small window, use **Clips** or press **Ctrl+L**. Press **Space** to preview. Choose **Source** or **Compact** and click **Export MP4**. Each export gets a new file. The original stays intact.

Closing the gallery leaves the recorder in the system tray and releases the gallery's memory. Click the tray icon or launch Reclip again to reopen it. Right-click for **Pause**, **Open clips folder** or **Quit Reclip**.

## Recording controls

- **Replay length** changes live, in one-second steps from **20 to 120 seconds**. Shortening evicts older footage. Lengthening lets the buffer grow from the footage it still has.
- **Known games** turns automatic detection on or off. Names match the executable in any directory, case-insensitively. Use **Add .exe** to choose a game that's closed. Avoid adding a shared launcher or browser.
- **Window selection** follows the foreground game when several games are open. Alt-tabbing to another app keeps the same game window. A manual selection takes priority until you press **Stop**, close that window or quit Reclip. **Resume** checks that the window still belongs to the same process.
- **Pause** clears the unsaved replay and persists across restarts. Minimizing the selected game suspends that capture. Restoring it starts a fresh replay. Switching games, changing quality or switching audio also starts fresh. Save first.
- **Audio source** defaults to **Game only**, including child processes. **All apps** includes calls and alerts on the default output. **Off** saves silent video. Failure to capture game sound never switches to system audio. There is no microphone capture.
- **Clips folder** starts at `Videos\Reclip`. Changing it switches the gallery and future saves, leaving older files in place. Use the folder icon to open it. Settings live in `%LOCALAPPDATA%\Reclip\settings.json`.

| Preset | Maximum height | Target frame rate | Target video bitrate |
| --- | ---: | ---: | ---: |
| Performance | 720p | 30 fps | 5 Mbps |
| Balanced (default) | 1080p | 60 fps | 12 Mbps |
| High | 1440p | 60 fps | 20 Mbps |

The recorder tries GPU encoding first. If needed it tries a smaller format, then a CPU encoder capped at 720p30. Check **Settings → Recorder** while recording for the active encoder and resolution. Use **Performance** if game frame times suffer.

The rolling buffer holds compressed video and stereo PCM in memory. At the target rates, 30 seconds on Balanced uses about 51 MB of media, and two minutes on High uses about 323 MB. These estimates exclude the programs, graphics surfaces, keyframe alignment and any saves in progress. Clips start on a decodable keyframe, so a full replay can include a little extra footage.

## Trimming and sharing

Click the time ruler or drag the orange playhead to inspect any part of a clip. Press **I** to mark the start and **O** to mark the end. You can scrub past either handle to extend a cut. Playback and export use only the selection.

**Source** keeps the dimensions and copies an untrimmed file directly. A shorter selection is re-encoded so the cut can fall between keyframes. **Compact** targets up to 1280 × 720 at 30 fps and 3 Mbps video, with 128 kbps audio when present. File sizes in the editor are estimates.

Click **Copy file** after exporting and press **Ctrl+V** in a chat app that accepts pasted files. You can also copy an existing file from the **Clip library** (**Ctrl+L**) or use **Show in folder** and drag it into chat. Reclip has no accounts, uploads or link service.

| Key | Action |
| --- | --- |
| F8 | Save the replay during capture |
| Space | Play or pause |
| Left / Right | Step by a frame, or hold Shift to move a second |
| I / O | Mark the selection start or end |
| Home / End | Jump to either edge of the selection |
| L / R | Toggle looping or reset the selection |
| M | Mute preview audio |
| Ctrl+L | Open the full clip library |
| Ctrl+E | Export a new MP4 |
| Ctrl+O | Open the clips folder |
| Ctrl+, | Open recording settings |
| F5 | Refresh the gallery or open window list |
| Esc | Dismiss the current panel |

## Preview limitations

Reclip targets a single capturable game window and SDR video. Protected content and some exclusive fullscreen games may show black frames or block capture. Try borderless windowed mode. Real Windows GPU performance, game audio synchronization and Windows-native editing need testing on your machine. See the [verification notes](docs/testing.md) for what's been exercised so far.
