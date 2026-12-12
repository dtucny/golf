# GOLF plugin for VLC

A plugin for [VLC](https://www.videolan.org/vlc/) 3 that plays a `.gol` file over a video as a subtitle track.

Add the file as you would add subtitles and the overlay is drawn over the picture, frame by frame. A document with several languages shows up as one subtitle track for each, named by language, so the Subtitle menu's track list switches between them.

With VLC's usual video outputs (OpenGL, Direct3D) the overlay is drawn at the size the picture has in the window, not the video's own size, so it stays sharp however large the window is.

## Build

It needs Rust, a C compiler and VLC's plugin headers (`libvlccore-dev` on Debian and Ubuntu, `vlc-devel` on Fedora).

```sh
make -C plugins/vlc          # libgolf_plugin.so
```

For 64-bit Windows, cross-compile from Linux with MinGW. It needs the Rust target `x86_64-pc-windows-gnu`, the folder holding VLC's plugin headers and the `libvlccore.dll` of the VLC it will run in:

```sh
rustup target add x86_64-pc-windows-gnu
make -C plugins/vlc windows VLC_INCLUDE=/usr/include/vlc/plugins VLCCORE=/path/to/libvlccore.dll    # libgolf_plugin.dll
```

A plugin works only with the VLC series it was built for: this one is for VLC 3.0. VLC 4 has a different plugin interface, which this does not yet support.

## Install

Copy the plugin into VLC's `plugins` folder, in a subfolder such as `codec`:

| System | Folder |
| --- | --- |
| Linux | `/usr/lib/x86_64-linux-gnu/vlc/plugins/codec/` or `/usr/lib64/vlc/plugins/codec/` |
| Windows | `C:\Program Files\VideoLAN\VLC\plugins\codec\` |

To try it without installing, put it in a folder of its own and name that folder in the `VLC_PLUGIN_PATH` environment variable when starting VLC.

## Use

- In VLC: Subtitle, Add Subtitle File, and pick the `.gol` file. The file filter there lists only subtitle types VLC knows; choose "All Files".
- On the command line: `vlc video.mp4 --sub-file=video.gol`.
- Switch language, or turn the overlay off, under Subtitle, Sub Track.

VLC finds subtitle files beside a video by itself only for the file types it has a built-in list of, and `.gol` is not on it, so the overlay has to be added by hand each time.

Fonts and images are read from the document's folder, by the paths it names. A document that `golf check` reports errors in is not loaded; the errors are in VLC's messages (Tools, Messages).

| Option | Meaning | Default |
| --- | --- | --- |
| `--golf-lead=N` | Draws the overlay for the frame `N` video frames after the one VLC asks for; see [Timing](#timing) | `1` |

## Timing

VLC asks the plugin for a picture for each frame it is about to show, with that frame's time, so the overlay follows the video exactly through pauses, seeks and changes of speed.

One correction is built in. VLC 3 shows each frame that FFmpeg decodes one frame's time early, so that an overlay drawn for the time VLC gives lands one frame behind the picture. VLC's own text subtitles are late too: a cue timed for one frame first appeared two frames after it in the same test. FFmpeg decodes nearly all video, so the plugin draws one frame ahead by default. `--golf-lead=0` turns that off.

Checked with a video and an overlay that each move a block in step, comparing the blocks frame by frame:

| Player | How | Result |
| --- | --- | --- |
| VLC 3.0.24 on Linux, H.264 in MP4 | Every frame, through VLC's transcoder with subtitles burned in | In step in 299 of 300 frames; one behind in all 300 with `--golf-lead=0` |
| The same | Window snapshots at normal, half and double speed | In step in every snapshot |
| VLC 3.0.24 on Windows, H.264 in MP4 | Every frame, through the transcoder | In step in 300 of 300 frames; one behind in all 300 with `--golf-lead=0` |
| VLC 3.0.24 on Linux, Theora in Ogg (VLC's own decoder, not FFmpeg) | Every frame, through the transcoder, with `--golf-lead=0` | In step in 250 of 300 frames, one behind in the rest, where VLC's frame times are uneven |

## Limits

- VLC 3.0 only, built per platform. Tried on 3.0.24 on Linux and Windows; not on macOS.
- The overlay must be a file on the computer, not a network stream.
- The overlay's time starts at zero where VLC's does. For a video whose timestamps do not start at zero and that VLC does not rebase, such as an MPEG programme stream, the overlay is offset by the video's start time.
- With a video output that does not composite subtitles itself, VLC has the overlay drawn at the video's size and scales it with the picture.
- Each frame that changes is drawn on one processor core, at the size of the window.
- Blend modes that need the video's pixels have nothing to blend with: the plugin sees only the overlay.

## How it works

The plugin holds two VLC modules. A demuxer recognises a GOLF document, reads its languages and offers a subtitle track for each. The tracks carry no document: each carries the file's path, and its packets are ticks, four a second, that say what the media time is. A subtitle decoder opens the document through the renderer's C interface, [`golf.h`](../../crates/golf-capi/include/golf.h), turns each tick into a subtitle picture that lasts until the next, and draws that picture's content again whenever VLC asks for a frame whose overlay differs from the last.

## Licence

MIT or Apache-2.0, like the rest of the repository's code. The plugin is built against VLC's headers, which are LGPL-2.1-or-later.
