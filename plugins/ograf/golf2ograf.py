#!/usr/bin/env python3
"""Turns a GOLF overlay into an OGraf graphic: a title for DaVinci Resolve.

    golf2ograf.py overlay.gol -o Overlay/
    golf2ograf.py overlay.gol --video clip.mp4 -o Overlay/ --name "Flight data"
    golf2ograf.py --file-picker -o GOLF-Overlay/

OGraf is the EBU's open format for HTML graphics. Resolve lists OGraf
graphics as titles on the Edit page and renders them frame by frame. The
graphic written here is golf-overlay.js with the reference renderer (as
WebAssembly), the document and its fonts and images inside it, so the
template is two files that read nothing else:

    Overlay/Overlay.ograf.json    the manifest
    Overlay/Overlay.js            the graphic

With --file-picker the title also gets a file property in the inspector,
for choosing another GOLF file on disk; without a document, that is all it
shows. Whether a graphic may read files is up to the host.

The renderer has to be built first:

    cargo build -p golf-wasm --target wasm32-unknown-unknown --profile wasm

Needs only the Python standard library.
"""

import argparse
import base64
import json
import math
import re
import struct
import sys
import zipfile
from fractions import Fraction
from pathlib import Path
from xml.etree import ElementTree

sys.path.insert(0, str(Path(__file__).resolve().parent.parent.parent / "tools" / "common"))
import mp4_tracks  # noqa: E402

__version__ = "0.1.0"

HERE = Path(__file__).resolve().parent
WASM = HERE.parent.parent / "target/wasm32-unknown-unknown/wasm/golf_wasm.wasm"
NS = "{urn:x-golf:0.1}"
XML_LANG = "{http://www.w3.org/XML/1998/namespace}lang"
SCHEMA = "https://ograf.ebu.io/v1/specification/json-schemas/graphics/schema.json"
PICKER = re.compile(r"[ \t]*/\*@PICKER@\*/.*?/\*@END@\*/\n?", re.S)
# Elements whose begin, end and dur place something on the timeline. The
# same attributes on animations say how the thing moves, not when it is there.
UNTIMED = {"animate", "keyframes", "track", "k", "set"}


def fail(message):
    sys.exit(f"golf2ograf: {message}")


def rate(root):
    try:
        value = Fraction(root.get("frameRate", "30"))
    except (ValueError, ZeroDivisionError):
        return Fraction(30)
    return value if value > 0 else Fraction(30)


def seconds(text, fps):
    """A time value in seconds, or None if it is not one."""
    text = text.strip()
    try:
        if text.endswith("s"):
            return Fraction(text[:-1])
        if text.endswith("f"):
            return Fraction(text[:-1]) / fps
        parts = re.fullmatch(r"(\d+):(\d\d):(\d\d)[:;](\d+)", text)
        if parts:
            h, m, s, f = (int(p) for p in parts.groups())
            # Timecode counts at the nominal rate; close enough for a length.
            return h * 3600 + m * 60 + s + Fraction(f) / math.ceil(fps)
    except (ValueError, ZeroDivisionError):
        pass
    return None


def length(root):
    """When the last timed thing in the document ends, in seconds, or None."""
    fps = rate(root)
    last = Fraction(0)

    def walk(element, origin):
        nonlocal last
        name = element.tag.removeprefix(NS)
        if name in UNTIMED:
            return
        begin = seconds(element.get("begin", ""), fps) or Fraction(0)
        end = seconds(element.get("end", ""), fps)
        dur = seconds(element.get("dur", ""), fps)
        if end is not None:
            last = max(last, origin + end)
        elif dur is not None:
            last = max(last, origin + begin + dur)
        # Items count from the layer they are in.
        inner = origin + begin if name == "layer" else origin
        for child in element:
            walk(child, inner)

    body = root.find(f"{NS}body")
    if body is not None:
        walk(body, Fraction(0))
    offset = seconds(root.get("timeOffset", ""), fps) or Fraction(0)
    return last + offset if last > 0 else None


