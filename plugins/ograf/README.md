# GOLF overlays as OGraf graphics, for DaVinci Resolve

[OGraf](https://ograf.ebu.io/) is the EBU's open format for HTML graphics. DaVinci Resolve lists OGraf graphics as titles on the Edit page and renders them frame by frame. `golf2ograf.py` turns a GOLF document into such a title: drag it onto a track above the video and the overlay is drawn by the GOLF reference renderer, the same pixels as `golf frame`.

**Status: works in DaVinci Resolve Studio 21 on Windows**, the one version tried. See [what has been checked](#what-has-been-checked).

## Make a title

Build the renderer once, then make a template from a document:

```sh
rustup target add wasm32-unknown-unknown
cargo build -p golf-wasm --target wasm32-unknown-unknown --profile wasm

python3 plugins/ograf/golf2ograf.py overlay.gol --video clip.mp4 -o Overlay/
```

This writes two files, about 3 MB together:

| File | Contents |
| --- | --- |
| `Overlay/<name>.ograf.json` | The manifest: the title's name, its default length and its properties |
| `Overlay/<name>.js` | The graphic: [`golf-overlay.js`](golf-overlay.js) with the renderer, the document and its fonts and images inside it |

The template reads nothing else when it runs: no network, no files. The name is the document's title unless `--name` gives another. Resolve lists the title by its file name, which is that name with hyphens for spaces.

With `--video` the title is as long as the picture track of that MP4 or MOV file, so it drops onto the timeline the same length as its clip. `--duration` gives a length in seconds; with neither, the title lasts until the last thing in the document ends. `--ograf` also writes the pair as one `.ograf` file.

## Install it

Copy the folder into Resolve's titles, under a category of your choosing (here `GOLF`), and restart Resolve:

| System | Folder |
| --- | --- |
| Windows | `%APPDATA%\Blackmagic Design\DaVinci Resolve\Support\Fusion\Templates\Edit\Titles\GOLF\` |
| macOS | `~/Library/Application Support/Blackmagic Design/DaVinci Resolve/Fusion/Templates/Edit/Titles/GOLF/` |

Resolve does not support OGraf on Linux.

## Use it

The title is in the Edit page's Effects, under Titles. Put it on a track above the video, starting where the video starts. The inspector has:

| Property | Meaning |
| --- | --- |
| Language | One of the document's languages. Only there when the document has more than one |
| Start at (seconds) | The document's time at the start of the clip, taken to the nearest frame, for a clip that covers a later part of the video |
| Opacity | Of the whole overlay |
| GOLF file | With `--file-picker` only: another document to draw in place of the one inside |

The overlay is drawn at the timeline's resolution, and each frame at the time of the nearest timeline frame.

## A title that reads a file

```sh
python3 plugins/ograf/golf2ograf.py --file-picker -o GOLF-Overlay/
```

makes one general title with a file property, so that a new overlay needs no new template. The document's fonts and images are read from beside it. This depends on the host letting a graphic read local files, which Resolve Studio 21 does, but which the OGraf rules advise against and Resolve's linter warns about. A project that uses it needs the document at the same path wherever it is opened; a template with the document inside needs nothing.

## What has been checked

In Resolve Studio 21 on Windows: the titles are listed, draw over the video, follow the playhead, change language from the inspector, and (with the file picker) draw a document chosen from disk. A title made with `--video` came out the same length as its clip, 14:23, in a timeline at the clip's frame rate.

In Chromium, with the methods called as a host calls them:

- frames match `golf frame` (exactly for one document, within 1 in 255 for another);
- seeking gives the same picture whatever came before;
- at 29.97 frames a second, whole milliseconds give the same frames as exact times;
- language, start time and opacity work, set directly and by scheduled updates;
- 60 frames at 1280 by 720 take 42 ms;
- Resolve's `lint-ograf.py` reports no errors and no warnings (one warning, for reading files, with `--file-picker`).

## Limits

- **One document per template**, unless built with the file picker.
- **Blend modes** other than `normal` are drawn as `normal`: the graphic cannot see the video.
- **Trimming the head loses step.** Resolve starts a title's clock where the title starts, so a title with its head cut off, or the second half of one cut in two, plays the overlay from its beginning. Set "Start at" to the time cut off, or run [Sync GOLF Titles](../resolve/#sync-golf-titles), which does that for every title on the timeline.
- **Mixed frame rates.** In a timeline at another frame rate than the clip's, Resolve can round the clip and the title differently: a 12 second, 30 frames a second clip in a 29.97 timeline became 359 frames and its title 360. Trim the title by the frame.
- **Size.** Every template carries its own copy of the renderer (2.6 MB).

## How it works

An OGraf graphic is a web component with eight methods. This one keeps a canvas the size of the output. `load()` starts the WebAssembly renderer and opens the document; `goToTime()` renders the frame for that time and copies the changed rectangle to the canvas, without waiting for anything, so the picture is there when the method returns. Properties and scheduled updates are kept and applied at each seek.
