#!/usr/bin/env python3
"""Turns the telemetry a DJI drone records beside a video into a GOLF overlay.

    dji-srt2gol.py FLIGHT.SRT -o overlay.gol [--title ...] [--place ...] [--credit ...]
    dji-srt2gol.py FLIGHT.SRT -o part.gol --start 20s --duration 15s

With --start and --duration the overlay covers only that part of the flight,
and the script prints the ffmpeg command that cuts the same frames from the
video.

DJI drones write a .SRT file next to each clip with one entry per video
frame: the time, the camera's settings, and the drone's position and
altitude. This script draws them as an overlay:

  - readouts for altitude, speed, course, position, time and camera settings,
    each a timed <text> that lasts as long as its value does;
  - a north-up map of the flight path, with a marker that follows it;
  - a scale bar for the picture, worked out from the altitude and the lens.

The file has no speed or heading, so speed and course come from the
positions. Those are recorded to five decimal places of a degree (about a
metre), so the path is smoothed first; see smooth().

The scale bar assumes the camera points straight down at a flat surface and
that altitude is measured from that surface, which is roughly true for a
drone launched from a boat and looking at the sea.

Needs only the Python standard library.
"""

import argparse
import math
import re
import sys
from fractions import Fraction
from xml.sax.saxutils import escape, quoteattr

ENTRY = re.compile(
    r"(\d\d):(\d\d):(\d\d),(\d\d\d) --> .*?\n"
    r"(?:<[^>]*>)?FrameCnt: (\d+), DiffTime: \d+ms\n"
    r"(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)[.,\d]*\n"
    r"(.*?)\n\n",
    re.S,
)
FIELD = re.compile(r"\[\s*([a-z_]+)\s*:\s*([^\]\s]+)(?:\s+([a-z_]+)\s*:\s*([^\]\s]+))?\s*\]")

__version__ = "0.2.0"

EARTH = 6_371_000.0  # metres
FULL_FRAME_DIAGONAL = math.hypot(36, 24)  # what "35 mm equivalent" refers to


def parse(text):
    frames = []
    for m in ENTRY.finditer(text.replace("\r\n", "\n") + "\n\n"):
        fields = {}
        for f in FIELD.finditer(m[7]):
            fields[f[1]] = f[2]
            if f[3]:
                fields[f[3]] = f[4]
        frames.append({"clock": m[6], **fields})
    if not frames:
        sys.exit("no DJI telemetry entries found")
    return frames


def frame_rate(text):
    """The rate the entries were written at, as one of the usual rationals."""
    times = [
        int(h) * 3600 + int(m) * 60 + int(s) + int(ms) / 1000
        for h, m, s, ms in re.findall(r"(\d\d):(\d\d):(\d\d),(\d\d\d) -->", text)
    ]
    rate = (len(times) - 1) / (times[-1] - times[0])
    usual = ["24000/1001", "24", "25", "30000/1001", "30", "48", "50", "60000/1001", "60"]
    return min(usual, key=lambda r: abs(Fraction(r) - Fraction(rate)))


def smooth(values, half):
    """A centred moving average, applied twice (a triangular window).

    Near the ends the window shrinks to stay centred, so the path still
    starts and finishes where the recording does.
    """
    for _ in range(2):
        out = []
        for i in range(len(values)):
            n = min(half, i, len(values) - 1 - i)
            out.append(sum(values[i - n : i + n + 1]) / (2 * n + 1))
        values = out
    return values


def runs(values):
    """(first frame, frame after the last, value) for each stretch of equal values."""
    start = 0
    for i in range(1, len(values) + 1):
        if i == len(values) or values[i] != values[start]:
            yield start, i, values[start]
            start = i


def frame_count(value, fps):
    """A length of time as a whole number of frames: 12.5, 12.5s or 375f."""
    m = re.fullmatch(r"(\d+(?:\.\d+)?)(s|f)?", value.strip())
    if not m:
        sys.exit(f"cannot read '{value}' as a time: use seconds (12.5 or 12.5s) or frames (375f)")
    return int(m[1]) if m[2] == "f" and "." not in m[1] else round(float(m[1]) * fps)


