#!/usr/bin/env python3
"""Turns the per-frame metadata a Sony camera embeds in its MXF files into a GOLF overlay.

    sony-mxf2gol.py 254_0110.MXF --info
    sony-mxf2gol.py 254_0110.MXF -o overlay.gol [--title ...]

Sony's cinema and broadcast cameras write XAVC video in MXF files. Each frame
carries ancillary data packets holding acquisition metadata: the camera's
exposure and white balance, the lens when it reports itself, and the gyroscope
and accelerometer, sampled many times a frame. --info lists what a file holds.
Without it the script writes an overlay with readouts for g-force, how fast
the camera is turning, the time and the camera's settings.

The camera and lens sets follow SMPTE RDD 18; the motion sets are Sony's own,
and the meaning of the tags used here comes from the tag tables of the
telemetry-parser project and from reading a file. Needs only the Python
standard library.
"""

import argparse
import datetime
import math
import mmap
import struct
import sys
from fractions import Fraction
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "common"))
import telemetry_overlay as overlay  # noqa: E402

__version__ = "0.1.0"

SMPTE = b"\x06\x0e\x2b\x34"
# A frame's ancillary data packets (SMPTE ST 436), wrapped one frame at a time.
ANCILLARY = bytes.fromhex("060e2b34010201010d010301170102")
# Header sets: a track, for the frame rate; the identification, for the date.
TRACK = bytes.fromhex("060e2b34025301010d01010101013b00")
IDENTIFICATION = bytes.fromhex("060e2b34025301010d01010101013000")
# Acquisition metadata sets, by the end of their key.
LENS, CAMERA, SONY = "0c02010101010000", "0c02010102010000", "0c0201017f010000"


def packets(data, at, end):
    """The file's packets, each a 16-byte key, a length and a value: (key, start, length)."""
    while at + 17 <= end:
        key = data[at : at + 16]
        if key[:4] != SMPTE:
            return
        size, start = data[at + 16], at + 17
        if size & 0x80:
            count = size & 0x7F
            size = int.from_bytes(data[start : start + count], "big")
            start += count
        yield key, start, size
        at = start + size


def tags(data, at, end):
    """A set's entries: a two-byte tag, a two-byte length and a value."""
    while at + 4 <= end:
        tag, size = struct.unpack(">HH", data[at : at + 4])
        yield tag, bytes(data[at + 4 : at + 4 + size])
        at += 4 + size


def ancillary(value):
    """The acquisition metadata in one frame's packets, joined in order.

    Each packet is Sony's (identifiers 0x43, 0x05) and starts with its place
    in the sequence; a set that does not fit one packet runs on into the next.
    """
    (count,) = struct.unpack(">H", value[:2])
    at, parts = 2, []
    for _ in range(count):
        if at + 14 > len(value):
            break
        _line, _wrap, _coding, _samples, length, each = struct.unpack(">HBBHII", value[at : at + 14])
        at += 14
        packet = value[at : at + length * each]
        at += length * each
        if len(packet) >= 4 and packet[0] == 0x43 and packet[1] == 0x05:
            parts.append((packet[3], packet[4 : 3 + packet[2]]))
    return b"".join(part for _, part in sorted(parts, key=lambda p: p[0]))


def number(value, signed=False):
    return int.from_bytes(value, "big", signed=signed)


def ratio(value):
    top, bottom = struct.unpack(">ii", value)
    return Fraction(top, bottom) if bottom else None


def triples(value):
    """An array of readings on three axes: a count, a size, then 16-bit numbers."""
    if len(value) < 8:
        return []
    count, each = struct.unpack(">II", value[:8])
    if each != 6:
        return []
    flat = struct.unpack(f">{count * 3}h", value[8 : 8 + count * 6])
    return [flat[i : i + 3] for i in range(0, len(flat), 3)]


