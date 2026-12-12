#!/usr/bin/env python3
"""Turns the telemetry a GoPro camera embeds in its video files into a GOLF overlay.

    gopro-gpmf2gol.py GOPR0001.MP4 --info
    gopro-gpmf2gol.py GOPR0001.MP4 -o overlay.gol [--title ...] [--speed-unit mph]

GoPro cameras from the HERO5 on store a metadata track, GPMF, inside each
MP4: the accelerometer and gyroscope, the camera's exposure, and on models
with a GPS receiver the position, altitude and speed. --info lists what a
file holds. Without it the script writes an overlay with:

  - readouts for speed, altitude, g-force, position, time (UTC, from GPS)
    and the camera's exposure;
  - a north-up map of the path, with a marker that follows it.

A file with no GPS (a camera without a receiver, GPS switched off, or no
fix) still gets g-force and exposure.

The file must be as the camera wrote it: editing or re-encoding usually
drops the track. Needs only the Python standard library.
"""

import argparse
import datetime
import math
import struct
import sys
from fractions import Fraction
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "common"))
import telemetry_overlay as overlay  # noqa: E402

__version__ = "0.1.0"

GRAVITY = 9.80665  # m/s², one g


# The MP4 container: enough of it to find a track's samples.


def boxes(data, start, end):
    """(type, start of contents, end) for each box between two offsets."""
    while start + 8 <= end:
        size, kind = struct.unpack(">I4s", data[start : start + 8])
        header = 8
        if size == 1:
            size = struct.unpack(">Q", data[start + 8 : start + 16])[0]
            header = 16
        elif size == 0:
            size = end - start
        if size < header:
            return
        yield kind, start + header, start + size
        start += size


def find(data, start, end, *path):
    for kind, s, e in boxes(data, start, end):
        if kind == path[0]:
            if len(path) == 1:
                yield s, e
            else:
                yield from find(data, s, e, *path[1:])


def tracks(data):
    """Each track's handler type, sample format, timescale and sample table."""
    for ms, me in find(data, 0, len(data), b"moov"):
        for ts, te in find(data, ms, me, b"trak"):
            (mdhd,) = find(data, ts, te, b"mdia", b"mdhd")
            wide = data[mdhd[0]]
            timescale = struct.unpack(">I", data[mdhd[0] + (20 if wide else 12) :][:4])[0]
            handler = next((data[s + 8 : s + 12] for s, _ in find(data, ts, te, b"mdia", b"hdlr")), b"")
            for ss, se in find(data, ts, te, b"mdia", b"minf", b"stbl"):
                table = {kind: s for kind, s, _ in boxes(data, ss, se)}
                yield handler, data[table[b"stsd"] + 12 : table[b"stsd"] + 16], timescale, table


def samples(data, timescale, table):
    """(time, length, bytes) for each sample of a track, times in seconds."""

    def entries(kind, fmt):
        s = table[kind]
        n = struct.unpack(">I", data[s + 4 : s + 8])[0]
        width = struct.calcsize(fmt)
        return [struct.unpack(fmt, data[s + 8 + width * i : s + 8 + width * (i + 1)]) for i in range(n)]

    s = table[b"stsz"]
    uniform, n = struct.unpack(">II", data[s + 4 : s + 12])
    sizes = [uniform] * n if uniform else list(struct.unpack(f">{n}I", data[s + 12 : s + 12 + 4 * n]))
    chunks = [c for (c,) in (entries(b"stco", ">I") if b"stco" in table else entries(b"co64", ">Q"))]
    per_chunk = entries(b"stsc", ">III")
    lengths = [length for n, length in entries(b"stts", ">II") for _ in range(n)]
    out, k, t = [], 0, 0
    for number, offset in enumerate(chunks, 1):
        held = [e for e in per_chunk if e[0] <= number][-1][1]
        for _ in range(held):
            if k >= len(sizes):
                break
            length = lengths[k] if k < len(lengths) else lengths[-1]
            out.append((t / timescale, length / timescale, data[offset : offset + sizes[k]]))
            offset += sizes[k]
            t += length
            k += 1
    return out


# GPMF: keys, lengths and values, nested.

TYPES = {"b": "b", "B": "B", "s": "h", "S": "H", "l": "i", "L": "I", "f": "f", "d": "d", "j": "q", "J": "Q", "q": "i", "Q": "q"}


def klv(data):
    """(key, type, size of one value, how many, bytes) for each entry."""
    at = 0
    while at + 8 <= len(data):
        key = data[at : at + 4]
        if key == b"\0\0\0\0":
            return
        kind, size, repeat = data[at + 4], data[at + 5], struct.unpack(">H", data[at + 6 : at + 8])[0]
        length = size * repeat
        yield key.decode("latin1"), chr(kind) if kind else None, size, repeat, data[at + 8 : at + 8 + length]
        at += 8 + (length + 3) // 4 * 4