def video_length(path):
    """How long the picture track of an MP4 or MOV file is, in seconds."""
    try:
        data = mp4_tracks.open_file(path)
        for start, end in mp4_tracks.find(data, 0, len(data), b"moov", b"trak", b"mdia"):
            handler = next(mp4_tracks.find(data, start, end, b"hdlr"), None)
            header = next(mp4_tracks.find(data, start, end, b"mdhd"), None)
            if handler is None or header is None or data[handler[0] + 8 : handler[0] + 12] != b"vide":
                continue
            at = header[0]
            if data[at] == 1:
                timescale, ticks = struct.unpack(">IQ", data[at + 20 : at + 32])
            else:
                timescale, ticks = struct.unpack(">II", data[at + 12 : at + 20])
            return ticks / timescale
    except (OSError, ValueError, struct.error, ZeroDivisionError) as error:
        fail(f"{path}: {error}")
    fail(f"{path}: no picture track found; give the length with --duration")


def languages(root):
    """The document's language, then each language with a string table."""
    found = []
    for lang in [root.get(XML_LANG)] + [e.get(XML_LANG) for e in root.iter(f"{NS}strings")]:
        if lang and lang not in found:
            found.append(lang)
    return found


def resources(root, folder):
    """The fonts and images the document names, by the names it uses."""
    files = {}
    for element in root.iter():
        if element.tag.removeprefix(NS) not in ("font", "image"):
            continue
        src = element.get("src")
        if not src or src in files:
            continue
        if re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", src) or src.startswith("/"):
            fail(f"{src}: only files beside the document can go into a template")
        path = folder / src
        if not path.is_file():
            fail(f"{path}: no such file (named by the document as {src})")
        files[src] = path.read_bytes()
    return files


def title(root, fallback):
    head = root.find(f"{NS}head")
    for meta in head.iter(f"{NS}meta") if head is not None else ():
        if meta.get("name") == "title" and meta.get("content", "").strip():
            return meta.get("content").strip()
    return fallback


def canvas(root):
    element = root.find(f"{NS}head/{NS}canvas")
    try:
        return int(element.get("width")), int(element.get("height"))
    except (AttributeError, TypeError, ValueError):
        return 1920, 1080


def slug(text):
    return re.sub(r"[^A-Za-z0-9]+", "-", text).strip("-") or "GOLF-Overlay"


def manifest(args, name, stem, root, duration):
    properties = {}
    langs = languages(root) if root is not None else []
    if len(langs) > 1 and not args.file_picker:
        properties["language"] = {
            "type": "string",
            "title": "Language",
            "enum": langs,
            "gddType": "select",
            "gddOptions": {"labels": {lang: lang for lang in langs}},
            "default": langs[0],
        }
    elif len(langs) > 1 or args.file_picker:
        # A picked file has languages of its own, so the box takes any tag.
        properties["language"] = {
            "type": "string",
            "title": "Language (" + ", ".join(langs) + ")" if langs else "Language",
            "gddType": "single-line",
            "default": "",
        }
    properties["offset"] = {
        "type": "number",
        "title": "Start at (seconds)",
        "minimum": 0,
        "maximum": max(60, math.ceil(duration)),
        "default": 0,
    }
    properties["opacity"] = {
        "type": "number",
        "title": "Opacity",
        "gddType": "percentage",
        "minimum": 0,
        "maximum": 1,
        "default": 1,
    }
    if args.file_picker:
        properties["file"] = {
            "type": "string",
            "title": "GOLF file",
            "gddType": "file-path",
            "gddOptions": {"extensions": [".gol"]},
            "default": "",
        }
    width, height = canvas(root) if root is not None else (1920, 1080)
    fps = rate(root) if root is not None else Fraction(30)
    return {
        "$schema": SCHEMA,
        "id": args.id or f"golf-overlay-{stem.lower()}",
        "version": "1.0.0",
        "name": name,
        "description": "A GOLF overlay, drawn by the GOLF reference renderer.",
        "main": f"{stem}.js",
        "supportsRealTime": False,
        "supportsNonRealTime": True,
        "stepCount": 1,
        "actionDurations": [
            {"type": "playAction", "duration": 0},
            {"type": "updateAction", "duration": 0},
            {"type": "stopAction", "duration": 0},
        ],
        "schema": {"type": "object", "properties": properties},
        "renderRequirements": [
            {
                "resolution": {"width": {"ideal": width}, "height": {"ideal": height}},
                "frameRate": {"ideal": round(float(fps), 3)},
            }
        ],
        "v_bmd": {"duration": int(duration) if duration == int(duration) else round(duration, 3)},
    }


