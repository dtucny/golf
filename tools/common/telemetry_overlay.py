"""What the telemetry converters share: the arithmetic on a recorded path and
the drawing of the overlay.

A converter reads its own format into one value per video frame for each
thing it wants shown, then calls write(). Needs only the standard library.
"""

import math
import re
import sys
from fractions import Fraction
from xml.sax.saxutils import escape, quoteattr

EARTH = 6_371_000.0  # metres
USUAL_RATES = ["24000/1001", "24", "25", "30000/1001", "30", "48", "50", "60000/1001", "60", "100", "120000/1001", "120", "240000/1001", "240"]


def usual_rate(rate):
    """A measured frame rate as the usual rational nearest to it."""
    return min(USUAL_RATES, key=lambda r: abs(Fraction(r) - Fraction(rate)))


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


def metres(latitude, longitude):
    """Positions in metres east and north of the first one."""
    lat0, lon0 = latitude[0], longitude[0]
    east = [math.radians(lon - lon0) * EARTH * math.cos(math.radians(lat0)) for lon in longitude]
    north = [math.radians(lat - lat0) * EARTH for lat in latitude]
    return east, north


def motion(east, north, fps):
    """Speed (m/s) and course (degrees from north) across a second, centred on each frame."""
    count = len(east)
    span = max(1, round(fps / 2))
    speed, course = [], []
    for i in range(count):
        a, b = max(0, i - span), min(count - 1, i + span)
        de, dn = east[b] - east[a], north[b] - north[a]
        speed.append(math.hypot(de, dn) / ((b - a) / fps) if b > a else 0.0)
        course.append(math.degrees(math.atan2(de, dn)) % 360)
    # Course means nothing while standing still; hold the last one that did.
    for i in range(count):
        if speed[i] < 0.5:
            course[i] = course[i - 1] if i else next((c for c, s in zip(course, speed) if s >= 0.5), 0.0)
    return speed, course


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


def part(args, count, fps, what):
    """The frames --start and --duration ask for: (first, frame after the last)."""
    first = frame_count(args.start, fps)
    last = count if args.duration is None else first + frame_count(args.duration, fps)
    if first >= count or last <= first:
        sys.exit(f"nothing left: {what} has {count} frames ({count / fps:.2f} s)")
    return first, min(last, count)


def add_arguments(ap):
    """The options every converter takes."""
    ap.add_argument("-o", "--output", help="where to write the overlay")
    ap.add_argument("--title", default=None)
    ap.add_argument("--place", default="")
    ap.add_argument("--credit", default="")
    ap.add_argument("--fonts", default="fonts", help="folder holding Inter-Regular.woff2 and Inter-Bold.woff2, relative to the output (default fonts)")
    ap.add_argument("--start", default="0", help="where the overlay starts in the clip: seconds (20 or 20s) or frames (600f)")
    ap.add_argument("--duration", help="how much of the clip to cover, in the same forms (default: to the end)")
    ap.add_argument(
        "--updates",
        type=float,
        help="how many times a second the readouts and the map marker change (default: whenever the data does)",
    )


def report(output, rate, first, last, total, east=None, north=None):
    """Says what was written and, for part of a clip, how to cut the video to match."""
    count = last - first
    fps = float(Fraction(rate))
    line = f"{output}: {count} frames at {rate} fps"
    if east:
        travelled = sum(math.hypot(east[i] - east[i - 1], north[i] - north[i - 1]) for i in range(1, count))
        line += f", {travelled:.0f} m travelled, mean {travelled / max((count - 1) / fps, 1 / fps):.1f} m/s"
    print(line, file=sys.stderr)
    if (first, last) != (0, total):
        # Seconds as an exact fraction of the frame rate, so the cut lands on the frame.
        at = float(Fraction(first) / Fraction(rate))
        print(
            f"it covers frames {first} to {last - 1} of the clip; cut the same frames from the video with:\n"
            f"  ffmpeg -ss {at:.4f} -i CLIP.MP4 -frames:v {count} -map 0:v:0 -map 0:a? -c:v libx264 -crf 14 -c:a aac PART.mp4",
            file=sys.stderr,
        )