def values(kind, size, repeat, data, layout=None):
    """An entry's values: text, a list of numbers, or a list of tuples."""
    if kind in ("c", "F", "U"):
        return data.decode("latin1").rstrip("\0")
    if kind == "?" and layout:
        fmt = ">" + "".join(TYPES.get(c, "") for c in layout)
        if struct.calcsize(fmt) != size:
            return None
        return [struct.unpack(fmt, data[i * size : (i + 1) * size]) for i in range(repeat)]
    if kind in TYPES:
        fmt = TYPES[kind]
        width = struct.calcsize(fmt)
        each = size // width
        flat = struct.unpack(f">{each * repeat}{fmt}", data[: each * repeat * width])
        if kind == "q":
            flat = [x / 65536 for x in flat]
        return [flat[i * each : (i + 1) * each] for i in range(repeat)] if each > 1 else list(flat)
    return None


def streams(payload):
    """Each stream in a payload: its key, values and the entries that describe it."""
    for key, _, _, _, device in klv(payload):
        if key != "DEVC":
            continue
        name = None
        for key, kind, size, repeat, data in klv(device):
            if key == "DVNM":
                name = values(kind, size, repeat, data)
            if key != "STRM":
                continue
            stream = {"device": name}
            for key, kind, size, repeat, data in klv(data):
                if key in ("SIUN", "UNIT"):
                    # One unit for each value in a sample, each padded to the same width.
                    text = data.decode("latin1")
                    stream["unit"] = ", ".join(text[i : i + size].strip("\0 ") for i in range(0, len(text), size or 1))
                elif key in ("STNM", "SCAL", "TYPE", "GPSF", "GPSU", "GPSP"):
                    stream[key] = values(kind, size, repeat, data)
                elif kind is not None and key not in ("TSMP", "STMP", "ORIN", "ORIO", "MTRX", "TMPC", "AALP", "GPSA", "TICK", "TOCK", "EMPT"):
                    stream["key"] = key
                    stream["raw"] = (kind, size, repeat, data)
            if "key" in stream:
                stream["count"] = stream["raw"][2]
                yield stream


def scaled(stream):
    """A stream's values divided by its SCAL entry, as tuples."""
    data = values(*stream["raw"], stream.get("TYPE"))
    if not data:
        return []
    scale = stream.get("SCAL") or [1]
    rows = [row if isinstance(row, tuple) else (row,) for row in data]
    if len(scale) == 1:
        return [tuple(v / scale[0] for v in row) for row in rows]
    return [tuple(v / s for v, s in zip(row, scale)) for row in rows]


def read(path):
    """The video's frame rate and frame count, and the GPMF payloads with their times."""
    data = open(path, "rb").read()
    video = payloads = None
    for handler, kind, timescale, table in tracks(data):
        if handler == b"vide" and video is None:
            frames = samples(data, timescale, table)
            if frames:
                video = (overlay.usual_rate(Fraction(len(frames)) / Fraction(sum(f[1] for f in frames)).limit_denominator(100000)), len(frames))
        if kind == b"gpmd" and payloads is None:
            payloads = samples(data, timescale, table)
    if video is None:
        sys.exit(f"{path}: no video track found")
    if not payloads:
        sys.exit(f"{path}: no GoPro metadata track. It is only in files as the camera wrote them; editing or re-encoding usually drops it")
    return video, payloads


def series(payloads, key):
    """(time, values) for every sample of one stream, spread evenly across each payload."""
    out = []
    for start, length, payload in payloads:
        for stream in streams(payload):
            if stream["key"] != key:
                continue
            rows = scaled(stream)
            for i, row in enumerate(rows):
                out.append((start + length * i / len(rows), row, stream))
    return out


def at_frames(points, count, fps, blend=True):
    """A series as one value per frame: blended between the samples either side, or the nearest."""
    out, k = [], 0
    for i in range(count):
        t = i / fps
        while k + 1 < len(points) and points[k + 1][0] <= t:
            k += 1
        a = points[k]
        b = points[min(k + 1, len(points) - 1)]
        if blend and b[0] > a[0] and a[0] <= t:
            f = (t - a[0]) / (b[0] - a[0])
            out.append(tuple(x + (y - x) * f for x, y in zip(a[1], b[1])))
        else:
            out.append(a[1])
    return out


