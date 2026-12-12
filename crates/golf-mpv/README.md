# golf-mpv

An [mpv](https://mpv.io) plugin that draws GOLF overlays over the video as it plays.

Open a video that has a `.gol` file of the same name beside it (`ride.mp4` and `ride.gol`) and the overlay appears. It is drawn at the size the picture has in the window, not the video's own size, so text and lines stay sharp however large the window is.

## Build and install

It needs Rust and mpv 0.37 or later. It has been tried on mpv 0.40 on Linux and 0.42 on Windows, not on macOS.

```sh
cargo build --release -p golf-mpv
```

That writes `target/release/libgolf_mpv.so` on Linux, `libgolf_mpv.dylib` on macOS and `golf_mpv.dll` on Windows. Copy it into mpv's `scripts` folder under the name `golf.so` (also on macOS) or `golf.dll`:

| System | Folder |
| --- | --- |
| Linux, macOS | `~/.config/mpv/scripts/` |
| Windows | `%APPDATA%\mpv\scripts\`, or `portable_config\scripts\` beside `mpv.exe` |

The name matters: mpv names a plugin after its file, and the keys, options and messages below assume `golf`.

To try it without installing, name the file on the command line. On Windows give its full path:

```sh
mpv --script=/path/to/golf.so ride.mp4
```

## Use

| Key | Does |
| --- | --- |
| `Alt+g` | Turns the overlay off and on |
| `Alt+l` | Moves to the document's next language |

Both can be rebound in `input.conf`:

```
F9  script-binding golf/toggle
F10 script-binding golf/cycle-language
```

Options go in `--script-opts`, on the command line or in `mpv.conf`:

| Option | Meaning | Default |
| --- | --- | --- |
| `golf-file=PATH` | The overlay to show, instead of the one beside the video | |
| `golf-lang=TAG` | The language to start in | the document's own |
| `golf-max-pixels=N` | The most pixels to draw a frame at. A larger picture gets the overlay drawn at this size and scaled up | `3686400` (2560 by 1440) |
| `golf-lead=N` | How many frames ahead of mpv's position to draw while playing; see [Timing](#timing) | `1` |

Other scripts, and `input.conf`, can send messages:

```
script-message-to golf load /path/to/other.gol
script-message-to golf unload
script-message-to golf language ja
script-message-to golf toggle
script-message-to golf cycle-language
```

A document that `golf check` reports errors in is not shown; the errors are printed in mpv's terminal output. Fonts and images are read from the document's folder, by the paths it names.

## Timing

mpv has no way for a plugin to supply a picture for a given frame. The plugin watches mpv's playback position and hands over a new picture when the overlay changes, and that picture reaches the screen with the frame after. So while the video plays, the plugin draws one frame ahead; paused, stepping or seeking, it draws for the frame on screen.

Checked with a video and an overlay that each move a block in step, by comparing the blocks in screenshots of the window:

| Player | Result |
| --- | --- |
| mpv 0.40 on Linux, software rendering, 30 fps video | In step in every screenshot at normal, half and double speed, and with `--video-sync=display-resample`. Without the lead, one frame behind in every screenshot |
| mpv 0.42 on Windows, 30 fps video | In step in every screenshot |

If the overlay runs ahead or behind on some setup, `golf-lead` adjusts it.

## Limits

- The overlay is drawn over the finished picture, like mpv's own on-screen display. It does not appear in screenshots of the video alone (`screenshot video`), or when mpv encodes with `-o`.
- A frame that changes is drawn on one processor core while the video plays. Overlays that change every frame over a large area cost the most; `golf-max-pixels` bounds it.
- Blend modes that need the video's pixels have nothing to blend with: the plugin sees only the overlay.
- The overlay's pixels are handed to mpv as the document's colour space encodes them, and mpv composites them as it does its own on-screen display. Colour management of the overlay has not been checked.
- The plugin reuses the `Player` type from `golf-wasm`. A crate of its own for player integrations is still to come.

## Licence

MIT or Apache-2.0, like the rest of the repository's code.