def frame(sets):
    """What one frame's metadata says, as a dictionary of the values found."""
    out = {}
    for key, start, size in packets(sets, 0, len(sets)):
        kind = bytes(key[8:]).hex()
        found = dict(tags(sets, start, start + size))
        if kind == LENS:
            name = found.get(0x8007, b"").rstrip(b"\0").decode("utf-8", "replace")
            if name and name != "Unknown":
                out["lens"] = name
        elif kind == CAMERA:
            if 0x810B in found:
                out["iso"] = number(found[0x810B])
            if 0x8109 in found:
                out["shutter"] = ratio(found[0x8109])
            if 0x8108 in found:
                out["angle"] = number(found[0x8108]) / 60
            if 0x810E in found:
                out["kelvin"] = number(found[0x810E])
            if 0x810A in found:
                out["gain"] = number(found[0x810A], signed=True) / 100
            if 0x8106 in found:
                out["capture"] = ratio(found[0x8106])
            if 0x8114 in found:
                out["camera"] = found[0x8114].rstrip(b"\0").decode("utf-8", "replace")
        elif kind == SONY:
            # Gyroscope: readings, and how many of its units make a degree a second.
            if 0xE43B in found and 0xE439 in found:
                (per,) = struct.unpack(">f", found[0xE439])
                readings = triples(found[0xE43B])
                if per and readings:
                    out["turning"] = sum(math.sqrt(x * x + y * y + z * z) for x, y, z in readings) / len(readings) / per
                    out["gyro"] = len(readings)
            # Accelerometer: readings, and how many of its units make one g.
            if 0xE44B in found and 0xE449 in found:
                (per,) = struct.unpack(">f", found[0xE449])
                readings = triples(found[0xE44B])
                if per and readings:
                    out["force"] = sum(math.sqrt(x * x + y * y + z * z) for x, y, z in readings) / len(readings) / per
                    out["accelerometer"] = len(readings)
    return out


def read(path):
    """Returns the frame rate, the date the file was written, and each frame's values."""
    with open(path, "rb") as f:
        data = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
    if data[:4] != SMPTE:
        sys.exit(f"{path}: not an MXF file")
    rate = written = None
    frames = []
    for key, start, size in packets(data, 0, len(data)):
        if key[:15] == ANCILLARY:
            frames.append(frame(ancillary(data[start : start + size])))
        elif key == TRACK and rate is None:
            found = dict(tags(data, start, start + size))
            if 0x4B01 in found:
                rate = ratio(found[0x4B01])
        elif key == IDENTIFICATION and written is None:
            found = dict(tags(data, start, start + size))
            if len(found.get(0x3C06, b"")) == 8:
                year, month, day, hour, minute, second, _ = struct.unpack(">HBBBBBB", found[0x3C06])
                try:
                    written = datetime.datetime(year, month, day, hour, minute, second)
                except ValueError:
                    pass
    if not rate:
        sys.exit(f"{path}: no frame rate found in the file's header")
    if not any(frames):
        sys.exit(f"{path}: no Sony acquisition metadata found in the frames")
    return rate, written, frames


def model(frames):
    """The camera's model: the first word of its description, which also holds its serial number."""
    described = next((f["camera"] for f in frames if f.get("camera")), "")
    return described.split()[0] if described else "Sony camera"


