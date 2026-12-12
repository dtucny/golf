"""Export GOLF: writes the current DaVinci Resolve timeline's overlays as GOLF.

Run it from Workspace > Scripts > Export GOLF, with a timeline open. It asks
where to save, then writes:

  - the subtitle tracks as one GOLF document, a language to a track;
  - each GOLF title on the timeline (a title made by golf2ograf) as the
    document it holds, retimed to where the title sits.

Times are counted from the start of the timeline, so the files fit a render
of the whole timeline.

What the scripting interface does not show is not exported: the subtitle
track's style, and titles that are not GOLF titles. See the README.

Needs only what Resolve brings: its own Python, or any Python 3.6 or later.
"""

import base64
import json
import math
import os
import re
import struct
import sys
from fractions import Fraction
from xml.sax.saxutils import escape, quoteattr

__version__ = "0.1.0"

# Subtitles are drawn in the first of these families found on this computer.
# GOLF has no system fonts: the font file is copied beside the document.
FONTS = ["Open Sans", "Segoe UI", "Arial", "Helvetica Neue", "Helvetica", "Noto Sans", "DejaVu Sans", "Liberation Sans"]

NTSC = {"23.976": (24000, 1001), "23.98": (24000, 1001), "29.97": (30000, 1001), "47.952": (48000, 1001),
        "59.94": (60000, 1001), "119.88": (120000, 1001)}


class Problem(Exception):
    """Something to tell the editor, in place of an export."""


# Times.


def frame_rate(value):
    """A timeline's frame rate as a fraction: 29.97 is 30000/1001."""
    text = str(value).strip()
    if text in NTSC:
        return Fraction(*NTSC[text])
    rate = Fraction(text).limit_denominator(1000)
    nominal = round(rate * Fraction(1001, 1000))
    if rate.denominator != 1 and abs(rate - Fraction(nominal * 1000, 1001)) < Fraction(1, 100):
        return Fraction(nominal * 1000, 1001)
    return rate


def rate_text(rate):
    return str(rate.numerator) if rate.denominator == 1 else "%d/%d" % (rate.numerator, rate.denominator)


