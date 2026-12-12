#!/usr/bin/env python3
"""Turns the telemetry a DJI Osmo camera embeds in its video files into a GOLF overlay.

    dji-djmd2gol.py CAM_0017_D.OSV --info
    dji-djmd2gol.py CAM_0017_D.OSV -o overlay.gol [--title ...] [--speed-unit mph]

DJI's Osmo 360 and Osmo Action cameras store a metadata track, djmd, inside
each video file, with one entry per frame: the exposure, the camera's
attitude and its accelerometer, and the position while a GPS source (DJI's
GPS remote) is connected. --info lists what a file holds. Without it the
script writes an overlay with:

  - readouts for speed, altitude, g-force, position, the time and the
    camera's exposure;
  - a north-up map of the path, with a marker that follows it.

A file with no GPS still gets g-force and exposure.

The entries are protocol buffers with no published schema; the meaning of
the fields used here comes from ExifTool's DJI tables and from reading
files. Needs only the Python standard library.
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
from mp4_tracks import boxes, open_file, samples, tracks  # noqa: E402

__version__ = "0.1.0"

# The layouts this script understands, by the schema name each file carries.
# The Action cameras share the Osmo 360's layout according to ExifTool; only
# the Osmo 360's has been tried on a real file.
LAYOUTS = {
    "dvtm_oq101.proto": "Osmo 360",
    "dvtm_ac203.proto": "Osmo Action 4",
    "dvtm_ac204.proto": "Osmo Action 5 Pro",
    "dvtm_ac206.proto": "Osmo Action 6",
}


# Protocol buffers: field numbers, wire types and values, nested.


def varint(data, at):
    value = shift = 0
    while True:
        byte = data[at]
        at += 1
        value |= (byte & 0x7F) << shift
        shift += 7
        if byte < 0x80:
            return value, at


def fields(data):
    """(field number, value) for each field of a message; nested messages stay as bytes."""
    at = 0
    while at < len(data):
        key, at = varint(data, at)
        number, wire = key >> 3, key & 7
        if wire == 0:
            value, at = varint(data, at)
        elif wire == 1:
            value, at = data[at : at + 8], at + 8
        elif wire == 2:
            length, at = varint(data, at)
            value, at = data[at : at + length], at + length
        elif wire == 5:
            value, at = data[at : at + 4], at + 4
        else:
            return
        yield number, value


def get(message, *path):
    """The first value at a path of field numbers, or None."""
    for number in path:
        if not isinstance(message, (bytes, bytearray)):
            return None
        message = next((value for n, value in fields(message) if n == number), None)
        if message is None:
            return None
    return message


def f32(value):
    return struct.unpack("<f", value)[0] if isinstance(value, (bytes, bytearray)) and len(value) == 4 else None


def f64(value):
    return struct.unpack("<d", value)[0] if isinstance(value, (bytes, bytearray)) and len(value) == 8 else None


def text(value):
    return value.decode("utf-8", "replace") if isinstance(value, (bytes, bytearray)) else None


def created(data):
    """When the file says it was made, in UTC, from the movie header."""
    for ms, me in ((s, e) for kind, s, e in boxes(data, 0, len(data)) if kind == b"moov"):
        for kind, s, _ in boxes(data, ms, me):
            if kind == b"mvhd":
                seconds = struct.unpack(">Q", data[s + 4 : s + 12])[0] if data[s] else struct.unpack(">I", data[s + 4 : s + 8])[0]
                if seconds:
                    return datetime.datetime(1904, 1, 1) + datetime.timedelta(seconds=seconds)
    return None


def read(path):
    """The video's frame rate, and the metadata track's header and per-frame entries."""
    data = open_file(path)
    video = entries = None
    for handler, kind, timescale, table in tracks(data):
        if handler == b"vide" and video is None:
            frames = samples(data, timescale, table)
            if frames:
                video = (overlay.usual_rate(Fraction(len(frames)) / Fraction(sum(f[1] for f in frames)).limit_denominator(100000)), len(frames))
        if kind == b"djmd" and entries is None:
            entries = [bytes(sample) for _, _, sample in samples(data, timescale, table)]
    if video is None:
        sys.exit(f"{path}: no video track found")
    if not entries:
        sys.exit(f"{path}: no DJI metadata track. It is only in files as the camera wrote them; exporting or re-encoding usually drops it")
    header = get(entries[0], 1, 1) or b""
    schema = text(get(header, 1)) or "unknown"
    about = {"schema": schema, "model": text(get(header, 10)) or "unknown", "firmware": text(get(header, 6)) or "unknown", "created": created(data)}
    if schema not in LAYOUTS:
        known = ", ".join(sorted(set(LAYOUTS.values())))
        sys.exit(f"{path}: recorded by {about['model']} with the layout {schema}, which this script does not understand yet. It reads: {known}")
    return video, about, entries


def frame(entry):
    """What one frame's entry holds, as a dictionary; missing things are left out."""
    out = {}
    body = get(entry, 3)
    if body is None:
        return out
    settings = get(body, 2) or b""
    iso = f32(get(settings, 3, 1))
    if iso:
        out["iso"] = iso
    shutter = get(settings, 4, 1)
    if isinstance(shutter, (bytes, bytearray)) and shutter:
        # Two numbers packed together: exposure time as a fraction of a second.
        top, at = varint(shutter, 0)
        bottom, _ = varint(shutter, at) if at < len(shutter) else (0, at)
        if top and bottom:
            out["shutter"] = top / bottom
    kelvin = get(settings, 6, 1)
    if isinstance(kelvin, int) and kelvin:
        out["kelvin"] = kelvin
    force = get(settings, 10)
    if isinstance(force, (bytes, bytearray)) and force:
        axes = [f32(value) or 0.0 for _, value in fields(force)]
        out["force"] = math.sqrt(sum(a * a for a in axes))
    out["attitude"] = get(settings, 9) is not None
    motion = get(body, 3, 2, 1)
    out["motion"] = sum(1 for n, _ in fields(motion) if n == 3) if isinstance(motion, (bytes, bytearray)) else 0
    place = get(body, 4, 2)
    if isinstance(place, (bytes, bytearray)):
        latitude, longitude = f64(get(place, 1, 2)), f64(get(place, 1, 3))
        if latitude is not None and longitude is not None and (latitude or longitude):
            out["position"] = (latitude, longitude)
            altitude = get(place, 2)
            if isinstance(altitude, int):
                # Millimetres, as a signed 64-bit number.
                out["altitude"] = (altitude - (1 << 64) if altitude >= 1 << 63 else altitude) / 1000
    return out


