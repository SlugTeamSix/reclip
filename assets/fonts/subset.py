"""Regenerate the overlay font from the pinned Inter variable font."""

from hashlib import sha256
from pathlib import Path
import sys

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

source = Path(sys.argv[1])
if sha256(source.read_bytes()).hexdigest() != "29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031":
    sys.exit("Expected the Inter variable font linked in README.md")

font = TTFont(source, recalcTimestamp=False)
instantiateVariableFont(font, {"opsz": 14, "wght": 600}, inplace=True, overlap=0)
options = subset.Options()
options.layout_features = []
options.drop_tables += ["GPOS", "GDEF", "GSUB", "STAT"]
options.name_IDs = ["*"]
options.name_languages = [0x409]
glyphs = subset.Subsetter(options=options)
# A notice can name any key.
glyphs.populate(unicodes=[*range(0x20, 0x7F), ord("·")])
glyphs.subset(font)

# Use a private face name while retaining upstream authorship and license.
names = font["name"]
names.names = [n for n in names.names if n.nameID in (0, 5, 8, 9, 11, 13, 14)]
for key, value in {
    1: "Reclip Overlay",
    2: "Regular",
    3: "Reclip Overlay 1.0",
    4: "Reclip Overlay",
    6: "ReclipOverlay",
    10: "Subset of Inter for the Reclip notices over a game.",
    13: Path(__file__).with_name("OFL.txt").read_text(encoding="utf-8"),
}.items():
    names.setName(value, key, 3, 1, 0x409)

font["OS/2"].fsSelection = 64
font["OS/2"].usWeightClass = 600
font["head"].macStyle = 0
font.save(Path(__file__).with_name("ReclipOverlay.ttf"))