def main():
    parser = argparse.ArgumentParser(
        description="Turns a GOLF overlay into an OGraf graphic: a title for DaVinci Resolve."
    )
    parser.add_argument("overlay", nargs="?", type=Path, help="the GOLF document")
    parser.add_argument("-o", "--output", required=True, type=Path, help="the folder to write the template into")
    parser.add_argument("--name", help="the title's name in the host (default: the document's title)")
    parser.add_argument("--id", help="the graphic's id (default: made from the name)")
    length_from = parser.add_mutually_exclusive_group()
    length_from.add_argument("--video", type=Path, help="the MP4 or MOV the overlay is for: the title gets its length")
    length_from.add_argument("--duration", type=float, help="the title's default length in seconds (default: the document's)")
    parser.add_argument("--file-picker", action="store_true", help="add a property for choosing another GOLF file on disk")
    parser.add_argument("--ograf", action="store_true", help="also write the template as one .ograf file")
    parser.add_argument("--wasm", type=Path, default=WASM, help="the renderer (default: the one cargo builds in this repository)")
    parser.add_argument("--version", action="version", version=f"golf2ograf {__version__}")
    args = parser.parse_args()

    if args.overlay is None and not args.file_picker:
        parser.error("give a GOLF document, or --file-picker for a title that reads one from disk")
    if not args.wasm.is_file():
        fail(
            f"{args.wasm}: no renderer there. Build it with\n"
            "  cargo build -p golf-wasm --target wasm32-unknown-unknown --profile wasm"
        )

    root, document, files = None, "", {}
    name = args.name or "GOLF Overlay"
    given = video_length(args.video) if args.video else args.duration
    duration = given or 10
    if args.overlay is not None:
        try:
            document = args.overlay.read_text(encoding="utf-8")
            root = ElementTree.fromstring(document)
        except (OSError, UnicodeDecodeError, ElementTree.ParseError) as error:
            fail(f"{args.overlay}: {error}")
        if root.tag != f"{NS}golf":
            fail(f"{args.overlay}: not a GOLF 0.1 document")
        files = resources(root, args.overlay.parent)
        name = args.name or title(root, args.overlay.stem)
        duration = given or float(length(root) or 10)

    embedded = {
        "wasm": base64.b64encode(args.wasm.read_bytes()).decode(),
        "document": document,
        "files": {src: base64.b64encode(data).decode() for src, data in files.items()},
    }
    source = (HERE / "golf-overlay.js").read_text(encoding="utf-8")
    if not args.file_picker:
        source = PICKER.sub("", source)
    marker = "/*@EMBEDDED@*/ null"
    if source.count(marker) != 1:
        fail("golf-overlay.js has no place for the document")
    # U+2028 and U+2029 end a line in older JavaScript; JSON leaves them bare.
    packed = json.dumps(embedded, ensure_ascii=False).replace("\u2028", "\\u2028").replace("\u2029", "\\u2029")
    source = source.replace(marker, packed)

    stem = slug(name)
    described = manifest(args, name, stem, root, duration)
    args.output.mkdir(parents=True, exist_ok=True)
    script = args.output / f"{stem}.js"
    listing = args.output / f"{stem}.ograf.json"
    script.write_text(source, encoding="utf-8")
    listing.write_text(json.dumps(described, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    written = [listing, script]
    if args.ograf:
        archive = args.output.parent / f"{stem}.ograf"
        with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED) as bundle:
            bundle.write(listing, listing.name)
            bundle.write(script, script.name)
        written.append(archive)

    print(f'"{name}": {described["v_bmd"]["duration"]} s', end="")
    if root is not None:
        print(f", {len(files)} fonts and images, languages: {', '.join(languages(root)) or 'none named'}")
    else:
        print(", no document: the file is chosen in the host")
    for path in written:
        print(f"  {path}  ({path.stat().st_size / 1e6:.1f} MB)")


if __name__ == "__main__":
    main()