def info(path, rate, written, frames):
    fps = float(rate)

    def share(key):
        n = sum(1 for f in frames if f.get(key) is not None)
        return f"in {n} of {len(frames)} frames" if n else "not recorded"

    def spread(key, form):
        values = [f[key] for f in frames if f.get(key) is not None]
        if not values:
            return ""
        low, high = min(values), max(values)
        return f", {form(low)}" if low == high else f", {form(low)} to {form(high)}"

    print(path)
    print(f"  recorded by {model(frames)}")
    if written:
        print(f"  written {written:%Y-%m-%d %H:%M:%S} UTC by the camera's clock")
    print(f"  video: {len(frames)} frames at {rate} fps, {len(frames) / fps:.1f} s\n")
    print(f"  {'ISO':20} {share('iso')}{spread('iso', str)}")
    print(f"  {'shutter time':20} {share('shutter')}{spread('shutter', lambda v: f'{v} s')}")
    print(f"  {'shutter angle':20} {share('angle')}{spread('angle', lambda v: f'{v:g}°')}")
    print(f"  {'colour temperature':20} {share('kelvin')}{spread('kelvin', lambda v: f'{v} K')}")
    print(f"  {'lens':20} {share('lens')}")
    for label, key, count in [("gyroscope", "turning", "gyro"), ("accelerometer", "force", "accelerometer")]:
        each = [f[count] for f in frames if f.get(count)]
        note = f", about {round(sum(each) / len(each) * fps)} readings a second" if each else ""
        print(f"  {label:20} {share(key)}{note}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--version", action="version", version=f"sony-mxf2gol {__version__}")
    ap.add_argument("video", help="an MXF file as the camera wrote it")
    ap.add_argument("--info", action="store_true", help="list what the file's metadata holds, and write nothing")
    overlay.add_arguments(ap)
    args = ap.parse_args()

    rate, written, frames = read(args.video)
    if args.info:
        info(args.video, rate, written, frames)
        return
    if not args.output:
        ap.error("-o/--output is required (or --info to list what the file holds)")

    total = len(frames)
    fps = float(rate)

    def nearest(key):
        """A value for every frame: its own, or the last one seen, or the first."""
        out, last = [], next((f[key] for f in frames if f.get(key) is not None), None)
        for f in frames:
            last = f[key] if f.get(key) is not None else last
            out.append(last)
        return out

    # G-force and turning: each frame's readings averaged, then steadied
    # over a quarter of a second so the figures can be read.
    cells = []
    steady = max(1, round(fps / 8))
    if any("force" in f for f in frames):
        force = overlay.smooth([v or 0.0 for v in nearest("force")], steady)
        cells.append(("force", "G-FORCE", [f"{g:.2f} g" for g in force], False))
    if any("turning" in f for f in frames):
        turning = overlay.smooth([v or 0.0 for v in nearest("turning")], steady)
        cells.append(("turning", "TURNING", [f"{t:.1f} °/s" for t in turning], False))

    camera = None
    if any("iso" in f or "shutter" in f for f in frames):
        isos, shutters, angles, kelvins = nearest("iso"), nearest("shutter"), nearest("angle"), nearest("kelvin")
        camera = []
        for i in range(total):
            parts = []
            if isos[i]:
                parts.append(f"ISO {isos[i]}")
            if shutters[i]:
                parts.append(f"1/{round(1 / shutters[i])} s" if shutters[i] < 1 else f"{float(shutters[i]):.1f} s")
            if angles[i]:
                parts.append(f"{angles[i]:g}°")
            if kelvins[i]:
                parts.append(f"{kelvins[i]} K")
            camera.append("  ·  ".join(parts))

    clocks = None
    if written:
        clocks = [f"{written + datetime.timedelta(seconds=i / fps):%Y-%m-%d %H:%M:%S} UTC" for i in range(total)]

    first, last = overlay.part(args, total, fps, "the clip")
    cut = slice(first, last)
    overlay.write(
        args.output,
        generator=f"sony-mxf2gol {__version__}",
        source=f"{model(frames)} acquisition metadata",
        rate=str(rate),
        count=last - first,
        title=args.title or model(frames),
        place=args.place,
        credit=args.credit,
        fonts=args.fonts,
        updates=args.updates,
        clock=clocks[cut] if clocks else None,
        cells=[(key, label, texts[cut], slow) for key, label, texts, slow in cells],
        camera=camera[cut] if camera else None,
    )
    overlay.report(args.output, str(rate), first, last, total, None, None)


if __name__ == "__main__":
    main()
