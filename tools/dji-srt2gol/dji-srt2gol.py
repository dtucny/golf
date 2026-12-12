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
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "common"))
import telemetry_overlay as overlay  # noqa: E402

ENTRY = re.compile(
    r"(\d\d):(\d\d):(\d\d),(\d\d\d) --> .*?\n"
    r"(?:<[^>]*>)?FrameCnt: (\d+), DiffTime: \d+ms\n"
    r"(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)[.,\d]*\n"
    r"(.*?)\n\n",
    re.S,
)
FIELD = re.compile(r"\[\s*([a-z_]+)\s*:\s*([^\]\s]+)(?:\s+([a-z_]+)\s*:\s*([^\]\s]+))?\s*\]")

__version__ = "0.2.0"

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
    return overlay.usual_rate((len(times) - 1) / (times[-1] - times[0]))


def camera(f):
    parts = []
    if "iso" in f:
        parts.append(f"ISO {f['iso']}")
    if "shutter" in f:
        parts.append(re.sub(r"\.0$", "", f["shutter"]) + " s")
    if "fnum" in f:
        parts.append(f"f/{overlay.num(float(f['fnum']))}")
    if "focal_len" in f:
        parts.append(f"{overlay.num(float(f['focal_len']))} mm")
    return "  ·  ".join(parts)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--version", action="version", version=f"dji-srt2gol {__version__}")
    ap.add_argument("srt", help="the .SRT file the drone wrote beside the clip")
    overlay.add_arguments(ap)
    ap.add_argument("--sensor-aspect", default="4:3", help="shape of the camera's sensor (default 4:3)")
    ap.add_argument("--video-aspect", default="16:9")
    ap.add_argument("--scale-bar", type=float, default=10, help="length of the picture's scale bar in metres")
    args = ap.parse_args()
    if not args.output:
        ap.error("-o/--output is required")

    text = open(args.srt, encoding="utf-8-sig").read()
    frames = parse(text)
    rate = frame_rate(text)
    fps = float(Fraction(rate))
    total = len(frames)

    # The path is recorded to about a metre, so smooth it over a second each
    # side before working out speed and course from it.
    east, north = overlay.metres([float(f["latitude"]) for f in frames], [float(f["longitude"]) for f in frames])
    half = round(fps)
    east, north = overlay.smooth(east, half), overlay.smooth(north, half)
    speed, course = overlay.motion(east, north, fps)
    altitude = [float(f["rel_alt"]) for f in frames]

    # Keep only the part asked for. Speed and course were worked out first,
    # so they are as good at the cut as in the middle.
    first, last = overlay.part(args, total, fps, "the flight data")
    frames, east, north = frames[first:last], east[first:last], north[first:last]
    speed, course, altitude = speed[first:last], course[first:last], altitude[first:last]
    count = last - first
    mean_altitude = sum(altitude) / count

    # A scale bar for the picture itself.
    scale = None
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
        metres = overlay.num(args.scale_bar)
        scale = (args.scale_bar / ground * 1920, f"≈ {metres} m", f"Scale bar: about {metres} metres at the surface")

    def degrees(key):
        return [f"{float(f[key]):.5f}°".replace("-", "−") for f in frames]

    overlay.write(
        args.output,
        generator=f"dji-srt2gol {__version__}",
        source="DJI flight data",
        rate=rate,
        count=count,
        title=args.title or "Drone flight",
        place=args.place,
        credit=args.credit,
        fonts=args.fonts,
        updates=args.updates,
        clock=[f["clock"] for f in frames],
        cells=[
            ("altitude", "ALTITUDE", [f"{a:.1f} m" for a in altitude], False),
            ("speed", "SPEED", [f"{s:.1f} m/s" for s in speed], True),
            ("course", "COURSE", [f"{round(c) % 360}°" for c in course], True),
        ],
        small=[("latitude", "LATITUDE", degrees("latitude")), ("longitude", "LONGITUDE", degrees("longitude"))],
        camera=[camera(f) for f in frames],
        track=(east, north, course),
        map_alt="Map of the flight path, north up",
        scale=scale,
    )
    overlay.report(args.output, rate, first, last, total, east, north)


if __name__ == "__main__":
    main()
