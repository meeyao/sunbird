#!/usr/bin/env python3
"""Replace Phoenix's embedded UI fonts with Hack.

Phoenix asks for its UI fonts by family name (gg sans, gg sans mono, ABC Ginto
Nord), so installing system aliases does not change the embedded text. This
scans the binary for sfnt fonts, selects the UI families, and overwrites each
face in place with a renamed Hack subset. The original slot is zeroed first;
the subset must fit it.

  scripts/patch-fonts.py --list  path/to/discord-phoenix
  scripts/patch-fonts.py         path/to/discord-phoenix

Build-independent: fonts are found by parsing, not by fixed offsets. The binary
must not be running.
"""
import io
import struct
import sys
from pathlib import Path

from fontTools import subset
from fontTools.ttLib import TTFont

SIGNATURES = (b"\x00\x01\x00\x00", b"OTTO", b"true", b"typ1")
REQUIRED = {b"name", b"head", b"cmap", b"hhea", b"maxp", b"OS/2", b"post"}
UI_FAMILIES = ("gg sans", "ABC Ginto Nord", "ABC Ginto Discord Nord")

UNICODES = (
    list(range(0x20, 0x7F))    # ASCII
    + list(range(0xA0, 0x100))  # Latin-1
    + list(range(0x2000, 0x2070))  # punctuation
    + [0x20AC, 0x2122]         # euro, trademark
)

NAME_IDS = (1, 2, 3, 4, 6, 16, 17)


def scan(data):
    """Yield (offset, length, family) for every complete sfnt in the binary."""
    starts = set()
    for signature in SIGNATURES:
        at = data.find(signature)
        while at >= 0:
            starts.add(at)
            at = data.find(signature, at + 4)

    accepted_until = 0
    for offset in sorted(starts):
        if offset < accepted_until or offset + 12 > len(data):
            continue
        count = struct.unpack(">H", data[offset + 4 : offset + 6])[0]
        if not 5 <= count <= 80:
            continue
        records = []
        valid = True
        for index in range(count):
            at = offset + 12 + 16 * index
            tag = bytes(data[at : at + 4])
            table_offset, table_length = struct.unpack(">II", data[at + 8 : at + 16])
            if not all(32 <= byte < 127 for byte in tag) or table_length == 0:
                valid = False
                break
            if table_offset > 3_000_000 or offset + table_offset + table_length > len(data):
                valid = False
                break
            records.append((tag, table_offset, table_length))
        if not valid or {record[0] for record in records} < REQUIRED:
            continue
        if [record[0] for record in records] != sorted(record[0] for record in records):
            continue
        length = (max(record[1] + record[2] for record in records) + 3) & ~3
        font = TTFont(io.BytesIO(data[offset : offset + length]), lazy=True)
        family = font["name"].getDebugName(1) or ""
        if not family.startswith(UI_FAMILIES):
            continue
        yield offset, length, family
        accepted_until = offset + length


def hack_for(postscript):
    style = (postscript or "").lower()
    italic = "italic" in style
    bold = any(word in style for word in ("bold", "semibold", "black"))
    if bold and italic:
        name = "Hack-BoldItalic.ttf"
    elif bold:
        name = "Hack-Bold.ttf"
    elif italic:
        name = "Hack-Italic.ttf"
    else:
        name = "Hack-Regular.ttf"
    return Path("/usr/share/fonts/TTF") / name


def build(original, source):
    target = TTFont(io.BytesIO(original), lazy=False)
    options = subset.Options()
    options.name_IDs = ["*"]
    options.name_legacy = True
    options.notdef_outline = True
    font = subset.load_font(str(source), options)
    subsetter = subset.Subsetter(options=options)
    subsetter.populate(unicodes=UNICODES)
    subsetter.subset(font)

    for name_id in NAME_IDS:
        value = target["name"].getDebugName(name_id)
        if value:
            font["name"].setName(value, name_id, 3, 1, 0x409)
            font["name"].setName(value, name_id, 1, 0, 0)
    font["OS/2"].usWeightClass = target["OS/2"].usWeightClass
    font["OS/2"].usWidthClass = target["OS/2"].usWidthClass
    font["OS/2"].fsSelection = target["OS/2"].fsSelection
    font["head"].macStyle = target["head"].macStyle

    buffer = io.BytesIO()
    font.save(buffer)
    return buffer.getvalue()


def main():
    args = [arg for arg in sys.argv[1:] if not arg.startswith("--")]
    if not args:
        print(__doc__, file=sys.stderr)
        return 2
    path = Path(args[0])
    data = bytearray(path.read_bytes())

    fonts = list(scan(data))
    for offset, length, family in fonts:
        font = TTFont(io.BytesIO(data[offset : offset + length]), lazy=True)
        print(
            f"0x{offset:x} len {length:>7}  {family} / "
            f"{font['name'].getDebugName(2)}"
        )
    if "--list" in sys.argv:
        return 0
    if not fonts:
        print("no UI fonts found; the build may have changed", file=sys.stderr)
        return 1

    replacements = []
    for offset, length, family in fonts:
        font = TTFont(io.BytesIO(data[offset : offset + length]), lazy=True)
        subfamily = font["name"].getDebugName(2) or "Regular"
        postscript = font["name"].getDebugName(6) or ""
        body = build(bytes(data[offset : offset + length]), hack_for(postscript))
        if len(body) > length:
            print(
                f"0x{offset:x} {family} {subfamily}: subset is {len(body)} bytes, "
                f"slot is {length}; refusing",
                file=sys.stderr,
            )
            return 1
        replacements.append((offset, length, body))
        print(f"0x{offset:x} {family} / {subfamily}: {len(body)} of {length} bytes")

    try:
        for offset, length, body in replacements:
            data[offset : offset + length] = b"\0" * length
            data[offset : offset + len(body)] = body
        path.write_bytes(data)
    except OSError as exc:
        print(f"{path}: {exc}; close Phoenix first", file=sys.stderr)
        return 1
    print(f"{path}: {len(replacements)} font(s) replaced")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
