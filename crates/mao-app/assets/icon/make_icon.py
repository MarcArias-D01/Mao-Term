"""Generates Mao-Term's icon from the 32x32 pixel-art grid below.

    python crates/mao-app/assets/icon/make_icon.py   (needs Pillow)

Writes, next to this script:
  mao.ico      Windows icon (16-256 px), embedded in mao-term.exe by build.rs
  mao.png      256 px, for docs / packaging
  mao-64.rgba  raw 64x64 RGBA, the window icon on Linux (include_bytes!)
  linux/       PNGs for the Linux packages' hicolor theme (see Cargo.toml)
"""
from pathlib import Path

from PIL import Image

# A rounded terminal tile wearing Maō's kabuto horns, with a big `>_`.
# Dark and grey. K outline · T tile · B brim · b brim light · l brim line ·
# H horn · h horn shade · P prompt · W cursor · `.` transparent.
GRID = [
    "................................",
    "................................",
    "....H......................H....",
    "...KHH....................HHK...",
    "...KhHH..................HHhK...",
    "....KhHH................HHhK....",
    ".....KhHH..............HHhK.....",
    "......KhHH............HHhK......",
    "..KKKKKKKHKKKKKKKKKKKKHKKKKKKK..",
    ".KbbbbbbbbbbbbbbbbbbbbbbbbbbbbK.",
    ".KBBBBBBBBBBBBBBBBBBBBBBBBBBBBK.",
    ".KllllllllllllllllllllllllllllK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTPPTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTPPTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTPPTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTPPTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTPPTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTPPTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTPPTTTTTWWWWWWWWWTTTTTTTTK.",
    ".KTTTTTTTTTTTWWWWWWWWWTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    ".KTTTTTTTTTTTTTTTTTTTTTTTTTTTTK.",
    "..KKKKKKKKKKKKKKKKKKKKKKKKKKKK..",
    "................................",
]
COLORS = {
    "K": (10, 10, 11),
    "T": (24, 24, 26),
    "B": (52, 52, 56),
    "b": (78, 78, 83),
    "l": (110, 110, 116),
    "H": (176, 176, 181),
    "h": (112, 112, 117),
    "P": (196, 196, 201),
    "W": (232, 232, 235),
}


def base() -> Image.Image:
    assert len(GRID) == 32 and all(len(r) == 32 for r in GRID)
    img = Image.new("RGBA", (32, 32), (0, 0, 0, 0))
    for y, row in enumerate(GRID):
        for x, ch in enumerate(row):
            if ch in COLORS:
                img.putpixel((x, y), COLORS[ch] + (255,))
    return img


def sized(img: Image.Image, n: int) -> Image.Image:
    # Whole multiples stay crisp pixel art; the rest are smoothed.
    method = Image.NEAREST if n % 32 == 0 else Image.LANCZOS
    return img.resize((n, n), method)


def main() -> None:
    out = Path(__file__).parent
    img = base()
    sized(img, 256).save(out / "mao.png")
    sizes = [16, 24, 32, 48, 64, 128, 256]
    sized(img, 256).save(
        out / "mao.ico",
        sizes=[(n, n) for n in sizes],
        append_images=[sized(img, n) for n in sizes[:-1]],
    )
    (out / "mao-64.rgba").write_bytes(sized(img, 64).tobytes())
    (out / "linux").mkdir(exist_ok=True)
    for n in [32, 48, 64, 128, 256]:
        sized(img, n).save(out / "linux" / f"mao-{n}.png")


if __name__ == "__main__":
    main()
