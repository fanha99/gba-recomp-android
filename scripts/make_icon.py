"""Build the Android launcher icon from upstream's master icon.

gba-recomp draws its own app icon procedurally (crates/launcher, see
`cargo run -p gba-launcher --bin gba-icon`) and commits the 1024x1024
result as assets/icon/app-icon.png. That image is the launcher's identity
for this project on the desktop, so the Android build wears the same face
rather than a second one invented here. It is upstream's work, MIT /
Apache-2.0 like the rest of that repository.

This script only re-targets it: Android wants five densities of a legacy
icon, a round variant, and an adaptive icon split into a background and a
foreground that the system masks into whatever shape the launcher uses.

    python scripts/make_icon.py

Needs Pillow, and the vendor submodule checked out.
"""

import sys
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
MASTER = ROOT / "vendor/gba-recomp/assets/icon/app-icon.png"
RES = ROOT / "android/app/src/main/res"

# Legacy icon, in dp at each density bucket.
LEGACY = {"mdpi": 48, "hdpi": 72, "xhdpi": 96, "xxhdpi": 144, "xxxhdpi": 192}
# An adaptive icon is always 108dp; the system shows the middle 72dp of it
# and guarantees only the middle 66dp. ART_DP leaves the artwork a little
# room so no launcher's mask can bite into the d-pad's ring.
ADAPTIVE_DP = 108
ART_DP = 100


def main() -> int:
    if not MASTER.exists():
        print(f"missing {MASTER} - run: git submodule update --init", file=sys.stderr)
        return 1
    master = Image.open(MASTER).convert("RGBA")
    box = master.getchannel("A").getbbox()  # the squircle, without its margin
    art = master.crop(box)

    for bucket, px in LEGACY.items():
        out = RES / f"mipmap-{bucket}"
        out.mkdir(parents=True, exist_ok=True)
        master.resize((px, px), Image.LANCZOS).save(out / "ic_launcher.png")
        round_icon(art, px).save(out / "ic_launcher_round.png")

        # 108dp foreground, artwork centred at ART_DP and the rest clear.
        canvas = int(round(ADAPTIVE_DP * px / 48))
        inner = int(round(ART_DP * px / 48))
        fg = Image.new("RGBA", (canvas, canvas), (0, 0, 0, 0))
        fg.paste(art.resize((inner, inner), Image.LANCZOS),
                 ((canvas - inner) // 2, (canvas - inner) // 2))
        fg.save(out / "ic_launcher_foreground.png")
        print(f"{bucket}: {px}px legacy, {canvas}px adaptive")
    return 0


def round_icon(art: Image.Image, px: int) -> Image.Image:
    """The circle inscribed in the squircle: Android's round variant."""
    big = art.resize((px * 4, px * 4), Image.LANCZOS)
    mask = Image.new("L", big.size, 0)
    ImageDraw.Draw(mask).ellipse((0, 0, big.size[0] - 1, big.size[1] - 1), fill=255)
    big.putalpha(mask)
    return big.resize((px, px), Image.LANCZOS)


if __name__ == "__main__":
    raise SystemExit(main())