def info(path, video, payloads, max_dop):
    rate, count = video
    total = sum(p[1] for p in payloads) or 1
    found, devices = {}, []
    for _, _, payload in payloads:
        for stream in streams(payload):
            if stream["device"] not in devices:
                devices.append(stream["device"])
            entry = found.setdefault(stream["key"], [0, stream])
            entry[0] += stream["count"]
    print(f"{path}")
    print(f"  recorded by {', '.join(str(d) for d in devices)}")
    print(f"  video: {count} frames at {rate} fps, {count / float(Fraction(rate)):.1f} s")
    print(f"  metadata: {len(payloads)} payloads over {total:.1f} s\n")
    print(f"  {'key':5} {'per second':>10}  name and units")
    for key, (n, stream) in found.items():
        unit = f" [{stream['unit']}]" if stream.get("unit") else ""
        print(f"  {key:5} {n / total:10.1f}  {stream.get('STNM') or ''}{unit}")
    fixes = gps(payloads, max_dop)
    if fixes is None:
        print("\n  GPS: none recorded")
    else:
        points, locked = fixes
        if not locked:
            print(f"\n  GPS: {len(points)} samples, none with a usable fix")
        else:
            first = locked[0][1]
            print(f"\n  GPS: {len(locked)} of {len(points)} samples with a usable fix, from {locked[0][0]:.1f} s to {locked[-1][0]:.1f} s")
            print(f"       starts at {first[0]:.5f}, {first[1]:.5f}, altitude {first[2]:.0f} m")
            when = clock(payloads)
            if when:
                print(f"       {when[1]:%Y-%m-%d %H:%M:%S} UTC at {when[0]:.1f} s into the clip")


def gps(payloads, max_dop=10.0):
    """Every GPS sample, and those worth trusting: (time, (lat, lon, altitude, speed)).

    A sample is trusted when the receiver had a fix, its dilution of
    precision was under max_dop (GoPro suggests 5 for good data; 10 keeps
    more and still drops the receiver's "no idea" value of 99.99), and it
    has not jumped
    further from the sample before than its reported speed allows. Receivers
    jump like that while they find themselves again after losing the sky.
    """
    raw = []  # (time, values, fix, dilution of precision)
    for t, row, _ in series(payloads, "GPS9"):
        # GPS9 carries its own: lat, lon, alt, 2D, 3D, days, seconds, DOP, fix.
        raw.append((t, row[:4], row[8], row[7]))
    if not raw:
        for t, row, stream in series(payloads, "GPS5"):
            raw.append((t, row[:4], (stream.get("GPSF") or [0])[0], (stream.get("GPSP") or [9999])[0] / 100))
    if not raw:
        return None
    points, locked = [], []
    for i, (t, row, fix, dop) in enumerate(raw):
        points.append((t, row))
        if fix < 2 or dop >= max_dop:
            continue
        if i:
            before = raw[i - 1]
            east, north = overlay.metres([before[1][0], row[0]], [before[1][1], row[1]])
            step = math.hypot(east[1], north[1]) / max(t - before[0], 1e-3)
            if step > 3 * row[3] + 5:
                continue
        locked.append((t, row))
    return points, locked


