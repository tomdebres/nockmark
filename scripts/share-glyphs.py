# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools==4.60.1", "brotli==1.1.0", "pillow==11.3.0"]
# ///
"""Draw the letters a run's share image is set in, from the site's own font.

    uv run scripts/share-glyphs.py

Writes registry/static/glyphs-*.png, which registry/src/share.rs is compiled with, so
that the registry needs no code to read a font or to draw a curve. Each is one row
of cells, a character to a cell, in the order of `CHARS` there. Run it again if the
font, a size or a list changes.

The letters are Commit Mono's (SIL Open Font License 1.1, in
registry/static/assets/commit-mono-license.txt).
"""
import io, pathlib, re, struct, sys, zlib
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

ROOT = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path(__file__).parents[1]
FINE = 8  # each pixel is the mean of FINE × FINE smaller ones


def png(image):
    """Greyscale, 8 bits, no filter, one IDAT: what `Glyphs::read` takes."""
    w, h = image.size
    raw = b"".join(b"\0" + image.crop((0, y, w, y + 1)).tobytes() for y in range(h))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 0, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def main():
    font = TTFont(ROOT / "registry/static/assets/commit-mono-400.woff2")
    font.flavor = None
    held = font.getBestCmap()
    font.save(ttf := io.BytesIO())
    source = (ROOT / "registry/src/share.rs").read_text()
    for name, size in (("small", 30), ("large", 92)):
        chars = re.search(rf'{name.upper()}_CHARS: &str = r#"(.*?)"#;', source)[1]
        assert all(ord(c) in held for c in chars) and len(set(chars)) == len(chars)
        face = ImageFont.truetype(io.BytesIO(ttf.getvalue()), size * FINE, layout_engine=ImageFont.Layout.BASIC)
        w, h, base = -(-size * 6 // 10), round(size * 1.24), round(size * .96)
        sheet = Image.new("L", (w * len(chars), h))
        for i, c in enumerate(chars):
            cell = Image.new("L", (w * FINE, h * FINE))
            ImageDraw.Draw(cell).text((0, base * FINE), c, 255, face, "ls")
            left, top, right, bottom = face.getbbox(c, anchor="ls")
            # Less than half a pixel over a side doesn't show.
            assert min(left, w * FINE - right) > -FINE / 2, c
            assert top >= -base * FINE and bottom <= (h - base) * FINE, c
            sheet.paste(cell.reduce(FINE).point(lambda v: round(v / 17) * 17), (i * w, 0))
        (ROOT / f"registry/static/glyphs-{name}.png").write_bytes(data := png(sheet))
        print(name, f"{len(chars)} characters, cell {w}×{h}, baseline {base}, {len(data)} bytes")


main()