def write(
    output,
    *,
    generator,
    source,
    rate,
    count,
    title,
    place="",
    credit="",
    fonts="fonts",
    updates=None,
    clock=None,
    cells=(),
    small=(),
    camera=None,
    track=None,
    marker="The drone",
    map_alt="Map of the path, north up",
    scale=None,
):
    """Writes the overlay.

    Every list holds one value per video frame.

    clock    the recorder's clock, as text
    cells    up to three large readouts: (key, LABEL, texts, slow). A slow
             readout changes at most twice a second, to stay readable.
    small    up to two smaller readouts under them: (key, LABEL, texts)
    camera   the camera's settings, as text
    track    (east, north, course): metres from the start and degrees from
             north, for the map
    marker   what the map's marker stands for, for its alt text
    map_alt  alt text for the map
    scale    (length in canvas units, label, alt text) for a scale bar on
             the picture
    """
    fps = float(Fraction(rate))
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

    # With updates, everything changes on the same frames and holds in
    # between, so a player has nothing to redraw on the frames between.
    if updates is not None and updates <= 0:
        sys.exit("--updates must be more than 0")
    every = max(1, round(fps / updates)) if updates else 1
    half_second = max(1, round(fps / 2 / every)) * every

    # The panel's rows, top to bottom: (height, baseline of its labels, baseline of its values).
    rows = []
    if cells:
        rows.append(("cells", 82, 30, 68))
    if small:
        rows.append(("small", 68, 24, 56))
    if camera:
        rows.append(("camera", 64, 24, 50))
    tops, height = {}, 0
    for name, tall, _, _ in rows:
        tops[name] = height
        height += tall
    rules = " ".join(f"M24 {tops[name]} H616" for name, *_ in rows[1:])

    w('<?xml version="1.0" encoding="UTF-8"?>')
    w(f"<!-- Telemetry overlay written by {generator} from {count} frames of {source}. -->")
    w('<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector"')
    w(f'      frameRate="{rate}" xml:lang="en" colourSpace="rec709">')
    w("  <head>")
    w(f"    <meta name=\"title\" content={quoteattr(title + ', telemetry overlay')}/>")
    w(f'    <meta name="generator" content="{generator}"/>')
    if credit:
        w(f'    <meta name="rights" content={quoteattr(credit)}/>')
    w('    <canvas width="1920" height="1080" fit="contain"/>')
    w(f'    <font id="body" family="Inter" weight="400" src="{fonts}/Inter-Regular.woff2"/>')
    w(f'    <font id="body-bold" family="Inter" weight="700" src="{fonts}/Inter-Bold.woff2"/>')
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
    if rows:
        w("    <defs>")
        w(f'      <svg id="panel" viewBox="0 0 640 {height}" width="640" height="{height}">')
        w(f'        <rect x="0" y="0" width="640" height="{height}" rx="12" fill="#0B1220B3"/>')
        if rules:
            w(f'        <path d="{rules}" stroke="#FFFFFF26" stroke-width="1" fill="none"/>')
        w("      </svg>")
        w("    </defs>")
    w("    <strings xml:lang=\"en\">")
    strings = [("title", title), ("place", place)]
    strings += [(key, label) for key, label, *_ in cells]
    strings += [(key, label) for key, label, _ in small]
    if camera:
        strings.append(("camera", "CAMERA"))
    if track:
        strings.append(("north", "N"))
    strings.append(("credit", credit))
    for key, value in strings:
        if value:
            w(f'      <s key="{key}">{escape(value)}</s>')
    w("    </strings>")
    w("  </head>")
    w("  <body>")

    # Title, place and the recorder's clock.
    w('    <layer id="heading" z="10" begin="0s" anchor="title-safe:top-left">')
    w(f'      <text key="title" style="title" role="title" x="0" y="40">{escape(title)}</text>')
    y = 78
    if place:
        w(f'      <text key="place" style="place" role="title" x="0" y="{y}">{escape(place)}</text>')
        y += 34
    if clock:
        readout(0, y, held(clock, every), style="clock")
    w("    </layer>")

    # The readouts.
    if rows:
        w(f'    <layer id="readouts" z="20" begin="0s" anchor="title-safe:bottom-left 0 {-height - 40}">')
        w('      <use href="#panel" x="0" y="0"/>')
        if cells:
            for x, (key, label, *_) in zip((24, 224, 424), cells):
                w(f'      <text key="{key}" style="label" role="label" x="{x}" y="30">{escape(label)}</text>')
            for x, (_, _, values, slow) in zip((24, 224, 424), cells):
                readout(x, 68, held(values, half_second if slow else every))
        if small:
            top = tops["small"]
            for x, (key, label, _) in zip((24, 324), small):
                w(f'      <text key="{key}" style="label" role="label" x="{x}" y="{top + 24}">{escape(label)}</text>')
            for x, (_, _, values) in zip((24, 324), small):
                readout(x, top + 56, held(values, every), style="small")
        if camera:
            top = tops["camera"]
            w(f'      <text key="camera" style="label" role="label" x="24" y="{top + 24}">CAMERA</text>')
            readout(24, top + 50, held(camera, every), style="small")
        w("    </layer>")

    # The map: north up, the path scaled to fit, a marker that follows it.
    if track:
        east, north, course = track
        box, pad = 214, 30
        reach = max(max(east) - min(east), max(north) - min(north), 1.0)
        zoom = (box - 2 * pad) / reach
        cx, cy = (max(east) + min(east)) / 2, (max(north) + min(north)) / 2

        def on_map(e, n):
            return box / 2 + (e - cx) * zoom, box / 2 - (n - cy) * zoom

        step = max(1, round(fps / 3))
        marks = sorted(set(range(0, count, step)) | {count - 1})
        # The marker glides between points a third of a second apart, or with
        # updates jumps from one update to the next and holds.
        stops = marks if every == 1 else list(range(0, count, every))
        hold = "" if every == 1 else ' ease="step-end"'
        path = " ".join(f"{x:.1f},{y:.1f}" for x, y in (on_map(east[i], north[i]) for i in marks))
        # A round length for the map's own scale bar, about a third of the box.
        length = min((1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000, 50000), key=lambda m: abs(m * zoom - box / 3))
        length_text = f"{length} m" if length < 1000 else f"{length // 1000} km"
        sx, sy = on_map(east[0], north[0])
        w(f'    <layer id="map" z="20" begin="0s" anchor="title-safe:bottom-right {-box} -254">')
        w(f'      <svg x="0" y="0" width="{box}" height="{box}" viewBox="0 0 {box} {box}"')
        w(f'           alt="{escape(map_alt)}">')
        w(f'        <rect x="0" y="0" width="{box}" height="{box}" rx="12" fill="#0B1220B3"/>')
        w(f'        <polyline points="{path}" fill="none" stroke="#7DD3FC" stroke-width="3"')
        w('                  stroke-linecap="round" stroke-linejoin="round"/>')
        w(f'        <circle cx="{sx:.1f}" cy="{sy:.1f}" r="4" fill="#0B1220" stroke="#7DD3FC" stroke-width="2"/>')
        w(f'        <path d="M{box - 24} 34 V14 M{box - 30} 21 L{box - 24} 13 L{box - 18} 21" stroke="#E2E8F0"')
        w('              stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>')
        w(f'        <path d="M14 {box - 16} v6 h{length * zoom:.1f} v-6" stroke="#E2E8F0" stroke-width="2" fill="none"/>')
        w("      </svg>")
        w(f'      <text key="north" style="map-text" role="label" x="{box - 24}" y="52" align="centre">N</text>')
        w(f'      <text style="map-text" role="label" x="{14 + length * zoom + 8:.0f}" y="{box - 8}">{length_text}</text>')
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
        w(f'        <svg x="-12" y="-12" width="24" height="24" viewBox="-12 -12 24 24" alt="{escape(marker)}">')
        w('          <path d="M0 -10 L7.5 8 L0 4 L-7.5 8 Z" fill="#FFFFFF" stroke="#0B1220" stroke-width="1.5"')
        w('                stroke-linejoin="round"/>')
        w("        </svg>")
        w("      </group>")
        w("    </layer>")

    # A scale bar for the picture itself.
    if scale:
        bar, label, alt = scale
        w('    <layer id="scale" z="20" begin="0s" anchor="title-safe:bottom 0 -62">')
        w(f'      <svg x="{-bar / 2:.1f}" y="-12" width="{bar:.1f}" height="14" viewBox="0 0 {bar:.1f} 14"')
        w(f'           alt="{escape(alt)}">')
        w(f'        <path d="M1.5 0 V12.5 H{bar - 1.5:.1f} V0" stroke="#000000" stroke-opacity="0.55" stroke-width="5"')
        w('              fill="none" stroke-linejoin="round"/>')
        w(f'        <path d="M1.5 0 V12.5 H{bar - 1.5:.1f} V0" stroke="#FFFFFF" stroke-width="2.5" fill="none"')
        w('              stroke-linejoin="round"/>')
        w("      </svg>")
        w(f'      <text style="scale-text" role="label" x="0" y="-22" align="centre">{escape(label)}</text>')
        w("    </layer>")

    if credit:
        w('    <layer id="credit" z="40" begin="0s" anchor="title-safe:bottom-left">')
        w(f'      <text key="credit" style="credit-text" role="credit" x="0" y="0">{escape(credit)}</text>')
        w("    </layer>")
    w("  </body>")
    w("</golf>")

    with open(output, "w", encoding="utf-8") as f:
        f.write("\n".join(out) + "\n")