def clock(payloads):
    """(time into the clip, UTC) from the first payload whose GPS had a fix."""
    for start, _, payload in payloads:
        for stream in streams(payload):
            if stream["key"] == "GPS9":
                rows = scaled(stream)
                if rows and rows[0][8] >= 2:
                    days, seconds = rows[0][5], rows[0][6]
                    return start, datetime.datetime(2000, 1, 1) + datetime.timedelta(days=days, seconds=seconds)
            if stream["key"] == "GPS5" and (stream.get("GPSF") or [0])[0] >= 2 and stream.get("GPSU"):
                try:
                    return start, datetime.datetime.strptime(stream["GPSU"][:12], "%y%m%d%H%M%S")
                except ValueError:
                    pass
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--version", action="version", version=f"gopro-gpmf2gol {__version__}")
    ap.add_argument("video", help="an MP4 as the camera wrote it")
    ap.add_argument("--info", action="store_true", help="list what the file's metadata track holds, and write nothing")
    overlay.add_arguments(ap)
    ap.add_argument("--max-dop", type=float, default=10.0, help="ignore GPS samples whose dilution of precision is this or worse (default 10)")
    ap.add_argument("--speed-unit", choices=["km/h", "mph", "m/s", "kn"], default="km/h")
    args = ap.parse_args()

    video, payloads = read(args.video)
    if args.info:
        info(args.video, video, payloads, args.max_dop)
        return
    if not args.output:
        ap.error("-o/--output is required (or --info to list what the file holds)")

    rate, total = video
    fps = float(Fraction(rate))

    # Position, altitude and speed, where the receiver had a fix.
    cells, small, track, when = [], [], None, None
    east = north = None
    fixes = gps(payloads, args.max_dop)
    locked = fixes[1] if fixes else []
    if len(locked) >= 2:
        rows = at_frames(locked, total, fps)
        # More than half a second from a trusted sample there is nothing to show.
        known, k = [], 0
        for i in range(total):
            t = i / fps
            while k + 1 < len(locked) and abs(locked[k + 1][0] - t) <= abs(locked[k][0] - t):
                k += 1
            known.append(abs(locked[k][0] - t) <= 0.5)
        east, north = overlay.metres([r[0] for r in rows], [r[1] for r in rows])
        # The receiver reports about 18 or 10 positions a second; smooth over
        # half a second each side to take out its jitter.
        half = max(1, round(fps / 2))
        east, north = overlay.smooth(east, half), overlay.smooth(north, half)
        _, course = overlay.motion(east, north, fps)
        factor = {"km/h": 3.6, "mph": 2.2369363, "m/s": 1.0, "kn": 1.9438445}[args.speed_unit]
        speed = overlay.smooth([r[3] * factor for r in rows], max(1, round(fps / 4)))

        def shown(texts):
            return [text if ok else "—" for text, ok in zip(texts, known)]

        cells.append(("speed", "SPEED", shown([f"{s:.0f} {args.speed_unit}" for s in speed]), True))
        cells.append(("altitude", "ALTITUDE", shown([f"{r[2]:.0f} m".replace("-", "−") for r in rows]), True))
        small = [
            ("latitude", "LATITUDE", shown([f"{r[0]:.5f}°".replace("-", "−") for r in rows])),
            ("longitude", "LONGITUDE", shown([f"{r[1]:.5f}°".replace("-", "−") for r in rows])),
        ]
        track = (east, north, course)
        when = clock(payloads)

    # G-force: the accelerometer's reading, gravity included, averaged over each frame.
    accl = series(payloads, "ACCL")
    if accl:
        force, k = [], 0
        for i in range(total):
            a, b = i / fps, (i + 1) / fps
            while k < len(accl) and accl[k][0] < a:
                k += 1
            j = k
            while j < len(accl) and accl[j][0] < b:
                j += 1
            inside = [p[1] for p in accl[k:j]] or [accl[min(k, len(accl) - 1)][1]]
            mean = [sum(axis) / len(inside) for axis in zip(*inside)]
            force.append(math.sqrt(sum(v * v for v in mean)) / GRAVITY)
        force = overlay.smooth(force, max(1, round(fps / 8)))
        cells.append(("force", "G-FORCE", [f"{g:.1f} g" for g in force], False))

    # Exposure: ISO and shutter time, at the nearest sample to each frame.
    iso = series(payloads, "ISOE") or [(t, (row[0] * 100,), s) for t, row, s in series(payloads, "ISOG")]
    shutter = series(payloads, "SHUT")
    camera = None
    if iso or shutter:
        isos = at_frames(iso, total, fps, blend=False) if iso else None
        shutters = at_frames(shutter, total, fps, blend=False) if shutter else None
        camera = []
        for i in range(total):
            parts = []
            if isos:
                # Rounded as cameras show it, so the readout is not a blur of digits.
                parts.append(f"ISO {round(isos[i][0] / 10) * 10 if isos[i][0] >= 200 else round(isos[i][0] / 5) * 5:.0f}")
            if shutters and shutters[i][0] > 0:
                per = 1 / shutters[i][0]
                parts.append(f"1/{round(per, -1 if per >= 100 else 0):.0f} s" if per >= 1 else f"{shutters[i][0]:.1f} s")
            camera.append("  ·  ".join(parts))

    clocks = None
    if when:
        clocks = [f"{when[1] + datetime.timedelta(seconds=i / fps - when[0]):%Y-%m-%d %H:%M:%S} UTC" for i in range(total)]

    first, last = overlay.part(args, total, fps, "the clip")
    cut = slice(first, last)
    overlay.write(
        args.output,
        generator=f"gopro-gpmf2gol {__version__}",
        source="GoPro telemetry",
        rate=rate,
        count=last - first,
        title=args.title or "GoPro",
        place=args.place,
        credit=args.credit,
        fonts=args.fonts,
        updates=args.updates,
        clock=clocks[cut] if clocks else None,
        cells=[(key, label, texts[cut], slow) for key, label, texts, slow in cells],
        small=[(key, label, texts[cut]) for key, label, texts in small],
        camera=camera[cut] if camera else None,
        track=tuple(v[cut] for v in track) if track else None,
        marker="The camera",
    )
    overlay.report(args.output, rate, first, last, total, east[cut] if east else None, north[cut] if north else None)
    if not track:
        why = "the file has no GPS stream" if fixes is None else "the GPS never had a usable fix"
        print(f"no speed, position or map: {why}", file=sys.stderr)


if __name__ == "__main__":
    main()
