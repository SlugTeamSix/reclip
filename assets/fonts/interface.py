"""Regenerate the interface fonts from the pinned Inter variable font."""

from hashlib import sha256
from pathlib import Path
import sys

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

source = Path(sys.argv[1])
if sha256(source.read_bytes()).hexdigest() != "29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031":
    sys.exit("Expected the Inter variable font linked in README.md")

# Latin, Greek and Cyrillic filenames, plus punctuation, arrows and symbols.
# Windows supplies a system font for everything else.
RANGES = [
    (0x20, 0x7E), (0xA0, 0x24F), (0x2B0, 0x36F), (0x370, 0x3FF), (0x400, 0x52F),
    (0x1E00, 0x1EFF), (0x2000, 0x206F), (0x2070, 0x209F), (0x20A0, 0x20BF),
    (0x2100, 0x214F), (0x2190, 0x21FF), (0x2200, 0x22FF), (0x25A0, 0x25FF),
]
FAMILY = "Reclip Inter"

for weight, style in [(400, "Regular"), (500, "Medium"), (600, "SemiBold"), (700, "Bold")]:
    font = TTFont(source, recalcTimestamp=False)
    instantiateVariableFont(font, {"opsz": 14, "wght": weight}, inplace=True, overlap=0)
    options = subset.Options()
    # Leave out contextual alternates. They would redraw "->" in a filename.
    options.layout_features = ["ccmp", "kern", "locl", "mark", "mkmk", "tnum"]
    options.drop_tables += ["STAT"]
    options.name_IDs = ["*"]
    options.name_languages = [0x409]
    glyphs = subset.Subsetter(options=options)
    glyphs.populate(unicodes=[c for first, last in RANGES for c in range(first, last + 1)])
    glyphs.subset(font)

    # Use a private family name while retaining upstream authorship and license.
    names = font["name"]
    names.names = [n for n in names.names if n.nameID in (0, 5, 8, 9, 11, 14)]
    basic = weight in (400, 700)
    entries = {
        1: FAMILY if basic else f"{FAMILY} {style}",
        2: style if basic else "Regular",
        3: f"{FAMILY} {style} 1.0",
        4: f"{FAMILY} {style}",
        6: f"ReclipInter-{style}",
        10: "Subset of Inter for the Reclip interface.",
        13: Path(__file__).with_name("OFL.txt").read_text(encoding="utf-8"),
    }
    if not basic:
        entries |= {16: FAMILY, 17: style}
    for key, value in entries.items():
        names.setName(value, key, 3, 1, 0x409)

    font["OS/2"].usWeightClass = weight
    font["OS/2"].fsSelection = 0x80 | (0x20 if weight == 700 else 0x40)
    font["head"].macStyle = 1 if weight == 700 else 0
    font.save(Path(__file__).with_name(f"ReclipInter-{style}.ttf"))