def info(path, video, about, frames):
    rate, count = video
    fps = float(Fraction(rate))

    def share(key):
        n = sum(1 for f in frames if f.get(key))
        return f"in {n} of {len(frames)} frames" if n else "not recorded"

    print(path)
    print(f"  recorded by {about['model']}, firmware {about['firmware']}, layout {about['schema']}")
    if about["created"]:
        print(f"  created {about['created']:%Y-%m-%d %H:%M:%S} UTC by the camera's clock")
    print(f"  video: {count} frames at {rate} fps, {count / fps:.1f} s")
    print(f"  metadata: {len(frames)} entries, one per frame\n")
    for label, key in [("ISO", "iso"), ("shutter time", "shutter"), ("colour temperature", "kelvin"), ("accelerometer", "force"), ("attitude", "attitude")]:
        print(f"  {label:20} {share(key)}")
    rates = sorted({f["motion"] for f in frames if f.get("motion")})
    print(f"  {'motion samples':20} {f'about {round(sum(f.get('motion', 0) for f in frames) / len(frames) * fps)} a second' if rates else 'not recorded'}")
    placed = [i for i, f in enumerate(frames) if "position" in f]
    if not placed:
        print("\n  GPS: none recorded. These cameras have no receiver; position is written while DJI's GPS remote is connected")
    else:
        first = frames[placed[0]]["position"]
        updates = sum(1 for a, b in zip(placed, placed[1:]) if frames[a]["position"] != frames[b]["position"]) + 1
        print(f"\n  GPS: in {len(placed)} of {len(frames)} frames, from {placed[0] / fps:.1f} s to {placed[-1] / fps:.1f} s, {updates} positions")
        print(f"       starts at {first[0]:.5f}, {first[1]:.5f}, altitude {frames[placed[0]].get('altitude', 0):.0f} m")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--version", action="version", version=f"dji-djmd2gol {__version__}")
    ap.add_argument("video", help="a video file as the camera wrote it (.OSV or .MP4)")
    ap.add_argument("--info", action="store_true", help="list what the file's metadata track holds, and write nothing")
    overlay.add_arguments(ap)
    ap.add_argument("--speed-unit", choices=["km/h", "mph", "m/s", "kn"], default="km/h")
    args = ap.parse_args()

    video, about, entries = read(args.video)
    frames = [frame(entry) for entry in entries]
    if args.info:
        info(args.video, video, about, frames)
        return
    if not args.output:
        ap.error("-o/--output is required (or --info to list what the file holds)")

    rate, total = video
    fps = float(Fraction(rate))
    # One entry per frame; a file cut short may have a few more of one than the other.
    frames = (frames + [{}] * total)[:total]

    def nearest(key):
        """A value for every frame: its own, or the last one seen, or the first."""
        out, last = [], next((f[key] for f in frames if key in f), None)
        for f in frames:
            last = f.get(key, last)
            out.append(last)
        return out

    # Position: the receiver reports about once a second and each entry
    # repeats the last report, so take the frames where it changes and
    # move steadily between them.
    cells, small, track = [], [], None
    east = north = None
    placed = [i for i, f in enumerate(frames) if "position" in f]
    reports = [i for n, i in enumerate(placed) if n == 0 or frames[i]["position"] != frames[placed[n - 1]]["position"]]
    if len(reports) >= 2:
        latitude, longitude, altitude = [], [], []
        k = 0
        for i in range(total):
            while k + 1 < len(reports) and reports[k + 1] <= i:
                k += 1
            a, b = reports[k], reports[min(k + 1, len(reports) - 1)]
            f = (i - a) / (b - a) if b > a and i >= a else 0.0
            pa, pb = frames[a], frames[b]
            latitude.append(pa["position"][0] + (pb["position"][0] - pa["position"][0]) * f)
            longitude.append(pa["position"][1] + (pb["position"][1] - pa["position"][1]) * f)
            altitude.append(pa.get("altitude", 0.0) + (pb.get("altitude", 0.0) - pa.get("altitude", 0.0)) * f)
        known = ["position" in f for f in frames]
        east, north = overlay.metres(latitude, longitude)
        half = round(fps)
        east, north = overlay.smooth(east, half), overlay.smooth(north, half)
        speed, course = overlay.motion(east, north, fps)
        factor = {"km/h": 3.6, "mph": 2.2369363, "m/s": 1.0, "kn": 1.9438445}[args.speed_unit]

        def shown(texts):
            return [t if ok else "—" for t, ok in zip(texts, known)]

        cells.append(("speed", "SPEED", shown([f"{s * factor:.0f} {args.speed_unit}" for s in speed]), True))
        cells.append(("altitude", "ALTITUDE", shown([f"{a:.0f} m".replace("-", "−") for a in altitude]), True))
        small = [
            ("latitude", "LATITUDE", shown([f"{v:.5f}°".replace("-", "−") for v in latitude])),
            ("longitude", "LONGITUDE", shown([f"{v:.5f}°".replace("-", "−") for v in longitude])),
        ]
        track = (east, north, course)

    # G-force: the size of the accelerometer's reading, gravity included.
    if any("force" in f for f in frames):
        force = overlay.smooth([v or 0.0 for v in nearest("force")], max(1, round(fps / 8)))
        cells.append(("force", "G-FORCE", [f"{g:.1f} g" for g in force], False))

    # Exposure and white balance.
    camera = None
    if any("iso" in f or "shutter" in f for f in frames):
        isos, shutters, kelvins = nearest("iso"), nearest("shutter"), nearest("kelvin")
        camera = []
        for i in range(total):
            parts = []
            if isos[i]:
                parts.append(f"ISO {round(isos[i] / 10) * 10 if isos[i] >= 200 else round(isos[i] / 5) * 5:.0f}")
            if shutters[i]:
                per = 1 / shutters[i]
                parts.append(f"1/{round(per, -2 if per >= 1000 else -1 if per >= 100 else 0):.0f} s" if per >= 1 else f"{shutters[i]:.1f} s")
            if kelvins[i]:
                parts.append(f"{round(kelvins[i], -2)} K")
            camera.append("  ·  ".join(parts))

    clocks = None
    if about["created"]:
        clocks = [f"{about['created'] + datetime.timedelta(seconds=i / fps):%Y-%m-%d %H:%M:%S} UTC" for i in range(total)]

    first, last = overlay.part(args, total, fps, "the clip")
    cut = slice(first, last)
    overlay.write(
        args.output,
        generator=f"dji-djmd2gol {__version__}",
        source=f"{about['model']} telemetry",
        rate=rate,
        count=last - first,
        title=args.title or about["model"],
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
        print("no speed, position or map: the file has no GPS positions", file=sys.stderr)


if __name__ == "__main__":
    main()
