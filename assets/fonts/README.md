# Save overlay font

[ReclipOverlay.ttf](ReclipOverlay.ttf) is a static subset of [Inter](https://github.com/google/fonts/tree/e1d6480102fed30739fead0faee463101f892c8f/ofl/inter) at weight 600 and optical size 14. It uses the family name **Reclip Overlay** so it can coexist with installed fonts. The recorder loads it privately while drawing a save notice. Include [OFL.txt](OFL.txt) in the third-party notices when distributing the recorder.

If you change the text in [overlay.rs](../../crates/recorder/src/platform/tray/overlay.rs), check the glyph list in [subset.py](subset.py). To regenerate the font, download the [original variable TTF](https://raw.githubusercontent.com/google/fonts/e1d6480102fed30739fead0faee463101f892c8f/ofl/inter/Inter%5Bopsz%2Cwght%5D.ttf) and run the following in this directory using a Python environment with `fonttools==4.60.1`.

```sh
python subset.py "Inter[opsz,wght].ttf"
```

The script verifies the source checksum. Normal Rust builds use the checked-in TTF directly.
