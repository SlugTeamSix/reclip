# Reclip

Reclip is a personal gameplay clipper for Windows. The goal is to save a moment, trim it, and send the video file to a friend. Clips stay on your PC until you share them.

## First milestone

1. Choose a game window and start a 30-second replay buffer.
2. Press F8 to save the last 30 seconds with game audio. Keep recording while the file is written.
3. Open the clip from the recent clips gallery, drag the trim handles, and preview the selection.
4. Export a separate MP4 with an estimated file size. Keep the original recording intact.

## Design direction

- Build the recorder and editor in Rust. The recorder should keep running when the editor closes.
- Use GPUI for the native interface. Take visual cues from [HeroUI’s image cards](https://heroui.com/en/docs/react/components/card) for the gallery, with a large preview, rounded controls, and a single accent color.
- Keep export settings close to the trim controls. Prioritize local video files and leave link hosting out of the first version.
