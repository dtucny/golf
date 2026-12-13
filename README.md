# GOLF: Graphics Overlaid Layer Format

GOLF is an open format for timed vector graphics, text and images that a player renders on top of video, instead of burning them into the picture. A `.gol` file keeps titles, captions, lower thirds and motion graphics as real text and vectors, synchronised frame-accurately to the video's timeline.

**Status: working draft v0.1.** Element names, attribute names and the namespace (`urn:x-golf:0.1`) are provisional and will change. There is a validator, a reference renderer, and a player for the browser; see it running at [overlaid.graphics](https://overlaid.graphics).

## Read the spec

- [GOLF 0.1 draft specification](spec/golf-0.1.md)
- [Example overlay](examples/workshop-vlog.gol): a title card, a lower third, an arrow callout, a second language and a 9:16 variant ([the same document as JSON](examples/workshop-vlog.golj))

## Why

- Graphics stay sharp at any video bitrate and resolution, because they never pass through a lossy video encode.
- One overlay file serves several aspect ratios (16:9, 9:16, 1:1) through anchors and safe areas.
- Text stays text: translatable, searchable, readable by screen readers, and swappable per language without re-rendering video.
- Rendering is deterministic: the same file looks the same in every conforming player.

A video with graphics can reach a viewer in three ways, each better than the one before:

1. **One burned-in copy**, in one language and one shape. Without GOLF this is the only choice.
2. **Burned-in copies made from one overlay**: a copy per language and aspect ratio, rendered from the same `.gol` file, so they agree. `golf render` does this today.
3. **The overlay drawn by the player**, at the screen's own resolution and in the viewer's language. This is what the format is for.

The second is the fallback for the third: a viewer whose player does not support GOLF, or cannot draw it fast enough, gets a burned-in copy made from the same file.

## A taste

```xml
<layer id="title-card" z="10" begin="00:00:01:00" dur="4s">
  <text key="title" style="title" role="title"
        x="960" y="540" width="1600" align="centre" fit="shrink">Rebuilding the carburettor
    <animate attr="opacity" from="0" to="1" dur="12f" ease="out"/>
  </text>
</layer>
```

## Repository layout

| Path | Contents |
| --- | --- |
| [`spec/`](spec/) | The specification, one file per version |
| [`examples/`](examples/) | Example `.gol` documents, with the fonts and images they use |
| [`crates/golf-core/`](crates/golf-core/) | Rust library: XML parsing, exact rational time, the timing engine, string tables, aspect variants and the validator |
| [`crates/golf-render/`](crates/golf-render/) | Rust library: the reference renderer, in software |
| [`crates/golf-gl/`](crates/golf-gl/) | Rust library: draws a frame on a graphics chip, through OpenGL ES 2 or 3. The processor shapes and outlines; the chip blurs, composites and converts. The web player uses it, through WebGL |
| [`crates/golf-wgpu/`](crates/golf-wgpu/) | Rust library: the same on a graphics chip through [wgpu](https://wgpu.rs/), which is Vulkan, Metal, Direct3D 12 or OpenGL, with sixteen-bit pictures between the pieces. It needs Rust 1.87 |
| [`crates/golf-wasm/`](crates/golf-wasm/) | The renderer as a WebAssembly module, and [`golf-player.js`](crates/golf-wasm/web/golf-player.js), which draws a document over a `<video>` in the browser |
| [`crates/golf-mpv/`](crates/golf-mpv/) | A plugin for the mpv player that draws a `.gol` file over the video it sits beside |
| [`crates/golf-capi/`](crates/golf-capi/) | The renderer behind a C interface, [`golf.h`](crates/golf-capi/include/golf.h), for player plugins |
| [`plugins/vlc/`](plugins/vlc/) | A plugin for VLC 3 that plays a `.gol` file as a subtitle track |
| [`plugins/ograf/`](plugins/ograf/) | A script that turns a `.gol` file into an OGraf graphic: a title for DaVinci Resolve |
| [`crates/golf-ofx/`](crates/golf-ofx/) | An OpenFX plugin for DaVinci Resolve and other hosts: an effect that draws a `.gol` file over a clip, and a generator |
| [`plugins/resolve/`](plugins/resolve/) | A script for DaVinci Resolve that exports a timeline's subtitles and GOLF titles as GOLF |
| [`crates/golf-cli/`](crates/golf-cli/) | The `golf` command-line tool |
| [`tools/dji-srt2gol/`](tools/dji-srt2gol/) | A script that turns a DJI drone's flight data into a telemetry overlay |
| [`tools/gopro-gpmf2gol/`](tools/gopro-gpmf2gol/) | A script that lists the telemetry inside a GoPro video and turns it into an overlay |
| [`tools/dji-djmd2gol/`](tools/dji-djmd2gol/) | The same for DJI's Osmo 360 and Osmo Action cameras |
| [`tools/sony-mxf2gol/`](tools/sony-mxf2gol/) | The same for the per-frame metadata in a Sony camera's MXF files |
| [`demo/`](demo/) | Overlays for two open films and a drone clip, and scripts that build a burned-in versus GOLF comparison |
| [`scripts/check.sh`](scripts/check.sh) | Checks the examples are well-formed and match the spec; CI runs it on every push |

## Reference tooling

The reference tooling is a Cargo workspace. It needs [Rust](https://www.rust-lang.org/tools/install) 1.85 or later; `golf-wgpu` needs 1.87.

```sh
cargo test --workspace                                  # run the tests
cargo run -p golf-cli -- check examples/workshop-vlog.gol
cargo install --path crates/golf-cli                    # install the `golf` command
```

`golf check FILE...` validates documents against the draft. It reports malformed structure, invalid time values, unresolved references, features outside the declared profile, and fonts or images missing from disk. It exits with 0 when every file is valid, 1 when any file has an error and 2 when a file cannot be read.

`golf convert FILE -o OUT` converts a document between its two serialisations, XML (`.gol`, `.golx`) and JSON (`.golj`); the output's extension, or `--to xml` or `--to json`, chooses which. Both carry the same document, and every command reads either.

`golf frame FILE -t TIME -o PNG` renders one frame of an overlay to a PNG, transparent or over a frame of `--video`. `golf render FILE --video VIDEO -o OUT` composites the overlay onto every frame of a video and encodes the result. Both take `--size WxH` for the display resolution and `--lang TAG` for the viewer's language; the overlay is drawn at that size whatever the video's own resolution. They need [FFmpeg](https://ffmpeg.org/) (`ffmpeg` and `ffprobe`) on the `PATH` when a video is involved.

```sh
golf frame examples/workshop-vlog.gol -t 00:00:08:00 -o still.png
golf render overlay.gol --video low-res.mp4 --size 1920x1080 -o out.mp4
```

Both also take `--updates FILE`, a file of live updates to apply to the document, each from its `at` time on, and `golf check FILE --updates FILE` reports the updates a player would refuse. [`examples/live-score.gol`](examples/live-score.gol) is a template for a match, and [`examples/live-score-updates.xml`](examples/live-score-updates.xml) the updates one match sent:

```sh
golf frame examples/live-score.gol --updates examples/live-score-updates.xml -t 5s -o goal.png
```

Of the players here, the web player takes live updates; the mpv and VLC plugins, the C API and the OGraf converter do not yet, and nothing here reads or writes a live track.

The renderer draws every visual feature of the three profiles in the draft: text (shaped, wrapped, aligned, shrunk to fit, with mixed left-to-right and right-to-left runs, and with a box behind it), PNG and JPEG images, inline SVG with gradients, dashed strokes, clip paths and masks, `<use>`, groups, opacity, transforms, animations, keyframes and tracks with `repeat`, the `shadow`, `outline`, `blur` and `backdrop` filters, singly or in a list, blend modes, regions, anchors, aspect variants and string tables. It composites in linear light, in the document's `colourSpace`: for `rec2020`, `rec2020-pq` and `rec2020-hlg` documents `golf render` works on 16-bit frames and writes tagged 10-bit HEVC, and `golf frame` writes 16-bit PNGs. [`examples/showcase.gol`](examples/showcase.gol) exercises most of it.

The renderer also reports the links on a frame (`Scene::links` and `Scene::link_at`), for a player to follow; none of the players in this repository does yet.

The blur cap is how large a shadow blur every player, a television included, must draw. The draft sets it at 1/90 of the canvas height, and two tools measure what that costs on a device. On one that runs a native build:

```sh
cargo run --release -p golf-render --example blur_cap            # or -- 1920x1080
```

In a device's browser, serve [`blur-cap.html`](crates/golf-wasm/web/blur-cap.html) with `golf_wasm.wasm` and `fonts/Inter-Bold.woff2` beside it and open it there. Each prints a table of the time a frame takes at each blur, to paste into a report.

The renderer shares the rows of a picture between threads of its own: one for each processor, up to four, or as many as `GOLF_THREADS` in the environment says (`GOLF_THREADS=1` for one). The picture is the same to the bit however many there are. A frame at 1080p with a shadow at the cap takes 1.0 ms on four threads of a desktop processor against 1.6 ms on one, and 2.8 ms against 5.5 ms at 3840×2160. On the Raspberry Pi 3 it takes 19 ms against 25 ms: most of the work there is moving memory, which more threads do not make faster, and turning outlines into coverage stays on one thread. The WebAssembly module has one thread. A host that wants the other processors left alone wraps its calls in `golf_render::on_one_thread`.

A player that draws straight to the screen can leave the compositing to the graphics chip with [`golf-gl`](crates/golf-gl/). The `blur_cap_gl` example times the same moving line through it:

```sh
cargo run --release -p golf-gl --example blur_cap_gl             # or -- 1920x1080
```

On a Raspberry Pi 3, whose chip takes OpenGL ES 2 only, a frame at 1080p with a shadow at the blur cap takes 20 ms that way, with the processor busy for 6 of them, against 24 ms on the processor alone. The picture is within a code value or two of the reference renderer's, not the same to the bit, and reading it back into memory costs far more than drawing it, so this is for a window or a canvas, not for a player that is handed bitmaps. A blur too wide for one pass on the chip is done in two or three, up to a box of 64 samples (32 on the Pi 3's chip); wider than that, the processor draws the item. The web player uses it, through WebGL.

[`golf-wgpu`](crates/golf-wgpu/) does the same through [wgpu](https://wgpu.rs/), for a player that draws with Vulkan, Metal or Direct3D 12, on a device the player gives it:

```sh
cargo run --release -p golf-wgpu --example blur_cap_wgpu           # or -- 3840x2160
WGPU_ADAPTER_NAME=radeon WGPU_BACKEND=dx12 cargo run --release -p golf-wgpu --example blur_cap_wgpu   # one chip of several
```

Its pictures between the pieces are sixteen-bit, so nearly every sample is the reference renderer's to the bit and the rest are within two code values; only where one picture the processor drew lies over another can a sample be as much as four out. A frame at 3840×2160 with a shadow at the cap takes 1.1 ms on a desktop graphics card (a GeForce RTX 4070 Ti), with the processor busy for 0.9 of them, against 3.7 ms on four threads of the processor alone; on the same machine's integrated chip it takes 5.1 ms, with the processor busy for 1.0. At 1080p the three are 0.7, 1.2 and 1.5 ms. So an integrated chip frees the processor more than it saves time, and a blur costs it as much as it is wide: a box of up to 256 samples is the chip's, and wider than that the processor draws the item.

It is not a conformance reference yet:

- Anti-aliasing comes from tiny-skia's supersampled coverage, not the analytic coverage the draft asks for.
- A shadow's offset is rounded to whole output pixels.
- The `backdrop` filter blurs the video only where the renderer is given it: in `golf frame` and `golf render` with `--video`. The mpv, VLC and web players draw the overlay on a plane of its own and show the filter's fallback, a tinted plate.
- The video must already be in the overlay's colour space; `golf` warns when its transfer characteristic differs, and does not convert it.
- Where the draft is silent, the renderer picks a reading and documents it in the code: an anchor offset is two numbers after `region:point`; `repeat` is a whole number or `indefinite`; gradient stops are interpolated as encoded values; how colours map into each `colourSpace` is described in [`colour.rs`](crates/golf-render/src/colour.rs).

The [demo](demo/) shows what this is for: the same clip delivered at 360p and 150 kbit/s, once with the graphics burned in and once with the overlay drawn by the player.

The [tooling roadmap](spec/golf-0.1.md#tooling-roadmap) in the spec lists what comes next: a RELAX NG schema, player integrations, authoring bridges and muxing tools.

## Telemetry overlays

[`tools/dji-srt2gol/`](tools/dji-srt2gol/) turns the `.SRT` flight data a DJI drone writes beside a clip into an overlay: altitude, speed, course, position and camera settings as live readouts, a map of the flight path, and a scale bar for the picture. It needs only Python.

```sh
tools/dji-srt2gol/dji-srt2gol.py DJI_0129.SRT -o flight.gol --title "Survey flight" --updates 10
golf render flight.gol --video DJI_0129.MP4 -o flight-with-telemetry.mp4
```

[`demo/narwhal.gol`](demo/narwhal.gol) is its output for a clip filmed over a fjord in Greenland.

[`tools/gopro-gpmf2gol/`](tools/gopro-gpmf2gol/) does the same for the metadata track a GoPro embeds in its MP4 files: speed, altitude, g-force, position and exposure, with a map of the path. `--info` lists what a file holds.

```sh
tools/gopro-gpmf2gol/gopro-gpmf2gol.py GOPR0001.MP4 --info
tools/gopro-gpmf2gol/gopro-gpmf2gol.py GOPR0001.MP4 -o ride.gol --title "Morning ride" --updates 10
```

[`tools/dji-djmd2gol/`](tools/dji-djmd2gol/) reads the track DJI's Osmo 360 and Osmo Action cameras embed, with the same options. [`tools/sony-mxf2gol/`](tools/sony-mxf2gol/) reads the per-frame metadata in a Sony camera's MXF files: exposure, and the gyroscope and accelerometer.

## In the browser

[`crates/golf-wasm/`](crates/golf-wasm/) builds the renderer as a WebAssembly module of about 2.1 MB (810 KB gzipped, using 128-bit SIMD), with no generated glue. [`golf-player.js`](crates/golf-wasm/web/golf-player.js) is the other half: it draws a document on a canvas laid over a `<video>`, frame by frame, at the resolution of the screen.

```sh
rustup target add wasm32-unknown-unknown
cargo build -p golf-wasm --target wasm32-unknown-unknown --profile wasm
# target/wasm32-unknown-unknown/wasm/golf_wasm.wasm
```

```js
import { GolfRenderer, GolfPlayer } from "./golf-player.js";
const renderer = await GolfRenderer.load("golf_wasm.wasm");
const player = new GolfPlayer(renderer, video, canvas);
await player.open("overlay.gol", { lang: "fr" });
await player.setLanguage("ja"); // the video carries on
```

The player fetches the fonts and images a document names, relative to the document. Blend modes other than `normal` are drawn as `normal` for now, because they need the video's pixels.

The graphics chip composites the frames where the browser has WebGL 2, or WebGL 1 with its `EXT_sRGB` extension, through [`golf-gl`](crates/golf-gl/): the processor then shapes the text and the outlines, and the chip blurs, tints and puts the picture on the canvas. The picture is the same to within a code value or two. `player.gpu` is what the chip says it is, or `null` when the processor draws the whole picture, which it does where there is no such WebGL, for an HDR document, on a canvas the page has already taken a `"2d"` context from, and when asked to:

```js
const player = new GolfPlayer(renderer, video, canvas, { webgl: false });
```

A page that instantiates the module itself gives it the imports it asks for under `golf_gl`, which are the WebGL calls: `GolfRenderer.load` does. [`tests/browser.mjs`](crates/golf-wasm/tests/browser.mjs) checks the player in a Chromium-based browser, with and without the chip:

```sh
node crates/golf-wasm/tests/browser.mjs /path/to/chrome
```

It takes live updates, which the page delivers however they reach it. One with no `at` holds from the frame on screen:

```js
player.update({ strings: { "home-score": "1" } });
player.update({
  strings: { "lt-name": "Ana Cruz", "lt-note": { en: "Goal", fil: "Gol" } },
  set: [{ ref: "lower", attr: "begin", value: "now" }],
});
```

It follows links. Over each link on screen the player keeps an invisible `<a>`, in a layer it adds after the canvas, so the browser provides the pointer, the keyboard focus with its ring, and the accessibility tree. A link to a time or an element seeks the video; a web address opens in a new tab. The link under the pointer or with the focus is drawn with its `hoverStyle`. The canvas's parent must be positioned for the layer to sit over the canvas. `new GolfPlayer(renderer, video, canvas, { links: false })` turns links off, and an `onLink` option is asked before each link is followed and can refuse it:

```js
const player = new GolfPlayer(renderer, video, canvas, {
  onLink: ({ label, address, time }) => address === undefined || confirm(`Open ${address}?`),
});
```

The renderer keeps work from frame to frame: text outlines, the drawing of any element that has not changed, and nothing at all is drawn while the picture stands still. On the two demo overlays a frame averages 1 to 3 ms in the browser on a canvas up to 2560 by 1440, with the slowest (a title and its shadow, drawn once) around 50 ms. `cargo run --release -p golf-render --example bench -- FILE WxH` times a document natively, frame by frame.

## In mpv

[`crates/golf-mpv/`](crates/golf-mpv/) is a plugin for the [mpv](https://mpv.io) player. Play a video with a `.gol` file of the same name beside it and the overlay is drawn over the picture at the window's resolution, in step with the video.

```sh
cargo build --release -p golf-mpv
mpv --script=$PWD/target/release/libgolf_mpv.so video.mp4      # looks for video.gol
```

Its [README](crates/golf-mpv/README.md) covers installing it, its keys and options, and how its timing was checked.

## In VLC

[`plugins/vlc/`](plugins/vlc/) is a plugin for [VLC](https://www.videolan.org/vlc/) 3. Add a `.gol` file as a subtitle file and it plays over the video, with a subtitle track for each language in the document.

```sh
make -C plugins/vlc                          # needs VLC's plugin headers
vlc video.mp4 --sub-file=video.gol           # once the plugin is in VLC's plugins folder
```

Its [README](plugins/vlc/README.md) covers building it for Linux and Windows, installing it, and how its timing was checked. It is written in C on [`crates/golf-capi/`](crates/golf-capi/), a C interface to the renderer that other players' plugins can use too.

## In DaVinci Resolve

[`plugins/ograf/`](plugins/ograf/) turns a document into an [OGraf](https://ograf.ebu.io/) graphic, which Resolve lists as a title on the Edit page. The title carries the renderer, the document and its fonts, and draws the same pixels as `golf frame`.

```sh
python3 plugins/ograf/golf2ograf.py overlay.gol -o Overlay/
```

[`crates/golf-ofx/`](crates/golf-ofx/) is an OpenFX plugin: an effect that draws a document over the clip it is put on, at the clip's own time, so cutting and trimming do not move the graphics against the picture, and a generator that gives the graphics alone. It has not yet been tried in Resolve.

[`plugins/resolve/`](plugins/resolve/) goes the other way: a script in Resolve's Scripts menu that writes the timeline's subtitle tracks and GOLF titles as GOLF documents, timed to the edit.

## Contributing

The draft lists its [open questions](spec/golf-0.1.md#open-questions), none at present, and the points already settled under [decisions](spec/golf-0.1.md#decisions); the [issues](https://github.com/dtucny/golf/issues) are the best place to start. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Licence

- The specification and other documentation (`spec/`, `README.md`, `CONTRIBUTING.md`) are licensed under [CC BY 4.0](LICENSE-CC-BY-4.0).
- Code and examples (`crates/`, `plugins/`, `scripts/`, `examples/`) are licensed under either the [MIT licence](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE), at your option.
- The Inter fonts in `examples/fonts/` are by The Inter Project Authors, unmodified from [Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1), and licensed under the [SIL Open Font License 1.1](examples/fonts/LICENSE.txt).
