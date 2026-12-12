# Scripts for DaVinci Resolve

Two scripts for Resolve's Scripts menu: [Export GOLF](#export-golf) and [Sync GOLF Titles](#sync-golf-titles).

## Export GOLF

`Export GOLF.py` writes the overlays of the open timeline as GOLF documents: the subtitle tracks, and the GOLF titles made by [`golf2ograf`](../ograf/). It is the way back out of Resolve: place and trim overlays and subtitles in the edit, then export them as files a player draws over the rendered video.

**Status: first version, tried against DaVinci Resolve Studio 21.2 on Windows.**

## Install them

Copy both `.py` files into Resolve's scripts folder, under `Utility`, and restart Resolve:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\Blackmagic Design\DaVinci Resolve\Support\Fusion\Scripts\Utility\` |
| macOS | `~/Library/Application Support/Blackmagic Design/DaVinci Resolve/Fusion/Scripts/Utility/` |
| Linux | `~/.local/share/DaVinciResolve/Fusion/Scripts/Utility/` |

They run in the Python that Resolve 21.1 and later bring with them. Older versions need Python 3.6 or later installed.

### Use it

Open the timeline and choose Workspace > Scripts > Export GOLF. It asks where to save, writes the files, and lists what it wrote.

| On the timeline | Written |
| --- | --- |
| Subtitle tracks | One document, `name.gol`, with every track, whichever one Resolve is showing |
| A GOLF title | The document inside the title, retimed: `name.gol` if it is the only thing exported, else `name.1-Title.gol`, `name.2-Title.gol` and so on |
| Fonts and images | Copies in `name-files/`, which the documents point at |

Times count from the start of the timeline, so the files fit a render of the whole timeline.

#### Subtitles

Each cue becomes one `<text>` a line, with `role="caption"`, centred near the bottom of the picture. A line too long for the picture is drawn smaller, not wrapped.

With more than one track the document has a language for each, and a player shows one at a time. A track whose name is a language tag (`fr`, `pt-BR`) gets that language; any other gets a private tag such as `x-track1`, so name the tracks.

The font is the first of the families listed as `FONTS` at the top of the script that the computer has. GOLF has no system fonts, so the font file is copied beside the document: check that its licence allows that before passing the files on. For scripts that font lacks, put a family that has them first in the list.

#### GOLF titles

The document is the one inside the title, or the file chosen in its inspector, moved to where the title sits:

- its start follows the title's position and its "Start at" property;
- layers end where the title ends, and layers never seen are left out;
- layers already showing where the title starts keep their own timing, and are held invisible until its first frame.

A title cut in two exports as two documents.

### Limits

- **Other titles** (Text, Text+, Fusion titles) are not exported yet. They are listed in the report.
- **The subtitle track's style** is not available to scripts, so subtitles get this script's style.
- **Opacity** set on a GOLF title is not written, and the language chosen is not: the file keeps every language.
- **A layer whose opacity is animated**, if it was already showing where a title starts part of the way into its document, appears from its own start, before the title does. The report says when this happens. Other layers are held invisible until the title's first frame.
- **The export follows what Resolve shows**, including a title that has lost step after a cut. Run Sync GOLF Titles first.
- **Scheduled changes** to a title's properties are not read.

### How it works

Subtitles come from the scripting interface: each item on a subtitle track has its text and its frames. A GOLF title is a Fusion composition with one OGraf tool, which names its template and holds its properties; the template's script carries the document. Retiming edits the `begin` and `end` of the document's layers, or the root's `timeOffset` when the document has to start ahead of the timeline, and leaves the rest of the text as it was.

## Sync GOLF Titles

Resolve starts a title's clock where the title starts. Cut the head off a GOLF title, or cut one in two, and the overlay plays from its beginning again while the video under it carries on.

Workspace > Scripts > Sync GOLF Titles sets the "Start at" property of every GOLF title on the open timeline to the time cut off its head, and lists what it changed. Run it after trimming or cutting, and before exporting.

It sets "Start at"; it does not add to it. A title given a start time by hand and then trimmed gets the trimmed time alone.
