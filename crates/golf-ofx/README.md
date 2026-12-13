# golf-ofx

An [OpenFX](https://openeffects.org/) plugin that draws a GOLF document, for DaVinci Resolve and other OpenFX hosts.

**Status: first version. Tried in DaVinci Resolve Studio 21 on Windows, as an effect and as a generator: it draws the document, in a language chosen from the document's own, and as an effect the graphics stay with the picture when the clip is cut or its head trimmed. The file and the language come back when the project is opened again. No other host or system has been tried.**

It comes in two forms, both called GOLF Overlay:

| Form | Where Resolve lists it | What it does |
| --- | --- | --- |
| An effect | Effects > OpenFX > Filters > GOLF | Draws the document over the clip it is put on |
| A generator | Effects > Generators | Gives the document alone, with alpha, to lay over other tracks |

An effect on a clip is drawn at the clip's own time. Cut the clip, trim its head or move it and the graphics stay with the pictures they were timed to, which a title made by [`golf2ograf`](../../plugins/ograf/) needs the Sync GOLF Titles script for.

## Build and install

It needs Rust.

```sh
crates/golf-ofx/bundle.sh
```

That writes `target/ofx/GOLF.ofx.bundle`. Copy the bundle, as a folder, to where the system keeps OpenFX plugins, and restart the host:

| System | Folder |
| --- | --- |
| Windows | `C:\Program Files\Common Files\OFX\Plugins\` |
| macOS | `/Library/OFX/Plugins/` |
| Linux | `/usr/OFX/Plugins/` |

On Windows without Git Bash, build and lay out the bundle from PowerShell, as an administrator for the copy:

```powershell
cargo build --release -p golf-ofx
$bundle = "C:\Program Files\Common Files\OFX\Plugins\GOLF.ofx.bundle\Contents\Win64"
New-Item -ItemType Directory -Force $bundle
Copy-Item target\release\golf_ofx.dll "$bundle\GOLF.ofx"
```

A macOS bundle wants an `Info.plist` beside `MacOS/` for some hosts; the script does not write one yet.

## Use

| Control | What it is |
| --- | --- |
| GOLF file | The `.gol`, `.golx` or `.golj` document. Its fonts and images are read from beside it, by the paths it names them with. A file that is saved again is read again |
| Browse... | Chooses the file with the system's file dialog: Resolve shows the file's path as a box to type in. On Linux it needs `zenity` or `kdialog` |
| Language | The document's languages, to choose from, once a file is chosen |
| Language tag | The language as its tag, such as `fr`: what the list writes, and what to type where a host does not fill the list. Empty for the document's own |
| Start at (seconds) | The document's time at the clip's first frame |
| Status | Whether the document was read, and its languages; or the first thing wrong with it |

The document is drawn to fill the frame, at the frame's size, so an aspect variant in the document is chosen as a player would choose it.

## What it does not do yet

- The reference renderer draws on the processor, eight bits a sample, in the document's own encoding (`colourSpace`), and the plugin lays that over the host's picture as it is. That is right on a timeline in the same encoding, as an ordinary Rec. 709 timeline is. On a colour-managed timeline that works in another space, the graphics' colours are off by the difference.
- HDR documents are drawn as far as eight bits go.
- Live updates and links are not carried.
- Fields are not drawn separately on an interlaced timeline.

## When something is wrong

The plugin keeps notes on what the host asks of it, and on the pictures the host gives it, when it is told where: set `GOLF_OFX_LOG` to a file's path before the host starts, or make an empty `golf-ofx.log` in the system's temporary folder (`%TEMP%` on Windows). No more than 600 lines are kept for each run of the host. Take the file away to stop.