def parse_time(text, rate):
    """A GOLF time value in seconds, or None."""
    text = text.strip()
    try:
        if text.endswith("s"):
            return Fraction(text[:-1])
        if text.endswith("f"):
            return Fraction(text[:-1]) / rate
        match = re.fullmatch(r"(\d+):(\d\d):(\d\d)([:;])(\d+)", text)
        if match:
            h, m, s, f = (int(match.group(i)) for i in (1, 2, 3, 5))
            nominal = math.ceil(rate)
            frames = ((h * 60 + m) * 60 + s) * nominal + f
            if match.group(4) == ";":
                minutes = h * 60 + m
                frames -= round(nominal / 15) * (minutes - minutes // 10)
            return Fraction(frames) / rate
    except (ValueError, ZeroDivisionError):
        pass
    return None


def time_text(seconds):
    seconds = Fraction(seconds)
    if seconds.denominator == 1:
        return "%ds" % seconds.numerator
    return "%d/%ds" % (seconds.numerator, seconds.denominator)


# Fonts.


def font_folders():
    home = os.path.expanduser("~")
    if sys.platform.startswith("win"):
        return [
            os.path.join(os.environ.get("WINDIR", r"C:\Windows"), "Fonts"),
            os.path.join(os.environ.get("LOCALAPPDATA", ""), "Microsoft", "Windows", "Fonts"),
        ]
    if sys.platform == "darwin":
        return ["/System/Library/Fonts", "/Library/Fonts", os.path.join(home, "Library", "Fonts")]
    return ["/usr/share/fonts", "/usr/local/share/fonts", os.path.join(home, ".fonts"), os.path.join(home, ".local/share/fonts")]


def font_names(path):
    """(family, style) from a font file's name table, or None."""
    try:
        with open(path, "rb") as file:
            head = file.read(12)
            if head[:4] not in (b"\x00\x01\x00\x00", b"OTTO", b"true"):
                return None  # collections and other kinds are left alone
            tables = file.read(16 * struct.unpack(">H", head[4:6])[0])
            for at in range(0, len(tables), 16):
                if tables[at : at + 4] == b"name":
                    offset, length = struct.unpack(">II", tables[at + 8 : at + 16])
                    file.seek(offset)
                    data = file.read(length)
                    break
            else:
                return None
        count, strings = struct.unpack(">HH", data[2:6])
        names = {}
        for i in range(count):
            platform, _, language, name, length, offset = struct.unpack(">6H", data[6 + 12 * i : 18 + 12 * i])
            if name not in (1, 2, 16, 17):
                continue
            raw = data[strings + offset : strings + offset + length]
            if platform in (0, 3):
                text, rank = raw.decode("utf-16-be", "replace"), (2 if language == 0x409 else 1)
            else:
                text, rank = raw.decode("mac_roman", "replace"), 0
            if rank >= names.get(name, ("", -1))[1]:
                names[name] = (text, rank)
        family = (names.get(16) or names.get(1) or ("",))[0]
        style = (names.get(17) or names.get(2) or ("Regular",))[0]
        return (family, style) if family else None
    except (OSError, struct.error, IndexError):
        return None


def find_font(families):
    """(family, path) of the regular face of the first family this computer has."""
    wanted = {family.lower(): order for order, family in enumerate(families)}
    best = None
    for folder in font_folders():
        for parent, _, files in os.walk(folder):
            for name in files:
                if not name.lower().endswith((".ttf", ".otf")):
                    continue
                path = os.path.join(parent, name)
                names = font_names(path)
                if not names or names[0].lower() not in wanted or names[1].lower() not in ("regular", "normal", "book", "roman"):
                    continue
                order = wanted[names[0].lower()]
                if best is None or order < best[0]:
                    best = (order, names[0], path)
    if best is None:
        raise Problem("None of these fonts is on this computer: %s. Add one you have to FONTS at the top of the script." % ", ".join(families))
    return best[1], best[2]


# Subtitles.


def language_tag(name, index):
    """A track's name as a language tag, if it is one; else a private tag."""
    name = name.strip()
    if re.fullmatch(r"[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8})*", name):
        return name
    return "x-track%d" % index


def cue_lines(text):
    """A cue's lines, without the styling tags a subtitle can carry."""
    text = re.sub(r"</?(?:b|i|u|font)\b[^>]*>", "", text, flags=re.I)
    lines = [" ".join(line.split()) for line in re.split(r"\r\n|\r|\n|\u2028", text)]
    return [line for line in lines if line]


def subtitle_document(timeline, font_family, font_src):
    """The subtitle tracks as a GOLF document. Each track is a language.

    A cue is one <text> a line. With more than one track every cue has a
    string in every language, empty in all but its own, so a player shows
    one track at a time.
    """
    width, height = timeline["width"], timeline["height"]
    tracks = timeline["subtitles"]
    several = len(tracks) > 1
    size = round(height * 0.05, 2)
    step = round(size * 1.25, 2)
    bottom = round(height * 0.91, 2)
    out = ['<?xml version="1.0" encoding="UTF-8"?>']
    out.append("<!-- Subtitles of the timeline %s, written by Export GOLF %s for DaVinci Resolve. -->" % (escape(timeline["name"]).replace("--", "- -"), __version__))
    out.append('<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector"')
    out.append('      frameRate="%s" xml:lang=%s>' % (rate_text(timeline["rate"]), quoteattr(tracks[0]["language"])))
    out.append("  <head>")
    out.append("    <meta name=\"title\" content=%s/>" % quoteattr(timeline["name"] + ", subtitles"))
    out.append('    <meta name="generator" content="Export GOLF %s"/>' % __version__)
    out.append('    <canvas width="%d" height="%d" fit="contain"/>' % (width, height))
    out.append("    <font id=\"caption-font\" family=%s weight=\"400\" src=%s/>" % (quoteattr(font_family), quoteattr(font_src)))
    out.append('    <style id="caption" font="caption-font" size="%g" fill="#FFFFFF" filter="shadow(0, %g, %g, #000000E0)"/>' % (size, round(size * 0.04, 2), round(size * 0.12, 2)))
    body = []
    tables = [[] for _ in tracks]
    count = 0
    for number, track in enumerate(tracks):
        for start, end, text in track["cues"]:
            lines = cue_lines(text)
            for row, line in enumerate(lines):
                count += 1
                y = bottom - (len(lines) - 1 - row) * step
                place = 'role="caption" style="caption" x="%g" y="%g" width="%g" align="centre" fit="shrink" begin="%df" end="%df"' % (
                    width / 2, y, round(width * 0.9, 2), start, end)
                if several:
                    key = "c%d" % count
                    for other, table in enumerate(tables):
                        table.append('      <s key="%s">%s</s>' % (key, escape(line) if other == number else ""))
                    body.append('      <text key="%s" %s/>' % (key, place))
                else:
                    body.append("      <text %s>%s</text>" % (place, escape(line)))
    if several:
        for track, table in zip(tracks, tables):
            out.append("    <strings xml:lang=%s>" % quoteattr(track["language"]))
            out.extend(table)
            out.append("    </strings>")
    out.append("  </head>")
    out.append("  <body>")
    out.append('    <layer id="subtitles" z="1000" begin="0f">')
    out.extend(body)
    out.append("    </layer>")
    out.append("  </body>")
    out.append("</golf>")
    return "\n".join(out) + "\n"


# GOLF titles.

ATTRIBUTE = re.compile(r"""([A-Za-z_][\w:.-]*)\s*=\s*("[^"]*"|'[^']*')""")
ROOT = re.compile(r"<golf\b[^>]*>")
LAYER = re.compile(r"<layer\b[^>]*?/>|<layer\b[^>]*>.*?</layer\s*>", re.S)


def attributes(tag):
    return {name: value[1:-1] for name, value in ATTRIBUTE.findall(tag)}


def with_attribute(tag, name, value):
    """A start tag with one attribute set, or removed when value is None."""
    pattern = re.compile(r"\s+%s\s*=\s*(\"[^\"]*\"|'[^']*')" % re.escape(name))
    tag = pattern.sub("", tag)
    if value is None:
        return tag
    end = len(tag) - (2 if tag.endswith("/>") else 1)
    return "%s %s=%s%s" % (tag[:end].rstrip(), name, quoteattr(value), tag[end:])


def hold_until(layer, wait, opacity):
    """Keyframes that keep a layer invisible for its first `wait` seconds.

    Empty when the layer cannot take them: it has no content, or its
    opacity is animated already.
    """
    if layer.rstrip().endswith("/>") and "</layer" not in layer:
        return ""
    try:
        from xml.etree import ElementTree

        children = list(ElementTree.fromstring(layer))
    except Exception:  # noqa: BLE001 - a fragment this cannot read is left as it is
        return ""
    for child in children:
        if child.tag.split("}")[-1] in ("animate", "keyframes") and child.get("attr") == "opacity":
            return ""
    indent = re.search(r">(\s*)<", layer)
    return '%s<keyframes attr="opacity"><k t="0s" value="0" ease="step-end"/><k t="%s" value=%s/></keyframes>' % (
        indent.group(1) if indent else "", time_text(wait), quoteattr(opacity))


def retime(document, at_start, start, end):
    """A document moved to where its title sits on the timeline.

    at_start is the time the document was made to show (against the video
    it was made for) at the first frame of the title; start and end are the
    title's place on the timeline, in seconds. Returns the new text and a
    list of things the editor should know.
    """
    notes = []
    root = ROOT.search(document)
    if not root:
        raise Problem("The title's document has no <golf> element.")
    root_attributes = attributes(root.group(0))
    rate = Fraction(root_attributes.get("frameRate", "30"))
    offset = parse_time(root_attributes.get("timeOffset", "0s"), rate) or Fraction(0)
    # Document time is media time plus `ahead`. timeOffset can only be
    # positive, so a title that sits later on the timeline than its
    # document's start moves its layers instead.
    ahead = at_start + offset - start
    moved = -ahead if ahead < 0 else Fraction(0)
    kept = ahead if ahead > 0 else Fraction(0)
    early = False
    gone = set()  # ids inside layers that were dropped

    def layer(match):
        nonlocal early
        text = match.group(0)
        tag_end = text.index(">") + 1
        tag = text[:tag_end]
        own = attributes(tag)
        begin = parse_time(own.get("begin", "0s"), rate) or Fraction(0)
        finish = None
        if "end" in own:
            finish = parse_time(own["end"], rate)
        elif "dur" in own:
            length = parse_time(own["dur"], rate)
            finish = begin + length if length is not None else None
        # In the timeline's time.
        shown = begin - ahead
        hidden = finish - ahead if finish is not None else None
        if shown >= end or (hidden is not None and hidden <= start):
            gone.update(re.findall(r"""\bid\s*=\s*["']([^"']*)["']""", text))
            return ""  # never seen while the title is there
        hold = ""
        if max(shown, 0) < start:
            # Already showing when the title starts. The layer keeps its
            # own start, so that what is inside it stays in step, and is
            # held invisible until the title's first frame.
            hold = hold_until(text, start - shown, own.get("opacity", "1"))
            if not hold:
                early = True
        if moved:
            tag = with_attribute(tag, "begin", time_text(begin + moved))
        if moved or hidden is None or hidden > end:
            last = min(hidden, end) if hidden is not None else end
            tag = with_attribute(with_attribute(tag, "dur", None), "end", time_text(last + ahead + moved))
        return tag + hold + text[tag_end:]

    document = LAYER.sub(layer, document)
    # Overrides that named something in a dropped layer have nothing to set.
    document = re.sub(
        r"""[ \t]*<set\b[^>]*?\bref\s*=\s*["']([^"']*)["'][^>]*/>\n?""",
        lambda match: "" if match.group(1) in gone else match.group(0),
        document,
    )
    new_root = with_attribute(root.group(0), "timeOffset", time_text(kept) if kept else None)
    document = document.replace(root.group(0), new_root, 1)
    if early:
        notes.append("a layer whose opacity is animated was already showing when the title starts, and appears before the title does")
    return document, notes


def embedded(script):
    """The document and files inside a template made by golf2ograf, or None."""
    marker = "const EMBEDDED = "
    try:
        with open(script, encoding="utf-8") as file:
            for line in file:
                if line.startswith(marker):
                    data = json.loads(line[len(marker) :].strip().rstrip(";"))
                    return data if isinstance(data, dict) and "document" in data else None
    except (OSError, ValueError):
        pass
    return None


def title_source(title):
    """(document text, {name: bytes}) for a GOLF title."""
    picked = str(title["properties"].get("file") or "").strip()
    if picked:
        try:
            with open(picked, encoding="utf-8") as file:
                document = file.read()
        except (OSError, UnicodeDecodeError) as error:
            raise Problem("%s: %s" % (picked, error))
        files = {}
        for name in set(re.findall(r'<(?:font|image)\b[^>]*?\ssrc="([^"]*)"', document)):
            path = os.path.join(os.path.dirname(picked), name.replace("&amp;", "&"))
            try:
                with open(path, "rb") as file:
                    files[name] = file.read()
            except OSError as error:
                raise Problem("%s: %s" % (path, error))
        return document, files
    data = title["embedded"]
    if not data.get("document"):
        raise Problem("the title has no document: choose a GOLF file in its inspector")
    return data["document"], {name: base64.b64decode(text) for name, text in data.get("files", {}).items()}


def gather(document, files, folder_name, taken):
    """Points the document's fonts and images at copies in one folder.

    Returns the new text and {file name in the folder: bytes}. A document
    can name files outside its own folder (../fonts/x.woff2); the copies
    all sit side by side.
    """
    copies = {}
    for name, data in sorted(files.items()):
        base = os.path.basename(name.replace("\\", "/")) or "file"
        stem, extension = os.path.splitext(base)
        unique, n = base, 1
        while unique.lower() in taken and taken[unique.lower()] != data:
            n += 1
            unique = "%s-%d%s" % (stem, n, extension)
        taken[unique.lower()] = data
        copies[unique] = data
        document = document.replace('src="%s"' % name, 'src="%s/%s"' % (folder_name, unique))
    return document, copies


# Reading the timeline.


def tool_value(tool, name, time=0):
    try:
        return tool.GetInput(name, time)
    except Exception:  # noqa: BLE001 - the host's errors are its own
        return None


def golf_title(item, comp, tool, timeline):
    """What a title made by golf2ograf says, or None for any other title."""
    path = str(tool_value(tool, "TemplatePath") or "")
    manifest_path = comp.MapPath(path) if path else ""
    try:
        with open(manifest_path, encoding="utf-8") as file:
            manifest = json.load(file)
    except (OSError, ValueError):
        return None
    data = embedded(os.path.join(os.path.dirname(manifest_path), str(manifest.get("main", ""))))
    if data is None:
        return None
    # Resolve keeps the manifest's properties in numbered slots, in order,
    # each in the input that fits its type.
    properties = {}
    for slot, (name, described) in enumerate((manifest.get("schema", {}).get("properties") or {}).items()):
        kind = described.get("type")
        if kind in ("number", "integer"):
            value = tool_value(tool, "DynParamNum%d" % slot)
        elif kind == "boolean":
            value = bool(tool_value(tool, "DynParamCheck%d" % slot))
        elif "enum" in described:
            value = tool_value(tool, "DynParamCombo%d" % slot)
            if value in (None, "", "__ograf_unset__"):
                value = described.get("default")
        else:
            value = tool_value(tool, "DynParamText%d" % slot)
        properties[name] = described.get("default") if value is None else value
    return {
        "name": item.GetName(),
        "start": int(item.GetStart()) - timeline["start"],
        "end": int(item.GetEnd()) - timeline["start"],
        # How far into the graphic the title's first frame is, in frames:
        # the graphic starts at GlobalIn on the composition's clock, less
        # what is trimmed from its head.
        "trim": float(comp.GetAttrs().get("COMPN_GlobalStart") or 0)
        - float(tool_value(tool, "GlobalIn") or 0)
        + float(tool_value(tool, "TrimIn") or 0),
        "properties": properties,
        "embedded": data,
    }


def read_timeline(project):
    timeline = project.GetCurrentTimeline()
    if not timeline:
        raise Problem("Open a timeline first.")
    read = {
        "name": timeline.GetName(),
        "rate": frame_rate(timeline.GetSetting("timelineFrameRate")),
        "start": int(timeline.GetStartFrame()),
        "width": int(timeline.GetSetting("timelineResolutionWidth")),
        "height": int(timeline.GetSetting("timelineResolutionHeight")),
        "subtitles": [],
        "titles": [],
        "skipped": [],
    }
    # Resolve shows one subtitle track at a time and reports the others as
    # disabled, so every track is taken, whichever is showing.
    for index in range(1, int(timeline.GetTrackCount("subtitle") or 0) + 1):
        cues = []
        for item in timeline.GetItemListInTrack("subtitle", index) or []:
            cues.append((int(item.GetStart()) - read["start"], int(item.GetEnd()) - read["start"], item.GetName() or ""))
        if cues:
            name = timeline.GetTrackName("subtitle", index) or ""
            read["subtitles"].append({"name": name, "language": language_tag(name, index), "cues": sorted(cues)})
    for index in range(1, int(timeline.GetTrackCount("video") or 0) + 1):
        if not timeline.GetIsTrackEnabled("video", index):
            continue
        for item in timeline.GetItemListInTrack("video", index) or []:
            if item.GetMediaPoolItem() or not item.GetClipEnabled():
                continue
            found = None
            for number in range(1, int(item.GetFusionCompCount() or 0) + 1):
                comp = item.GetFusionCompByIndex(number)
                for tool in (comp.GetToolList(False, "OGrafLoader") or {}).values():
                    found = found or golf_title(item, comp, tool, read)
            if found:
                read["titles"].append(found)
            else:
                read["skipped"].append(item.GetName())
    return read


# Writing.


def slug(text):
    return re.sub(r"[^A-Za-z0-9]+", "-", text).strip("-") or "title"


def export(read, path):
    """Writes the files for a timeline. Returns the report's lines."""
    if not read["subtitles"] and not read["titles"]:
        raise Problem("This timeline has no subtitles and no GOLF titles to export.")
    folder = os.path.dirname(path)
    stem = os.path.splitext(os.path.basename(path))[0]
    files_folder = stem + "-files"
    rate = read["rate"]
    taken = {}
    writes = []  # (path, bytes)
    report = []
    alone = len(read["titles"]) == 1 and not read["subtitles"]

    if read["subtitles"]:
        family, font_path = find_font(FONTS)
        with open(font_path, "rb") as file:
            font = file.read()
        name = os.path.basename(font_path)
        taken[name.lower()] = font
        writes.append((os.path.join(folder, files_folder, name), font))
        document = subtitle_document(read, family, "%s/%s" % (files_folder, name))
        writes.append((path, document.encode("utf-8")))
        cues = sum(len(track["cues"]) for track in read["subtitles"])
        report.append("%s: %d subtitles in %s" % (os.path.basename(path), cues, family))
        for track in read["subtitles"]:
            report.append("    %s: language %s" % (track["name"] or "a track", track["language"]))

    for number, title in enumerate(read["titles"], 1):
        target = path if alone else os.path.join(folder, "%s.%d-%s.gol" % (stem, number, slug(title["name"])))
        try:
            document, files = title_source(title)
            properties = title["properties"]
            # The title takes its start time to a whole frame; so does this.
            at_start = (round(Fraction(str(properties.get("offset") or 0)) * rate) + round(title["trim"])) / rate
            document, notes = retime(document, at_start, Fraction(title["start"]) / rate, Fraction(title["end"]) / rate)
            document, copies = gather(document, files, files_folder, taken)
        except Problem as problem:
            report.append("%s: not exported: %s" % (title["name"], problem))
            continue
        for name, data in copies.items():
            writes.append((os.path.join(folder, files_folder, name), data))
        writes.append((target, document.encode("utf-8")))
        report.append("%s: the title %s" % (os.path.basename(target), title["name"]))
        opacity = properties.get("opacity")
        if opacity is not None and abs(float(opacity) - 1) > 1e-6:
            notes.append("its opacity of %g is not in the file" % float(opacity))
        if properties.get("language"):
            notes.append("it shows %s on the timeline; the file has every language" % properties["language"])
        report.extend("    note: " + note for note in notes)

    for target, data in writes:
        os.makedirs(os.path.dirname(target), exist_ok=True)
        with open(target, "wb") as file:
            file.write(data)
    if read["skipped"]:
        report.append("Not exported, because they are not GOLF titles: " + ", ".join(sorted(set(read["skipped"]))))
    if not any(target.endswith(".gol") for target, _ in writes):
        raise Problem("\n".join(report))
    report.insert(0, "Written to %s" % folder)
    return report


# The host.


def say(fusion, dispatcher, text):
    """A window with the report, for an editor who never opens the console."""
    print(text)
    if os.environ.get("GOLF_EXPORT_QUIET"):
        return
    try:
        ui = fusion.UIManager
        events = dispatcher(ui)
        window = events.AddWindow(
            {"ID": "ExportGolf", "WindowTitle": "Export GOLF", "Geometry": [300, 240, 640, 300]},
            [ui.VGroup([
                ui.TextEdit({"ID": "Report", "ReadOnly": True, "PlainText": text}),
                ui.HGroup({"Weight": 0}, [ui.HGap(0, 1), ui.Button({"ID": "Close", "Text": "Close"})]),
            ])],
        )
        window.On.Close.Clicked = lambda event: events.ExitLoop()
        window.On.ExportGolf.Close = lambda event: events.ExitLoop()
        window.Show()
        events.RunLoop()
        window.Hide()
    except Exception as error:  # noqa: BLE001 - the report is already on the console
        print("(no window: %s)" % error)


def ask_path(fusion, name):
    given = os.environ.get("GOLF_EXPORT_TO")
    if given:
        return given
    start = os.path.join(os.path.expanduser("~"), "Documents")
    path = fusion.RequestFile(start, slug(name) + ".gol", {
        "FReqB_Saving": True,
        "FReqS_Title": "Export GOLF",
        "FReqS_Filter": "GOLF overlay (*.gol)|*.gol",
    })
    if not path:
        return None
    return path if path.lower().endswith(".gol") else path + ".gol"


def main():
    host = globals().get("resolve")
    dispatcher = getattr(globals().get("bmd"), "UIDispatcher", None)
    if host is None:  # run from a terminal
        import DaVinciResolveScript as script

        host = script.scriptapp("Resolve")
        dispatcher = script.UIDispatcher
        if host is None:
            sys.exit("Export GOLF: DaVinci Resolve is not running, or does not allow scripts from outside it.")
    fusion = host.Fusion()
    try:
        project = host.GetProjectManager().GetCurrentProject()
        if not project:
            raise Problem("Open a project first.")
        read = read_timeline(project)
        if not read["subtitles"] and not read["titles"]:
            raise Problem("This timeline has no subtitles and no GOLF titles to export.")
        path = ask_path(fusion, read["name"])
        if not path:
            return
        report = export(read, path)
    except Problem as problem:
        say(fusion, dispatcher, str(problem))
        return
    say(fusion, dispatcher, "\n".join(report))


if __name__ == "__main__":
    main()
