# Fonts

Reclip bundles subsets of [Inter](https://github.com/rsms/inter) so it looks the same on every PC. Both come from the same pinned source file. Include [OFL.txt](OFL.txt) in the third-party notices when distributing either program.

## Interface

`ReclipInter-Regular`, `-Medium`, `-SemiBold` and `-Bold` are static subsets at weights 400, 500, 600 and 700 and optical size 14. The gallery embeds them under the family name **Reclip Inter** in [theme.rs](../../crates/gallery/src/theme.rs). They cover Latin, Greek and Cyrillic, plus common punctuation, arrows and symbols. Windows supplies its own font for other scripts in filenames. `figures()` turns on digits of equal width for times, levels and sizes.

```sh
python interface.py "Inter[opsz,wght].ttf"
```

## Overlay

[ReclipOverlay.ttf](ReclipOverlay.ttf) is a static subset of [Inter](https://github.com/google/fonts/tree/e1d6480102fed30739fead0faee463101f892c8f/ofl/inter) at weight 600 and optical size 14. It uses the family name **Reclip Overlay** so it can coexist with installed fonts. It covers printable ASCII and the middle dot, since a notice can name any key. The recorder loads it privately while drawing a notice.

If you change the text in [overlay.rs](../../crates/recorder/src/platform/tray/overlay.rs), check the glyph list in [subset.py](subset.py).

```sh
python subset.py "Inter[opsz,wght].ttf"
```

## Regenerate

Download the [original variable TTF](https://raw.githubusercontent.com/google/fonts/e1d6480102fed30739fead0faee463101f892c8f/ofl/inter/Inter%5Bopsz%2Cwght%5D.ttf) and run the commands above in this directory using a Python environment with `fonttools==4.60.1`.

Both scripts verify the source checksum. Normal Rust builds use the checked-in TTFs directly.
