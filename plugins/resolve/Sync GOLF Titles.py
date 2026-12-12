"""Sync GOLF Titles: keeps trimmed GOLF titles in step with their video.

DaVinci Resolve starts a title's clock where the title starts, so a GOLF
title whose head has been cut off, or the second half of one cut in two,
plays its overlay from the beginning again. This script sets the "Start at"
property of every GOLF title on the open timeline to the time cut off its
head, which puts the overlay back in step.

Run it from Workspace > Scripts > Sync GOLF Titles after trimming or
cutting. It changes nothing else.

"Start at" is set, not added to: a title that was given a start time by
hand, then trimmed, gets the trimmed time alone.
"""

import json
import os
import sys

__version__ = "0.1.0"


def is_golf(script):
    """Whether a template's script is one made by golf2ograf."""
    try:
        with open(script, encoding="utf-8") as file:
            for _, line in zip(range(60), file):
                if line.startswith("const EMBEDDED = "):
                    return True
    except OSError:
        pass
    return False


def offset_input(comp, tool):
    """The input that holds a GOLF title's "Start at", or None."""
    path = tool.GetInput("TemplatePath", 0)
    if not path:
        return None
    manifest_path = comp.MapPath(path)
    try:
        with open(manifest_path, encoding="utf-8") as file:
            manifest = json.load(file)
    except (OSError, ValueError):
        return None
    if not is_golf(os.path.join(os.path.dirname(manifest_path), str(manifest.get("main", "")))):
        return None
    # Resolve keeps the manifest's properties in numbered slots, in order.
    for slot, name in enumerate(manifest.get("schema", {}).get("properties") or {}):
        if name == "offset":
            return "DynParamNum%d" % slot
    return None


def sync(timeline):
    """Sets each GOLF title's start time. Returns the report's lines."""
    report = []
    for index in range(1, int(timeline.GetTrackCount("video") or 0) + 1):
        for item in timeline.GetItemListInTrack("video", index) or []:
            if item.GetMediaPoolItem():
                continue
            for number in range(1, int(item.GetFusionCompCount() or 0) + 1):
                comp = item.GetFusionCompByIndex(number)
                for tool in (comp.GetToolList(False, "OGrafLoader") or {}).values():
                    name = offset_input(comp, tool)
                    if not name:
                        continue
                    cut = round(float(item.GetSourceStartTime() or 0), 6)
                    was = round(float(tool.GetInput(name, 0) or 0), 6)
                    if abs(was - cut) < 0.0005:
                        report.append("%s on V%d: already starts at %g s" % (item.GetName(), index, cut))
                    else:
                        tool.SetInput(name, cut, 0)
                        report.append("%s on V%d: start at %g s (was %g s)" % (item.GetName(), index, cut, was))
    return report or ["This timeline has no GOLF titles."]


def say(fusion, dispatcher, text):
    print(text)
    if os.environ.get("GOLF_EXPORT_QUIET"):
        return
    try:
        ui = fusion.UIManager
        events = dispatcher(ui)
        window = events.AddWindow(
            {"ID": "SyncGolf", "WindowTitle": "Sync GOLF Titles", "Geometry": [300, 240, 560, 240]},
            [ui.VGroup([
                ui.TextEdit({"ID": "Report", "ReadOnly": True, "PlainText": text}),
                ui.HGroup({"Weight": 0}, [ui.HGap(0, 1), ui.Button({"ID": "Close", "Text": "Close"})]),
            ])],
        )
        window.On.Close.Clicked = lambda event: events.ExitLoop()
        window.On.SyncGolf.Close = lambda event: events.ExitLoop()
        window.Show()
        events.RunLoop()
        window.Hide()
    except Exception as error:  # noqa: BLE001 - the report is already on the console
        print("(no window: %s)" % error)


def main():
    host = globals().get("resolve")
    dispatcher = getattr(globals().get("bmd"), "UIDispatcher", None)
    if host is None:  # run from a terminal
        import DaVinciResolveScript as script

        host = script.scriptapp("Resolve")
        dispatcher = script.UIDispatcher
        if host is None:
            sys.exit("Sync GOLF Titles: DaVinci Resolve is not running, or does not allow scripts from outside it.")
    fusion = host.Fusion()
    project = host.GetProjectManager().GetCurrentProject()
    timeline = project.GetCurrentTimeline() if project else None
    if not timeline:
        say(fusion, dispatcher, "Open a timeline first.")
        return
    say(fusion, dispatcher, "\n".join(sync(timeline)))


if __name__ == "__main__":
    main()
