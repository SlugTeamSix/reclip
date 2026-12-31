<div align="center">

<img src="assets/windows/reclip.svg" width="96" alt="Reclip logo">

# Reclip

**A lightweight game clip recorder and editor for Windows 11.**

Press a key to keep the last 30 seconds of your game, then trim it and send it to a friend.<br>
No account, no uploads, no ads.

[**Download 0.3.0 for Windows**](https://github.com/ihyajb/reclip/releases/download/v0.3.0/Reclip-Setup.exe) · [What's new](https://github.com/ihyajb/reclip/releases/tag/v0.3.0) · [Guide](docs/guide.md) · [Report a problem](https://github.com/ihyajb/reclip/issues/new/choose)

</div>

![The Reclip gallery with gameplay clips grouped by day](docs/gallery.png)

## Features

- **Instant replay.** Reclip keeps the last 20 to 120 seconds of your game in memory. Press **F8** to save them. Saving never interrupts the recording.
- **Finds your games.** Recording starts on its own for [259 known games](docs/games.md), and you can add any other game or window.
- **Only the sound you want.** Record the game, your mic, Discord and other apps, each with its own volume. Nothing else ends up in the clip.
- **Your own shortcuts.** Set up to six keys, mouse buttons or controller combos, each with its own clip length.
- **Quick editing.** Trim frame by frame on a timeline with pictures and a waveform, then export at full quality or under 10 or 20 MB.
- **Tidy library.** Browse by day, game or favorites, search, rename, and set an optional storage limit.
- **Your color.** Pick any color for the buttons, sliders and highlights.
- **Light and private.** Native Rust, GPU encoding, and a recorder that keeps working in the tray after you close the window. Clips stay on your PC.

![The Reclip editor with a trimmed clip, timeline pictures and an audio waveform](docs/editor.png)

## Get started

1. [Download the setup](https://github.com/ihyajb/reclip/releases/download/v0.3.0/Reclip-Setup.exe) and run it. It installs for your account only and needs no administrator rights. Prefer not to install? Get the [portable ZIP](https://github.com/ihyajb/reclip/releases/download/v0.3.0/reclip-windows-x64.zip), extract all of it and open **reclip.exe**.
2. Start a game. Reclip begins recording when it recognizes one. For anything else, go to **Settings → Open windows**.
3. Press **F8** when something good happens.
4. Open the clip, drag the timeline handles and press **Ctrl+Shift+E**. The finished MP4 is on your clipboard, ready to paste into a chat.

> [!IMPORTANT]
> **The microphone is on by default.** Turn it off or pick another input in [Settings → Audio](docs/audio.png), from the title bar or from the tray icon.

**You need** a 64-bit PC with Windows 11. Windows 11 N also needs Microsoft's [Media Feature Pack](https://support.microsoft.com/en-us/windows/experience/platform-variants/media-feature-pack-for-windows-n). Reclip isn't code signed yet, so Windows may warn you about the setup.

## Recording quality

| Preset | Resolution | Frame rate | Video bitrate | Memory for 30 s |
| --- | ---: | ---: | ---: | ---: |
| Performance | up to 720p | 30 fps | 5 Mbps | about 27 MB |
| **Balanced** (default) | up to 1080p | 60 fps | 12 Mbps | about 54 MB |
| High | up to 1440p | 60 fps | 20 Mbps | about 84 MB |
| Custom | 480p to 2160p | 30 to 120 fps | 1 to 50 Mbps | varies |

The memory column covers the replay with game and mic sound, not the programs themselves. See [quality and memory](docs/guide.md#quality-and-memory) for the details.

## Add Discord, music or another app

Click **Add app** in [Settings → Audio](docs/audio.png) and pick a program that is playing sound. Each app gets its own volume and level meter, and only the apps on the list are recorded. For Steam voice chat, choose **Steam chat**.

Turn on **Keep separate audio tracks** if you want to [remove your voice](docs/guide.md#remove-your-voice-after-recording) or change the balance after recording. The guide explains [how app sound works](docs/guide.md#add-discord-music-or-another-app).

## Shortcuts

| Key | Action |
| --- | --- |
| **F8** | Save the replay |
| **F1** | View and change shortcuts |
| **Space** | Play or pause |
| **I** / **O** | Mark the start or end of a cut |
| **Ctrl+E** | Export an MP4 |
| **Ctrl+Shift+E** | Export and copy the file |
| **F** | Fullscreen |

There are [more in the guide](docs/guide.md#shortcuts).

## Privacy

Reclip has no account, telemetry or cloud service. Clips, settings and logs stay on your PC. Its only network requests go to GitHub, for a daily release check that you can turn off and for updates. It installs an update only when you click **Update** or turn on **Update when Reclip opens** in **Settings → Updates**.

## Good to know

- **Black or missing picture?** Switch the game to borderless windowed mode. Protected content can't be recorded.
- **Recording is SDR**, one window at a time.
- **Deleting a clip is permanent.** It skips the Recycle Bin, so Reclip always asks first.
- **Closing the window keeps recording.** Right-click the tray icon to pause or quit.
- **To update,** click **Update** when Reclip offers a new version. It closes and reopens, even while recording. With the portable ZIP, quit Reclip from the tray and replace both programs. Your clips and settings stay either way.

Still stuck? Check [troubleshooting](docs/guide.md#limitations-and-troubleshooting) or [open an issue](https://github.com/ihyajb/reclip/issues/new/choose).

## Documentation

| | |
| --- | --- |
| [Guide](docs/guide.md) | Every feature and setting |
| [Known games](docs/games.md) | Games Reclip recognizes |
| [Building and testing](docs/testing.md) | Development setup, checks and releases |
| [Performance research](docs/research.md) | Measurements and design decisions |

## Build from source

You need stable Rust (MSVC, x64), the Visual Studio C++ desktop workload and the Windows SDK.

```powershell
git clone https://github.com/ihyajb/reclip
cd reclip
cargo build --locked --release --workspace
.\target\release\reclip.exe
```

See [building and testing](docs/testing.md#build-from-source-on-windows) for the full setup.

## License

[MIT](LICENSE). Third-party components have their own licenses, listed in [THIRD-PARTY-NOTICES.txt](packaging/THIRD-PARTY-NOTICES.txt). The interface and save overlay use [subsets of Inter](assets/fonts/README.md) under the [SIL Open Font License](assets/fonts/OFL.txt).