def num(x):
    """A number as short as it can be written without losing a tenth of a unit."""
    return f"{x:.1f}".rstrip("0").rstrip(".").replace("-0", "0") if abs(x) >= 0.05 else "0"


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--version", action="version", version=f"dji-srt2gol {__version__}")
    ap.add_argument("srt", help="the .SRT file the drone wrote beside the clip")
    ap.add_argument("-o", "--output", required=True)
    ap.add_argument("--title", default="Drone flight")
    ap.add_argument("--place", default="")
    ap.add_argument("--credit", default="")
    ap.add_argument("--fonts", default="fonts", help="folder holding Inter-Regular.woff2 and Inter-Bold.woff2, relative to the output (default fonts)")
    ap.add_argument("--sensor-aspect", default="4:3", help="shape of the camera's sensor (default 4:3)")
    ap.add_argument("--video-aspect", default="16:9")
    ap.add_argument("--start", default="0", help="where the overlay starts in the clip: seconds (20 or 20s) or frames (600f)")
    ap.add_argument("--duration", help="how much of the clip to cover, in the same forms (default: to the end)")
    ap.add_argument(
        "--updates",
        type=float,
        help="how many times a second the readouts and the map marker change (default: whenever the data does)",
    )
    ap.add_argument("--scale-bar", type=float, default=10, help="length of the picture's scale bar in metres")
    args = ap.parse_args()

    text = open(args.srt, encoding="utf-8-sig").read()
    frames = parse(text)
    rate = frame_rate(text)
    fps = float(Fraction(rate))
    count = len(frames)

    # Positions in metres east and north of the first frame.
    lat0 = float(frames[0]["latitude"])
    lon0 = float(frames[0]["longitude"])
    east = [math.radians(float(f["longitude"]) - lon0) * EARTH * math.cos(math.radians(lat0)) for f in frames]
    north = [math.radians(float(f["latitude"]) - lat0) * EARTH for f in frames]
    half = round(fps)  # a second each side
    east, north = smooth(east, half), smooth(north, half)

    # Speed and course across a second, centred on each frame.
    span = max(1, round(fps / 2))
    speed, course = [], []
    for i in range(count):
        a, b = max(0, i - span), min(count - 1, i + span)
        de, dn = east[b] - east[a], north[b] - north[a]
        speed.append(math.hypot(de, dn) / ((b - a) / fps))
        course.append(math.degrees(math.atan2(de, dn)) % 360)
    # Course means nothing while hovering; hold the last one that did.
    for i in range(count):
        if speed[i] < 0.5:
            course[i] = course[i - 1] if i else next((c for c, s in zip(course, speed) if s >= 0.5), 0.0)

    altitude = [float(f["rel_alt"]) for f in frames]

    # Keep only the part asked for. Speed and course were worked out first,
    # so they are as good at the cut as in the middle.
    first = frame_count(args.start, fps)
    last = count if args.duration is None else first + frame_count(args.duration, fps)
    if first >= count or last <= first:
        sys.exit(f"nothing left: the flight data has {count} frames ({count / fps:.2f} s)")
    last = min(last, count)
    trimmed = (first, last) != (0, count)
    frames, east, north = frames[first:last], east[first:last], north[first:last]
    speed, course, altitude = speed[first:last], course[first:last], altitude[first:last]
    count = last - first
    mean_altitude = sum(altitude) / count

    out = []
    w = out.append

    def readout(x, y, values, style="value", align=None):
        """One <text> for each stretch of frames over which the value holds."""
        extra = f' align="{align}"' if align else ""
        for start, end, value in runs(values):
            w(f'      <text style="{style}" role="label" x="{x}" y="{y}"{extra} begin="{start}f" end="{end}f">{escape(value)}</text>')

    def held(values, every):
        """Values sampled every few frames, so a readout is steady enough to read."""
        return [values[i - i % every] for i in range(count)]

    # With --updates, everything changes on the same frames and holds in
    # between, so a player has nothing to redraw on the frames between.
    if args.updates is not None and args.updates <= 0:
        sys.exit("--updates must be more than 0")
    every = max(1, round(fps / args.updates)) if args.updates else 1
    half_second = max(1, round(fps / 2 / every)) * every

    w('<?xml version="1.0" encoding="UTF-8"?>')
    w(f"<!-- Telemetry overlay written by dji-srt2gol {__version__} from {count} frames of DJI flight data. -->")
    w('<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector"')
    w(f'      frameRate="{rate}" xml:lang="en" colourSpace="rec709">')
    w("  <head>")
    w(f"    <meta name=\"title\" content={quoteattr(args.title + ', telemetry overlay')}/>")
    w(f'    <meta name="generator" content="dji-srt2gol {__version__}"/>')
    if args.credit:
        w(f'    <meta name="rights" content={quoteattr(args.credit)}/>')
    w('    <canvas width="1920" height="1080" fit="contain"/>')
    w(f'    <font id="body" family="Inter" weight="400" src="{args.fonts}/Inter-Regular.woff2"/>')
    w(f'    <font id="body-bold" family="Inter" weight="700" src="{args.fonts}/Inter-Bold.woff2"/>')
    w('    <style id="title" font="body-bold" size="44" fill="#FFFFFF" filter="shadow(0, 2, 8, #000000AA)"/>')
    w('    <style id="place" font="body" size="26" fill="#E2E8F0" filter="shadow(0, 2, 6, #000000AA)"/>')
    w('    <style id="clock" font="body" size="24" fill="#E2E8F0" filter="shadow(0, 2, 6, #000000AA)"/>')
    w('    <style id="label" font="body-bold" size="16" fill="#7DD3FC"/>')
    w('    <style id="value" font="body-bold" size="38" fill="#FFFFFF"/>')
    w('    <style id="unit" font="body" size="22" fill="#CBD5E1"/>')
    w('    <style id="small" font="body" size="24" fill="#F1F5F9"/>')
    w('    <style id="map-text" font="body-bold" size="16" fill="#E2E8F0"/>')
    w('    <style id="scale-text" font="body-bold" size="20" fill="#FFFFFF" filter="shadow(0, 1, 4, #000000CC)"/>')
    w('    <style id="credit-text" font="body" size="18" fill="#FFFFFFE6" filter="shadow(0, 1, 3, #000000CC)"/>')
    w("    <defs>")
    w('      <svg id="panel" viewBox="0 0 640 214" width="640" height="214">')
    w('        <rect x="0" y="0" width="640" height="214" rx="12" fill="#0B1220B3"/>')
    w('        <path d="M24 82 H616 M24 150 H616" stroke="#FFFFFF26" stroke-width="1" fill="none"/>')
    w("      </svg>")
    w("    </defs>")
    w("    <strings xml:lang=\"en\">")
    for key, value in [
        ("title", args.title),
        ("place", args.place),
        ("altitude", "ALTITUDE"),
        ("speed", "SPEED"),
        ("course", "COURSE"),
        ("latitude", "LATITUDE"),
        ("longitude", "LONGITUDE"),
        ("camera", "CAMERA"),
        ("north", "N"),
        ("credit", args.credit),
    ]:
        if value:
            w(f'      <s key="{key}">{escape(value)}</s>')
    w("    </strings>")
    w("  </head>")
    w("  <body>")

    # Title, place and the recorder's clock.
    w('    <layer id="heading" z="10" begin="0s" anchor="title-safe:top-left">')
    w(f'      <text key="title" style="title" role="title" x="0" y="40">{escape(args.title)}</text>')
    y = 78
    if args.place:
        w(f'      <text key="place" style="place" role="title" x="0" y="{y}">{escape(args.place)}</text>')
        y += 34
    readout(0, y, held([f["clock"] for f in frames], every), style="clock")
    w("    </layer>")

    # The readouts.
    w('    <layer id="readouts" z="20" begin="0s" anchor="title-safe:bottom-left 0 -254">')
    w('      <use href="#panel" x="0" y="0"/>')
    for x, key in [(24, "altitude"), (224, "speed"), (424, "course")]:
        w(f'      <text key="{key}" style="label" role="label" x="{x}" y="30">{key.upper()}</text>')
    readout(24, 68, held([f"{a:.1f} m" for a in altitude], every))
    readout(224, 68, held([f"{s:.1f} m/s" for s in speed], half_second))
    readout(424, 68, held([f"{round(c) % 360}°" for c in course], half_second))
    for x, key in [(24, "latitude"), (324, "longitude")]:
        w(f'      <text key="{key}" style="label" role="label" x="{x}" y="106">{key.upper()}</text>')
    readout(24, 138, held([f"{float(f['latitude']):.5f}°".replace("-", "−") for f in frames], every), style="small")
    readout(324, 138, held([f"{float(f['longitude']):.5f}°".replace("-", "−") for f in frames], every), style="small")
    w('      <text key="camera" style="label" role="label" x="24" y="174">CAMERA</text>')

    def camera(f):
        parts = []
        if "iso" in f:
            parts.append(f"ISO {f['iso']}")
        if "shutter" in f:
            parts.append(re.sub(r"\.0$", "", f["shutter"]) + " s")
        if "fnum" in f:
            parts.append(f"f/{num(float(f['fnum']))}")
        if "focal_len" in f:
            parts.append(f"{num(float(f['focal_len']))} mm")
        return "  ·  ".join(parts)

    readout(24, 200, held([camera(f) for f in frames], every), style="small")
    w("    </layer>")

    # The map: north up, the path scaled to fit, a marker that follows it.
    box, pad = 214, 30
    reach = max(max(east) - min(east), max(north) - min(north), 1.0)
    scale = (box - 2 * pad) / reach
    cx, cy = (max(east) + min(east)) / 2, (max(north) + min(north)) / 2

    def on_map(e, n):
        return box / 2 + (e - cx) * scale, box / 2 - (n - cy) * scale

    step = max(1, round(fps / 3))
    marks = sorted(set(range(0, count, step)) | {count - 1})
    # The marker glides between points a third of a second apart, or with
    # --updates jumps from one update to the next and holds.
    stops = marks if every == 1 else list(range(0, count, every))
    hold = "" if every == 1 else ' ease="step-end"'
    path = " ".join(f"{x:.1f},{y:.1f}" for x, y in (on_map(east[i], north[i]) for i in marks))
    # A round length for the map's own scale bar, about a third of the box.
    metres = min((1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000), key=lambda m: abs(m * scale - box / 3))
    sx, sy = on_map(east[0], north[0])
    w(f'    <layer id="map" z="20" begin="0s" anchor="title-safe:bottom-right {-box} -254">')
    w(f'      <svg x="0" y="0" width="{box}" height="{box}" viewBox="0 0 {box} {box}"')
    w('           alt="Map of the flight path, north up">')
    w(f'        <rect x="0" y="0" width="{box}" height="{box}" rx="12" fill="#0B1220B3"/>')
    w(f'        <polyline points="{path}" fill="none" stroke="#7DD3FC" stroke-width="3"')
    w('                  stroke-linecap="round" stroke-linejoin="round"/>')
    w(f'        <circle cx="{sx:.1f}" cy="{sy:.1f}" r="4" fill="#0B1220" stroke="#7DD3FC" stroke-width="2"/>')
    w(f'        <path d="M{box - 24} 34 V14 M{box - 30} 21 L{box - 24} 13 L{box - 18} 21" stroke="#E2E8F0"')
    w('              stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>')
    w(f'        <path d="M14 {box - 16} v6 h{metres * scale:.1f} v-6" stroke="#E2E8F0" stroke-width="2" fill="none"/>')
    w("      </svg>")
    w(f'      <text key="north" style="map-text" role="label" x="{box - 24}" y="52" align="centre">N</text>')
    w(f'      <text style="map-text" role="label" x="{14 + metres * scale + 8:.0f}" y="{box - 8}">{metres} m</text>')
    w('      <group id="marker">')
    w('        <keyframes attr="transform">')
    turned = 0.0
    for j, i in enumerate(stops):
        if j:
            # Take the short way round, so 350° to 10° is a turn of 20°.
            turned += (course[i] - course[stops[j - 1]] + 180) % 360 - 180
        else:
            turned = course[i]
        x, y = on_map(east[i], north[i])
        w(f'          <k t="{i}f" value="translate({x:.1f}, {y:.1f}) rotate({turned:.1f})"{hold}/>')
    w("        </keyframes>")
    w('        <svg x="-12" y="-12" width="24" height="24" viewBox="-12 -12 24 24" alt="The drone">')
    w('          <path d="M0 -10 L7.5 8 L0 4 L-7.5 8 Z" fill="#FFFFFF" stroke="#0B1220" stroke-width="1.5"')
    w('                stroke-linejoin="round"/>')
    w("        </svg>")
    w("      </group>")
    w("    </layer>")

    # A scale bar for the picture itself.
    focal = float(frames[0].get("focal_len", 0))
    if focal > 0 and mean_altitude > 1:
        sw, sh = (float(v) for v in args.sensor_aspect.split(":"))
        vw, vh = (float(v) for v in args.video_aspect.split(":"))
        # The equivalent focal length is defined on the sensor's diagonal;
        # video uses the sensor's full width, or its full height if narrower.
        diagonal = math.hypot(sw, sh)
        across = sw if vw / vh >= sw / sh else sh * vw / vh
        half_width = (FULL_FRAME_DIAGONAL / 2 / focal) * across / diagonal
        ground = 2 * mean_altitude * half_width  # metres across the picture
        bar = args.scale_bar / ground * 1920
        w('    <layer id="scale" z="20" begin="0s" anchor="title-safe:bottom 0 -62">')
        w(f'      <svg x="{-bar / 2:.1f}" y="-12" width="{bar:.1f}" height="14" viewBox="0 0 {bar:.1f} 14"')
        w(f'           alt="Scale bar: about {num(args.scale_bar)} metres at the surface">')
        w(f'        <path d="M1.5 0 V12.5 H{bar - 1.5:.1f} V0" stroke="#000000" stroke-opacity="0.55" stroke-width="5"')
        w('              fill="none" stroke-linejoin="round"/>')
        w(f'        <path d="M1.5 0 V12.5 H{bar - 1.5:.1f} V0" stroke="#FFFFFF" stroke-width="2.5" fill="none"')
        w('              stroke-linejoin="round"/>')
        w("      </svg>")
        w(f'      <text style="scale-text" role="label" x="0" y="-22" align="centre">≈ {num(args.scale_bar)} m</text>')
        w("    </layer>")

    if args.credit:
        w('    <layer id="credit" z="40" begin="0s" anchor="title-safe:bottom-left">')
        w(f'      <text key="credit" style="credit-text" role="credit" x="0" y="0">{escape(args.credit)}</text>')
        w("    </layer>")
    w("  </body>")
    w("</golf>")

    with open(args.output, "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")
    travelled = sum(math.hypot(east[i] - east[i - 1], north[i] - north[i - 1]) for i in range(1, count))
    print(
        f"{args.output}: {count} frames at {rate} fps, {travelled:.0f} m flown, "
        f"mean {travelled / ((count - 1) / fps):.1f} m/s",
        file=sys.stderr,
    )
    if trimmed:
        # Seconds as an exact fraction of the frame rate, so the cut lands on the frame.
        at = float(Fraction(first) / Fraction(rate))
        print(
            f"it covers frames {first} to {last - 1} of the clip; cut the same frames from the video with:\n"
            f"  ffmpeg -ss {at:.4f} -i CLIP.MP4 -frames:v {count} -map 0:v:0 -map 0:a? -c:v libx264 -crf 14 -c:a aac PART.mp4",
            file=sys.stderr,
        )


if __name__ == "__main__":
    main()
