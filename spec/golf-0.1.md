# GOLF: Graphics Overlaid Layer Format

Draft specification v0.1 · 12 December 2026 · Editor: Dan

## Abstract

GOLF is an open format for timed vector graphics, text and images that a player renders on top of video, instead of burning them into the picture. A `.gol` file keeps titles, captions, lower thirds and motion graphics as real text and vectors, synchronised frame-accurately to the video's timeline.

This is a working draft (v0.1). Element names, attribute names and the namespace are provisional.

**Goals**

- Graphics stay sharp at any video bitrate and resolution, and never pass through a lossy video encode.
- One overlay file serves several aspect ratios (16:9, 9:16, 1:1) through anchors and safe areas.
- Text stays text: translatable, searchable, readable by screen readers, and swappable per language without re-rendering video.
- Rendering is deterministic: the same file looks the same in every conforming player.
- Editors can export it and players can render it with a small, implementable feature set.

**Non-goals for v0.1**

- Replacing subtitle formats for plain dialogue captions. GOLF can carry captions, but TTML/IMSC and WebVTT remain the right choice for simple subtitles.
- A full SVG 1.1 or CSS implementation. GOLF defines a strict subset (see Graphics profile).
- Requiring interactivity. GOLF will support links, to a web address or to a time in the video, as an optional feature that players may choose not to implement; see Rendering and conformance. Polls, forms and other input handling are out of scope.

## Prior art

No existing format combines vector graphics, styled text and a frame-accurate video timeline in an open spec that editors export and players render. Each predecessor covers part of it.

| Format | What it does well | Why it is not enough |
| --- | --- | --- |
| ASS/SSA + libass | Styled, positioned, animated text rendered by the player; proven at scale | Text only; terse line syntax; no vectors beyond simple drawings |
| Lottie | Vector motion graphics exported from After Effects; renderers everywhere | No video time model; JSON tied to After Effects concepts |
| TTML / IMSC | Strict timing model and styling for broadcast subtitles | Deliberately limited graphics |
| WebVTT | Simple web captions | Plain text, minimal styling |
| SMIL | Timed layout and animation over video, in XML | Broad scope, little player support today |
| MPEG-4 BIFS / LASeR | Vector scenes carried alongside video | Too complex; never widely implemented |
| Burned-in graphics | Plays everywhere | Lossy re-encoding, fixed language, fixed aspect, not searchable |

GOLF borrows the timing rigour of TTML, the player-side rendering of ASS, and a strict SVG subset for vectors. It deliberately keeps scope small, which is the lesson from SMIL and BIFS.

## Core concepts

A GOLF document is a timeline of layers that a player draws over video after decoding. The player evaluates the document at each frame's timestamp, so graphics are drawn fresh at display resolution and never pass through a video encoder.

- **Document:** one `.gol` file, written as XML or as JSON, with a `head` of shared resources and a `body` of timed layers.
- **Layer:** a timed compositing plane. Higher `z` draws on top; layers touch the video's pixels only at compositing.
- **Item:** something visible inside a layer: text, inline SVG, an image, or an instance of a definition. Groups give items a shared transform and timing.
- **Timeline:** every layer and item has an interval in media time. A child's times are relative to its parent.
- **Canvas:** the resolution-independent coordinate space for all positions.

```mermaid
flowchart LR
  subgraph DOC["GOLF document"]
    direction TB
    HEAD["<b>head</b><br/>canvas and regions<br/>fonts, styles, defs<br/>strings and variants"]
    BODY["<b>body</b><br/>layers: timing, z-order<br/>groups and transforms<br/>text, svg, image, use"]
  end
  subgraph REN["Renderer, every frame"]
    direction TB
    S1["1 Resolve time at PTS"] --> S2["2 Choose variant"] --> S3["3 Lay out text"] --> S4["4 Rasterise at full res"] --> S5["5 Composite onto frame"]
  end
  DEC["<b>Video decoder</b><br/>decoded frame and PTS"]
  OUT["<b>Displayed frame</b><br/>video plus sharp overlay"]
  DOC --> REN
  DEC --> REN
  REN --> OUT
```

*GOLF rendering path: the player draws the overlay onto each decoded frame.*

The document is parsed once; the five renderer steps run for every frame, using the decoder's timestamp to decide what is visible.

## Timing model

All times are media time: the presentation timestamp of the video, not wall-clock time. A renderer evaluates the document at each frame's timestamp and composites the result onto that frame.

**Frame rate.** The root declares the reference frame rate as a rational, such as `frameRate="24000/1001"` or `frameRate="25"`. It is used to resolve frame counts and timecode, never to drop or duplicate frames.

**Time values.** Every time attribute accepts one of four forms:

| Form | Example | Meaning |
| --- | --- | --- |
| Seconds | `12.5s` | Decimal seconds |
| Rational seconds | `12012/1001s` | Exact rational seconds; preferred for NTSC rates |
| Frames | `300f` | Frame count at the declared frame rate |
| Timecode | `00:00:12:15` | SMPTE timecode; `;` before frames marks drop-frame |

**Intervals.** Layers and items carry `begin`, and either `end` or `dur`. An item's times are relative to its parent layer's `begin`. Omitted `end` means "until the parent ends".

**Waiting.** `begin="indefinite"` on a layer, group or item keeps it and everything inside it off the timeline: it is never visible. On an `animate`, `keyframes` or `track` it means the animation never runs, and the element looks as it would without it. Either waits for a live update to give it a time (see Live updates); in a document that gets no updates, it stays as it is.

**Evaluation rule.** An item is visible on a frame when `begin <= pts < end`, using exact rational arithmetic. Animations are sampled at the frame's PTS, so a renderer never interpolates between frames on its own.

**Offset.** The root `timeOffset` attribute shifts the whole document against the video, for overlays authored against a different start point (for example a 01:00:00:00 edit timecode).

## Coordinate system

GOLF positions everything in a resolution-independent design canvas that the renderer maps onto the video's display rectangle. A file authored at 1920 × 1080 renders identically over 4K or 8K video.

**Canvas.** The root `<canvas>` element declares a reference size, such as `width="1920" height="1080"`. Units are canvas units; the origin is top-left, x to the right, y down.

**Mapping.** The renderer scales the canvas uniformly to the video's display aspect, after applying the video's sample aspect ratio and any clean-aperture crop. The `fit` attribute controls aspect mismatch: `contain` (default), `cover` or `stretch`.

**Safe areas.** Two named regions are predefined, following SMPTE ST 2046-1: `action-safe` (93% of width and height) and `title-safe` (90%). Authors may define more with `<region id x y width height>`.

**Anchors.** Any layer or item may set `anchor` to a point on a region (`top-left`, `top`, `top-right`, `left`, `centre`, `right`, `bottom-left`, `bottom`, `bottom-right`) plus an offset. Anchored content moves with its region when the canvas aspect changes, rather than staying at fixed coordinates.

**Aspect variants.** A `<variant aspect="9:16">` block overrides canvas size, regions and selected attributes by id. One file can then serve a 16:9 master and a 9:16 vertical crop, with lower thirds re-anchored instead of cut off. This is a key advantage over burned-in graphics.

## Element reference

The namespace is `urn:x-golf:0.1` until a permanent one is chosen. The root is `<golf>`, holding one `<head>` and one `<body>`.

| Element | Parent | Purpose | Key attributes |
| --- | --- | --- | --- |
| `golf` | (root) | Document root | `version`, `frameRate`, `timeOffset`, `xml:lang`, `profile` |
| `head` | `golf` | Resources and definitions | (none) |
| `meta` | `head` | Title, author, rights, generator | `name`, `content` |
| `canvas` | `head` | Reference size and mapping | `width`, `height`, `fit` |
| `region` | `canvas` | Named area for anchoring | `id`, `x`, `y`, `width`, `height` |
| `font` | `head` | Embedded font | `id`, `family`, `weight`, `style`, `src` |
| `style` | `head` | Reusable set of presentation attributes | `id`, any presentation attribute |
| `defs` | `head` | Reusable graphics, referenced by `use` | (none) |
| `strings` | `head` | Localised text table for one language | `xml:lang` |
| `s` | `strings` | One localised string | `key` |
| `variant` | `head` | Overrides for another aspect ratio | `aspect`, then `<set ref attr value>` children |
| `set` | `variant`, `strings`, `update` | Replaces one attribute of the element or animation whose `id` is `ref`; `ref="canvas"` is the canvas | `ref`, `attr`, `value` |
| `body` | `golf` | Timeline content | (none) |
| `layer` | `body` | Timed compositing layer | `id`, `z`, `begin`, `end`/`dur`, `opacity`, `blend`, `anchor`, `link`, `hoverStyle`, transform, `pin` |
| `group` | `layer`, `group` | Groups items for a shared transform or timing | `id`, `begin`, `end`/`dur`, `transform`, `origin`, `pin`, `pinBox`, `opacity`, `link`, `hoverStyle` |
| `text` | `layer`, `group` | A run or block of text | `id`, `key` or inline text, `style`, `x`, `y`, `width`, `align`, `fit`, `box`, `role`, `alt` |
| `svg` | `layer`, `group` | Inline vector graphic in the SVG profile | standard SVG attributes within the profile |
| `image` | `layer`, `group` | Raster image | `src`, `x`, `y`, `width`, `height`, `alt` |
| `use` | `layer`, `group` | Instance of a `defs` graphic | `href`, `x`, `y`, `transform` |
| `animate` | any visual element | Tween one attribute | `id`, `attr`, `from`, `to`, `begin`, `dur`, `ease`, `repeat` |
| `keyframes` | any visual element | Multi-point animation of one attribute | `id`, `attr`, `ease`; children `<k t value ease>` |
| `track` | any visual element | A transform sampled at every frame, as a motion tracker writes it | `id`, `values`, `kind`, `begin`, `rate`, `repeat` |
| `update` | (root of an update), `updates` | A live update: what changes in a document already sent, and from when (see Live updates) | `at`, `reset`; children `<s key>` and `<set>` |
| `updates` | (root) | Several updates in one file | (none) |

**Transforms.** The `transform` attribute takes SVG transform syntax (`translate`, `scale`, `rotate`, `skewX`, `skewY`, `matrix`). The `origin` attribute sets the pivot, either in canvas units or as a keyword (`centre`).

**Corner pin.** A transform keeps parallel lines parallel, so it cannot put a graphic on a wall or a screen that the camera sees from an angle. `pin` can: it names the four points that the corners of an element's box go to, and the element is drawn as a flat picture looks with its corners there.

```xml-fragment
<group pin="300 200  1500 330  1460 860  340 930" pinBox="0 0 1600 900">
  <image src="slides/3.png" x="0" y="0" width="1600" height="900" alt="Slide 3: results"/>
</group>
```

- `pin` is eight numbers, separated by white space or commas: the x and y of where the box's top-left, top-right, bottom-right and bottom-left corners go, in that order. The points are in the coordinates of what the element is inside, as its `x` and `y` would be: canvas units for an item in a layer with no transform.
- `pinBox` is the box that is pinned, as `x y width height` in the element's own coordinates. Without it the box is the one round what the element draws: the area of an `svg` or `image`, the glyphs of a `text` with its plate, or everything in a group. Give `pinBox` whenever the content can change size, as text does from one language to the next, or the pin will stretch whatever is there to fill the four points.
- The picture is the projective map of the flat one: the map that takes the box's corners to the four points and keeps straight lines straight. The middle of the box lands where the diagonals of the four points cross, not half way between them, which is what makes the far side look far.
- Only what is inside the box is drawn. A shadow or an outline that reaches beyond it is cut off at its edge; make the box larger to keep it.
- The element's `opacity` and `blend` apply to the pinned picture. Its `filter` applies to the flat one, before it is pinned, and so does everything inside it, a `backdrop` filter included: a `backdrop` in a pinned element has no picture under it and draws its colour alone.
- A pinned element is placed by its pin. Its own `anchor`, `transform` and `origin` have no effect; the transforms of what it is inside apply to the four points as they do to anything else.
- The four points must be the corners of a convex shape, which is all a flat rectangle can look like. For any other four points, a bow tie or three in a line, the element is not drawn. The corners may run either way round: anticlockwise, the picture is seen from behind, mirrored.
- `pin` is a presentation attribute. It can be animated: two pins are interpolated corner by corner, number by number. A `track` of kind `corner-pin` carries one pin for each frame, which is what a planar tracker writes (see Tracks).
- A link on a pinned element is followed from the four points, and a link inside one from where the pin shows it.
- A corner pin needs the `full` profile.

**Spelling.** Names and keywords use English spelling, which is the primary form: `colourSpace`, `centre`, and `colour` wherever it appears in a name. The American spelling (`colorSpace`, `center`, `color`) is an accepted alternative that readers must treat as identical. Tools that write GOLF should emit the English form.

**Easing.** `ease` takes `linear`, `in`, `out`, `in-out`, `step-start`, `step-end` or `cubic-bezier(x1,y1,x2,y2)`, matching CSS definitions.

**Tracks.** A `track` attaches an item to something that moves in the video. It carries one sample for each frame, which is what a motion tracker produces, in one attribute instead of one element for each frame:

```xml-fragment
<track begin="120f" kind="translate" values="812,340 815,338 819,335 824,331"/>
```

- `values` holds the samples, separated by white space. A sample is a fixed count of numbers separated by commas, with no white space inside it. There must be at least two samples.
- `kind` says what the numbers of a sample are:

  | `kind` | Numbers in a sample | The transform it stands for |
  | --- | --- | --- |
  | `translate` (default) | `x,y` | `translate(x, y)` |
  | `translate-scale-rotate` | `x,y,scale,degrees` | `translate(x, y) rotate(degrees) scale(scale)` |
  | `matrix` | `a,b,c,d,e,f` | `matrix(a, b, c, d, e, f)` |
  | `corner-pin` | `x1,y1,x2,y2,x3,y3,x4,y4` | The `pin` with those four points (see Corner pin) |

- The first sample is at `begin`, which is relative to the element as in `animate` and defaults to 0. Each sample after it is one frame later. The frame is one at the document's `frameRate`, or at the track's own `rate` when the tracked footage ran at a different rate; `rate` takes the same rational form as `frameRate`.
- A track animates `transform` and nothing else, or `pin` and nothing else when its kind is `corner-pin`, so `attr` may be omitted. It takes no `ease`.

A track means exactly what a `keyframes` element on the same attribute means that has one `<k>` for each sample, at that sample's time, with linear easing. Everything else follows from that: before the first sample the track has no effect, after the last the item keeps the last sample's transform, a frame that falls between two samples takes the straight line between them, and `repeat` works as it does for `keyframes`. A rotation is interpolated as a number, so a tracker should write angles that run on past 360 instead of wrapping to 0.

**Links.** A layer, group or item may carry `link`, which says where following it takes the viewer. It takes one of three forms:

| Form | Example | Following it |
| --- | --- | --- |
| A web address | `link="https://example.org/parts"` | Opens the address. Only `https` and `http` addresses are links |
| A time | `link="#t=00:12:30:00"` | Seeks the video to that time. The time is a document time in any of the four forms, as `begin` on a layer is, so `timeOffset` applies to it |
| An element | `link="#chapter-2"` | Seeks the video to the moment the layer, group or item with that id begins |

```xml-fragment
<layer id="chapter-2" begin="00:12:30:00" dur="5s">…</layer>
<text link="#chapter-2" x="96" y="200">2. Setting the float height</text>
```

- A chapter is any layer, group or item with an `id`: a list of chapters is a list of text items that link to them. GOLF defines no separate chapter element.
- The place a viewer follows a link from is the box round what the item draws, carried through its transforms. For a group it is the box round everything in the group. The gaps between letters are part of a text item's box, and so is the plate behind it, with its padding, when it has a `box`: a button is followed from anywhere on it. With `boxFit="lines"` it is the box round all the lines' plates.
- An item can be followed only while it is on screen and its opacity, and that of everything it is inside, is above zero. Where two linked items overlap, the one drawn later is followed; a linked item inside a linked group is followed in preference to the group.
- `link` is not a presentation attribute: it has no effect on a `style` or inside `defs`, and it cannot be animated.
- `hoverStyle` names a `style` to draw a link with while the viewer points at it or has the focus on it, so that a link can show it is one:

  ```xml
  <style id="chapter" fill="#FFFFFF" hoverStyle="chapter-hot"/>
  <style id="chapter-hot" fill="#FFD23F" box="#000000CC"/>
  <text style="chapter" link="#chapter-2" x="96" y="200">2. Setting the float height</text>
  ```

  - While a link is pointed at, each attribute its hover style sets replaces the item's value for that attribute, whether that came from the item, its `style` or an animation. Attributes the hover style does not set are untouched. The change is immediate: there is no transition.
  - It applies to the linked element and to everything inside it that is not a link of its own, each drawn with its own `hoverStyle` if it has one. So a linked group can recolour its text and leave its plate alone.
  - `hoverStyle` may be written on the element or on its `style`. It cannot be animated, it has no effect inside `defs`, and it has no effect on an element that neither has a `link` nor is inside one.
  - The place a link is followed from is worked out without hover styles, so one that moves or resizes an item does not move the link out from under the pointer. A plate that only the hover style gives an item is, for the same reason, not part of that place.
  - Without `hoverStyle` a link is drawn the same whether or not it is pointed at.
- A link does nothing by itself. See Interactivity under Rendering and conformance for what a player does with it.

**Blend modes.** `blend` takes `normal` (default), `multiply`, `screen`, `overlay`, `darken`, `lighten` or `add`, composited in linear light (see Graphics profile).

**Roles.** `role` on `text` tells players and tools what the text is for: `title`, `lower-third`, `caption`, `label`, `credit` or `decoration`. Players may let viewers hide roles (for example captions), and search tools may index them.

## Graphics profile

Deterministic rendering is the hardest requirement and the one previous formats failed on. GOLF therefore defines a strict subset and leaves nothing to the renderer's discretion.

**SVG subset.** Inline `<svg>` may use only: `path`, `rect`, `circle`, `ellipse`, `line`, `polyline`, `polygon`, `g`, `linearGradient`, `radialGradient`, `clipPath` and `mask`. Not allowed: `script`, `foreignObject`, CSS stylesheets, SMIL animation inside SVG (use GOLF `animate` instead), external references and `filter` (filters are defined by GOLF, below).

**Filters.** The `filter` attribute takes one or more of four filters, separated by white space, or `none`. The list is closed, and each filter has an exact definition. Lengths are in canvas units.

| Filter | What it draws |
| --- | --- |
| `shadow(dx, dy, blur, colour)` | The item's shape in `colour`, moved by `dx` and `dy`, blurred by `blur`, under the item. A `blur` of 0 gives a hard shadow. A glow is a shadow that is not moved: `shadow(0, 0, blur, colour)` |
| `outline(width, colour)` | Every point within `width` of the item's shape, in `colour`, under the item, so corners are round. The outline is as strong under a faint part of the item as under a solid one |
| `blur(radius)` | The item itself, blurred by `radius` |
| `backdrop(radius, colour)` | Frosted glass: the picture under the item, blurred by `radius`, with `colour` over it, both only within the item's shape. The item gives the shape and is not itself drawn |

- **The shape** of an item is its alpha: everything it draws, children included. For `shadow`, a part that is half transparent casts half the shadow. For `outline`, the shape is everywhere the item's alpha is above zero, and the alpha along an anti-aliased edge says where within the pixel the edge lies.
- **The picture under an item** is the video and everything drawn before the item. Where the item is inside a layer or group that is composited as a whole, which is one with an `opacity`, a `filter` or a `blend`, it is everything drawn before that layer or group. So a plate inside a group that fades in goes from sharp to frosted as the group appears. Beyond the edge of the frame, the picture's edge repeats.
- **Order.** Filters apply in the order written, each to the picture the one before it left. `outline(3, #000000) shadow(0, 4, 8, #00000099)` gives outlined text whose shadow is the shadow of the outline; the other order would outline the text together with its shadow. A filter after `backdrop` works on the glass: `backdrop(40, #1E293B80) shadow(0, 6, 24, #00000066)` is a frosted plate that casts a shadow.
- **Blur.** A blur is a Gaussian with a standard deviation of half the blur, in `shadow`, `blur` and `backdrop`. Measured in output pixels, a standard deviation under 2 is the Gaussian itself. From 2 up it is three box blurs in a row, of the widths SVG 1.1 gives for `feGaussianBlur`, which is within a few parts in a hundred of the Gaussian and costs the same at any width. Every renderer uses the boxes, so that they agree.

**Filter tiers.** A filter never raises the profile a document needs. Each profile instead has filters its players must draw exactly as written, and a fallback for the rest:

| Filter | `core` | `vector` | `full` |
| --- | --- | --- | --- |
| `outline` | As written | As written | As written |
| `shadow` with a blur up to the cap | As written | As written | As written |
| `shadow` with a blur above the cap | Drawn with a blur of the cap | As written | As written |
| `blur` | The item is drawn without it | As written | As written |
| `backdrop` | The colour alone, with what is under it left sharp | The same as `core` | As written |

`backdrop` is the one filter that reads the video, which a player that draws the overlay on a plane of its own cannot do: a subtitle renderer, or a television's graphics plane. Such a player draws the fallback whatever else it supports, and so does not meet the `full` profile. The fallback is what `backdrop(0, colour)` draws: a tinted plate. An author should choose a colour that keeps the text over it readable without the blur.

The cap is 1/90 of the canvas height: 12 on a 1080-unit canvas (see Decisions). An animated filter is judged at each value it takes. A validator warns when a document's declared profile would draw a fallback, and says which.

The fallback is a rule, not a licence: two players of the same profile draw the same picture. It exists so that one soft shadow cannot make a whole document unplayable on a television.

**Text layout.**

- Fonts must be embedded (`<font src>`, OpenType or WOFF2). Strict mode forbids system font fallback; a missing glyph renders as the font's .notdef glyph.
- Shaping follows OpenType rules as implemented by HarfBuzz, including complex scripts and right-to-left text. Line breaking follows Unicode UAX #14.
- White space in text collapses: the character data directly inside an element is joined in order, each run of white space becomes one space, and the ends are trimmed. This applies to `text` and to `s`, in both serialisations.
- `width` enables wrapping; without it, text is a single line. `fit="shrink"` scales a block down until it fits its box, never up.
- Text is rendered as filled outlines at the final scale, not as pre-rasterised bitmaps.

**A box behind text.** `box` on a `text`, or on its style, draws a plate behind the text, sized to the text as it is set. It follows the text when a translation is longer or a line wraps differently, which a separate rectangle cannot do. It is in the `core` profile.

| Attribute | Value | Default |
| --- | --- | --- |
| `box` | The plate's colour. Without it there is no plate | (none) |
| `boxFit` | `block`: one rectangle round all the lines. `lines`: a rectangle for each line, as wide as that line | `block` |
| `boxPadding` | How far the plate reaches beyond the text: one number for every side, or two, down then across | `0` |
| `boxRadius` | The radius of the plate's corners, held to half the shorter side of a rectangle | `0` |

- A line's rectangle runs across from the start of the line to the end of its advance, and down from the font's ascent above the baseline to its descent below, with half the font's line gap added above and below. The rectangles of two lines therefore meet exactly.
- With `lines`, the rectangles are one shape: where they touch or their padding overlaps, a colour that is partly transparent is not laid twice.
- The plate is drawn under the glyphs and is part of the item. A `filter` on the text sees the plate and the glyphs as one shape, so a shadow is the plate's shadow, and `opacity` fades both together.
- Text that draws nothing has no plate.

**Colour.**

- Colours are sRGB by default. The root `colourSpace` attribute may declare `rec709`, `rec2020`, `rec2020-pq` or `rec2020-hlg` to match HDR video.
- In HDR, graphics white maps to 203 cd/m² by default, following ITU-R BT.2408. Authors can override it with `graphicsWhite`.
- Compositing and blending happen in linear light, with premultiplied alpha. Anti-aliasing uses analytic coverage, not multisampling, so output does not depend on GPU sample patterns.

## Localisation and accessibility

Because overlay text is never burned in, one video master can ship in any number of languages by swapping string tables. This is likely GOLF's strongest commercial argument.

**String tables.** A `text` element with a `key` takes its content from the `<strings>` table matching the player's selected language, falling back to the root `xml:lang`. Inline text acts as the final fallback.

**Layout per language.** Translated text is often longer. Authors should give localisable text a `width` and `fit="shrink"`, and may override position or size per language with `<set>` inside a `<strings>` block.

**Accessibility.**

- Every `image` and `svg` that carries meaning should have an `alt` attribute. Purely decorative items take `role="decoration"` and no `alt`.
- Players should expose visible text and alt text to the platform's accessibility API as it appears, so screen readers can announce on-screen titles and labels.
- Players should honour reduced-motion settings by jumping animations to their end state.

**Search.** Tools can extract all visible text with timestamps directly from the file, without OCR. Platforms could use this to index on-screen text and to generate chapter markers from `title` roles.

## Packaging

GOLF has three packaging forms: a plain document for authoring, a zip bundle for exchange, and a track inside the video container for distribution. A plain document has two serialisations, XML and JSON, which carry the same content.

| Form | Extension | Media type (provisional) | Use |
| --- | --- | --- | --- |
| Plain document, XML | `.gol` or `.golx` | `application/vnd.golf+xml` | Authoring and editing; resources referenced by relative path |
| Plain document, JSON | `.golj` | `application/vnd.golf+json` | The same document for JSON tooling; resources referenced by relative path |
| Bundle | `.golz` | `application/vnd.golf+zip` | Exchange; document plus fonts and images in one file |
| Track in MKV | (inside `.mkv`) | codec ID `S_GOLF` | Distribution; resources as Matroska attachments |
| Track in MP4 | (inside `.mp4`) | sample entry `golf` | Distribution; resources in a meta box |

**Serialisations.** XML is the default: a `.gol` file is XML. Authors who want the name to say which serialisation a file uses can name it `.golx` for XML or `.golj` for JSON. The JSON serialisation is a lossless mapping of the XML one, so a document converts in either direction without change (see JSON serialisation). The rest of this specification describes documents in their XML form; everything it says applies to both.

**Bundle layout.** A `.golz` is a zip file whose first entry is an uncompressed `mimetype` file, as in EPUB and ODF, so the type can be detected from the first bytes. The document is `overlay.gol` (or `overlay.golx` or `overlay.golj`) at the root, with `fonts/` and `images/` folders beside it.

**Track carriage.** Three modes:

1. **Whole-document mode.** The whole `.gol` document is one sample covering the full duration. Simple, and suitable for files under a few megabytes.
2. **Segmented mode.** The document is split into self-contained documents, one per segment (for example 2–6 seconds, aligned with video segments). Each sample repeats the `head` resources it needs. It suits adaptive streaming (DASH, HLS) of a programme whose graphics are known when each segment is made.
3. **Live mode.** The document is sent once, as the track's set-up data, and each sample is one live update (see Live updates). It suits graphics driven by events as they happen, such as scores and tickers, and it does not repeat the `head`.

**Sidecar use.** A player finding `name.gol`, `name.golx`, `name.golj` or `name.golz` next to `name.mp4` should load it automatically, as players do with subtitle files.

## Live updates

Some graphics are not known when the document is written: a score, a clock, a ticker, the name of whoever is speaking. For these the document is a template. It is sent once, with everything that might be shown already in it, and small **updates** then change its strings and attributes as things happen. A document never fetches anything itself; updates are pushed to it.

```xml-fragment
<update xmlns="urn:x-golf:0.1" at="00:12:03:10">
  <s key="home-score">1</s>
  <s key="lt-name">Ana Cruz</s>
  <s key="lt-note" xml:lang="fil">Gol, ika-12 minuto</s>
  <set ref="lower" attr="begin" value="now"/>
</update>
```

**What an update holds.** An `update` element in the GOLF namespace, with any number of `s` and `set` children:

- `<s key="…">text</s>` gives a string key its text, as an entry in a `strings` table does. With `xml:lang` it is the text for that language; without, it is the text for every language, which is what a score or a name wants.
- `<set ref="…" attr="…" value="…"/>` replaces one attribute of the element or animation with that `id`, as in a `variant`. It applies after the sets of the aspect variant and the language.

An update cannot add or remove an element. Everything that may appear is in the template, and what is not on screen yet waits with `begin="indefinite"` (see Timing model). Nor can it change an `id`, the canvas, a region or a font, or bring in a resource: the `src` of an image can be set only to an image the template already uses, so a template that swaps between pictures holds them all, in `defs` if nowhere else.

**When it holds.** An update holds from a time on, in the document's own time, the time a layer's `begin` is in. `at` gives the time, in any of the forms a time takes. An update with no `at` takes its time from what delivers it: the presentation time of the sample that carries it, or the frame on screen when a host pushes it.

The document at a time is the template with every update at or before that time applied, in order of time; updates for the same time apply in the order they arrived. So the picture of a frame depends on the template, the updates up to its time, and nothing else: not on when an update arrived, nor on the order updates for different times came in. A player that keeps its updates draws an earlier frame, after a seek back, as it was drawn the first time.

**`now`.** In an update, the value of a `begin` or an `end` may be `now`, or `now+` and a duration such as `now+12f`. It stands for the update's own time, counted from wherever that attribute counts from: the start of the document for a layer, the `begin` of what it is inside for an item, the `begin` of its element for an animation. This is how a waiting graphic is brought on and taken off without the sender working out times:

```xml-fragment
<layer id="lower" begin="indefinite">
  …
  <animate attr="opacity" from="0" to="1" dur="10f"/>
  <animate id="lower-out" attr="opacity" to="0" begin="indefinite" dur="10f"/>
</layer>
```

```xml-fragment
<update><set ref="lower" attr="begin" value="now"/></update>

<update>
  <set ref="lower-out" attr="begin" value="now"/>
  <set ref="lower" attr="end" value="now+10f"/>
</update>
```

The first update starts the layer, and its opening animation with it. The second starts the closing animation and ends the layer when that has run. Every `now` in an update is read against the document as it was before that update.

**Reset.** An update with `reset="true"` first puts back everything earlier updates set, so that the document is the template again, and then applies. It therefore holds the whole state: a player that has the template and a reset update needs no update from before it. That is how a viewer joins part-way: whatever delivers updates sends a reset update, holding every value in force, wherever a viewer can join. A player may forget the updates before a reset once it can no longer seek to before it.

**Refusal.** A player applies the whole of an update or none of it. It refuses an update that names an `id` the document lacks, changes what an update may not, or leaves a document that would not be valid, which includes one that needs more than its declared profile. A refused update changes nothing, and the player reports it where it can; the picture carries on from the updates it has.

**In a track.** In live mode (see Packaging) the template is the track's set-up data and every sample is one update, as UTF-8 text in either serialisation. The update takes its time from the sample and has no `at`.

| Container | Template | Updates | Where a viewer can join |
| --- | --- | --- | --- |
| MKV | `CodecPrivate` of the `S_GOLF` track; resources as attachments | One block for each update | A block marked as a keyframe is a reset update |
| MP4, including fragmented MP4 for DASH and HLS | The `golf` sample entry, so in the initialisation segment; resources in a meta box | One sample for each update | A sync sample is a reset update; every segment starts with one |

Where nothing has been set, the reset update at a join point is empty: `<update reset="true"/>`. A new template is a new track, or a new initialisation segment.

**From a host.** A player may also take updates from the program it is part of, such as a script on the page that holds a web player, which may have them from a WebSocket or from timed metadata in the stream. Such a player offers one operation, taking an update, and applies it as it would one from a track. An update pushed with no `at` holds from the frame on screen when it arrives, so it is as prompt as the delivery and no more exact; a host that needs a change on a given frame gives `at`. The host sees to joining: when a player starts, the host sends it a reset update with the values in force.

**As a file.** Updates can be kept in a file, for a recording of a live programme or for testing a template: an `updates` element in the GOLF namespace holding `update` elements, each with `at`. This specification gives such a file no extension or media type.

**Serialisations.** An update has the same two serialisations as a document, by the same rule (see JSON serialisation): the root object is the `update` or `updates` element.

The template [`examples/live-score.gol`](../examples/live-score.gol) and the updates of one match in [`examples/live-score-updates.xml`](../examples/live-score-updates.xml) show a score in the corner and a lower third that comes on for a goal.

## JSON serialisation

A `.golj` file carries the same document as a `.gol` file: the same elements, attributes and text, in the same order. Every element becomes one JSON object, by one rule, so a tool needs no knowledge of GOLF's elements to convert a document.

**The element object.** An element is a JSON object with these members and no others:

| Member | Value | When present |
| --- | --- | --- |
| `element` | The element's name, a string | Always |
| `namespace` | `urn:x-golf:0.1`, a string | On the root only, where it is required |
| `attrs` | An object with one member for each attribute. Every value is a string, exactly as the XML attribute would hold it: `"width": "1920"`, never `"width": 1920` | When the element has attributes |
| `text` | The element's text, a string, with white space collapsed as Text layout defines | When the element has text |
| `children` | An array of the element's child elements, in document order | When the element has children |

The document is the object for the root `golf` element. The file is UTF-8.

```json
{
  "element": "text",
  "attrs": { "id": "t-title", "key": "title", "style": "title", "role": "title" },
  "text": "Rebuilding the carburettor",
  "children": [
    { "element": "animate", "attrs": { "attr": "opacity", "from": "0", "to": "1", "dur": "12f", "ease": "out" } }
  ]
}
```

The whole example file in this form is [`examples/workshop-vlog.golj`](../examples/workshop-vlog.golj).

**Mixed content.** A `text` element can hold both characters and `animate` children. The characters are one string however the children are placed among them, so `text` holds that string and `children` holds the animations. Converted to XML, the text is written first and the children after it.

**Names.** An attribute keeps its XML name, including `xml:lang`. Namespaces have no other form in JSON: every element is identified by its local name, and an element inside `svg` is the same element whether the XML wrote it in the GOLF namespace or the SVG one. A document that uses any other namespace, on an element or an attribute, has no JSON form. The American spellings are accepted in JSON as they are in XML.

**What is carried.** Elements, their attributes, their text and the order of their children. Comments, processing instructions, the order of attributes and the layout of the file are not part of a document, and conversion does not keep them. Converting a document to the other serialisation and back gives a document that no reader can tell from the original.

**Strictness.** A reader rejects a JSON document that is not well-formed, that repeats a member name in one object, that has a member this section does not define, or that gives a member a value of the wrong type. It also rejects a name or a character that XML 1.0 cannot carry, so that every JSON document has an XML form.

**Telling them apart.** A JSON document starts with `{`, after any white space, and an XML document never does. A reader given a document without a file name or media type uses that to choose.

## Rendering and conformance

A conforming renderer produces output within a defined tolerance of the reference renderer for every test file in its profile. Conformance is measured, not claimed.

**Profiles.** The root `profile` attribute declares the minimum a renderer must support to show the file correctly.

| Profile | Adds | Target players |
| --- | --- | --- |
| `core` | Text with its `box`, images, layers, transforms, opacity, `animate`, `keyframes`, `track`, anchors, string tables, `outline`, and `shadow` up to the blur cap | Any player, including TVs and set-top boxes |
| `vector` | Inline SVG subset, gradients, `use`/`defs`, `shadow` of any blur, `blur` | Desktop, mobile and web players |
| `full` | Clip paths, masks, blend modes other than `normal`, corner pins, HDR colour spaces, `backdrop` | Editing tools and high-end players |

**Interactivity.** Interactive features are optional in every profile. A player may choose not to implement them, and a document must still render correctly, as a non-interactive overlay, in a player that ignores them. Interactivity means links and nothing more: an item may link to a web address or to a time in the video, such as the start of a chapter (see Links in the Element reference). GOLF does not define polls, forms or any other way to collect input.

A player that implements links:

- Follows a link only when the viewer acts on it: a click, a tap, or a press of the select key while it has the focus. Nothing in a document can follow a link by itself.
- Lets a viewer without a pointer reach every link on screen, in the order the items are drawn, and shows which one has the focus.
- Draws the link under the pointer, or the one with the focus, with its `hoverStyle`. At most one link is drawn this way at a time; if both a pointer and a focus exist, it is the one the viewer used last. Anything more the player does to show the focus or the pointer, such as a focus ring or a hand cursor, is its own choice and is not part of the rendered picture.
- Seeks the video for a time or an element link, and hands a web address to the platform to open. It may show the address first, ask the viewer to confirm, or refuse to open addresses at all, as a player on a television might.
- Exposes each link to the platform's accessibility API as a link, named by the item's `alt` or its text.

The picture of a frame depends on the time and on which link, if any, is pointed at, and on nothing else about the viewer's input. A player that ignores links, and any player while no link is pointed at, draws every frame with no hover styles; conformance tests are rendered that way unless a test names the link pointed at.

**Renderer requirements.**

- Evaluate the document at each output frame's presentation timestamp, using exact rational time.
- Render at the video's display resolution, not the canvas size, so graphics stay sharp on 4K and 8K.
- Composite after decoding and after any video scaling, so graphics never pass through a video encoder.
- A renderer that cannot support a file's declared profile shows nothing rather than a partial render, and reports why. Filters are the one exception: they never raise a file's profile, and a renderer draws the fallback its profile defines (see Filter tiers in Graphics profile).

**Three steps of delivery.** A video with graphics can reach a viewer in three ways, each better than the one before:

| Step | What the viewer gets | What it costs |
| --- | --- | --- |
| 1. One burned-in copy | The graphics in the picture, in one language and one aspect ratio. Without GOLF this is the only choice | Every other language or shape is a new edit and a new render, and the copies drift apart |
| 2. Burned-in copies made from one overlay | A copy per language and aspect ratio, each rendered from the same `.gol` file over the same clean video, so they agree | The graphics still pass through a video encode, and each copy is a whole video to store and serve |
| 3. The overlay drawn by the player | One clean video and one overlay, drawn at the screen's own resolution in the viewer's language | The player must support GOLF and have the processing power to draw it |

Step 3 is what the format is for. Step 2 is its fallback, not a rival: a service that sends the overlay to players that can draw it sends a burned-in copy to a player that does not support GOLF, or whose processor cannot draw the overlay in time. Both come from the same file, so a viewer sees the same graphics either way.

**Burn-in mode.** A renderer may therefore also composite the overlay into the video. That is the only point where GOLF content passes through a lossy encode, and it happens once, at the end of the chain.

**Test suite.** Each test is a `.gol` file, a short reference video and expected output frames from the reference renderer. A test of live updates adds a file of updates, each with `at`. A frame passes when every pixel is within ±2 code values (8-bit) of the reference, which allows for anti-aliasing rounding differences.

## Example file

The example below, also kept as [`examples/workshop-vlog.gol`](../examples/workshop-vlog.gol), covers the main features in about 100 lines: a title card that fades in and out, a lower third that slides in from the left, an arrow callout, a Filipino string table and a 9:16 vertical variant. It declares the `vector` profile because it uses inline SVG.

Anchors take the form `region:point`, so `anchor="lower-band:top-left"` positions the layer's origin at the top-left of the `lower-band` region. In the 9:16 variant the region moves, and the lower third follows it without any change to the layer itself.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<golf xmlns="urn:x-golf:0.1" version="0.1" profile="vector"
      frameRate="24000/1001" xml:lang="en" colourSpace="rec709">
  <head>
    <meta name="title" content="Workshop vlog, episode 12"/>
    <canvas width="1920" height="1080" fit="contain">
      <region id="lower-band" x="96" y="820" width="1728" height="200"/>
    </canvas>
    <font id="body" family="Inter" weight="400" src="fonts/Inter-Regular.woff2"/>
    <font id="body-bold" family="Inter" weight="700" src="fonts/Inter-Bold.woff2"/>
    <style id="title" font="body-bold" size="120" fill="#FFFFFF"
           filter="shadow(0, 4, 12, #00000099)"/>
    <style id="lt-name" font="body-bold" size="56" fill="#FFFFFF"/>
    <style id="lt-role" font="body" size="36" fill="#D8DEE9"/>
    <style id="label" font="body-bold" size="40" fill="#F59E0B"/>
    <defs>
      <svg id="lt-bar" viewBox="0 0 900 140" width="900" height="140">
        <rect x="0" y="0" width="900" height="140" rx="12" fill="#1E293BE6"/>
        <rect x="0" y="0" width="10" height="140" fill="#F59E0B"/>
      </svg>
    </defs>
    <strings xml:lang="en">
      <s key="title">Rebuilding the carburettor</s>
      <s key="lt.name">Alex Rivera</s>
      <s key="lt.role">Workshop host</s>
      <s key="label.float">Float bowl</s>
    </strings>
    <strings xml:lang="fil">
      <s key="title">Pag-aayos ng carburettor</s>
      <s key="lt.role">Host ng workshop</s>
      <s key="label.float">Float bowl</s>
    </strings>
    <variant aspect="9:16">
      <set ref="canvas" attr="width" value="1080"/>
      <set ref="canvas" attr="height" value="1920"/>
      <set ref="lower-band" attr="x" value="60"/>
      <set ref="lower-band" attr="y" value="1480"/>
      <set ref="lower-band" attr="width" value="960"/>
      <set ref="t-title" attr="x" value="540"/>
      <set ref="t-title" attr="y" value="960"/>
      <set ref="t-title" attr="width" value="960"/>
      <set ref="callout" attr="transform" value="translate(-640, 500)"/>
    </variant>
  </head>
  <body>
    <layer id="title-card" z="10" begin="00:00:01:00" dur="4s">
      <text id="t-title" key="title" style="title" role="title"
            x="960" y="540" width="1600" align="centre" fit="shrink">Rebuilding the carburettor
        <animate attr="opacity" from="0" to="1" dur="12f" ease="out"/>
        <animate attr="opacity" from="1" to="0" begin="3.5s" dur="12f" ease="in"/>
      </text>
    </layer>
    <layer id="lower-third" z="20" begin="00:00:06:00" dur="6s"
           anchor="lower-band:top-left">
      <group id="lt">
        <keyframes attr="transform">
          <k t="0f" value="translate(-1000, 0)" ease="out"/>
          <k t="15f" value="translate(0, 0)"/>
          <k t="5.5s" value="translate(0, 0)" ease="in"/>
          <k t="6s" value="translate(-1000, 0)"/>
        </keyframes>
        <use href="#lt-bar" x="0" y="30"/>
        <text key="lt.name" style="lt-name" role="lower-third" x="40" y="95">Alex Rivera</text>
        <text key="lt.role" style="lt-role" role="lower-third" x="40" y="145">Workshop host</text>
      </group>
    </layer>
    <layer id="callout" z="30" begin="00:00:14:00" end="00:00:18:00">
      <svg x="1180" y="300" width="400" height="300" viewBox="0 0 400 300"
           alt="Arrow pointing to the float bowl">
        <path d="M20 280 C 120 200, 260 120, 360 40" stroke="#F59E0B"
              stroke-width="10" fill="none" stroke-linecap="round"/>
        <path d="M330 30 L372 34 L356 74 Z" fill="#F59E0B"/>
        <animate attr="opacity" from="0" to="1" dur="8f"/>
      </svg>
      <text key="label.float" style="label" role="label" x="1180" y="280">Float bowl</text>
    </layer>
  </body>
</golf>
```

A keyframe's `ease` applies to the segment that starts at that keyframe. The Filipino table omits `lt.name`, so the name falls back to the English string.

## Tooling roadmap

The spec only matters once a file can be authored, validated, rendered and played. The first milestone is a working path from an editor to a player, in this order:

1. **Schema and validator.** A RELAX NG schema plus a command-line validator (`golf check`) that also flags profile violations and missing fonts.
2. **Reference renderer.** A Rust library (`libgolf`) with a C API: XML parsing, the timing engine, text layout (rustybuzz or HarfBuzz for shaping), vector rendering (tiny-skia, as used by resvg) and linear-light compositing. Its output defines conformance.
3. **Burn-in and preview CLI.** `golf render` composites onto a video through ffmpeg, and `golf frame` renders a single PNG at a timestamp for test fixtures.
4. **Player integrations.** An ffmpeg filter (`-vf golf=overlay.gol`), an mpv plugin, and a web player that runs the renderer as WebAssembly over a `<video>` element.
5. **Authoring bridges.** A DaVinci Resolve export script that turns Text+ titles and Fusion shapes into GOLF layers, plus importers for ASS/SSA and Lottie, so existing work converts in.
6. **Muxing.** Tools to add a GOLF track to MKV and MP4, to split documents for segmented carriage, and to write updates as the samples of a live track.

## Decisions

These points were open in the first draft and are now settled.

| Question | Decision |
| --- | --- |
| XML or JSON | Both. XML is the default and the form `.gol` means; `.golx` and `.golj` name the XML and JSON serialisations explicitly (see Packaging). The mapping between them is defined (see JSON serialisation). |
| Spelling of names | English is primary; American spelling is an accepted alternative (see Element reference). |
| Interactivity | In scope as an optional feature that players may choose not to implement, and limited to links: to a web address, or to a time in the video such as a chapter. No polls or forms. A link is the `link` attribute, and `hoverStyle` is how it looks while pointed at (see Element reference and Rendering and conformance). |
| Live streaming | A template and updates. The document is sent once, and each `update` sets string keys and attributes from a time on; it cannot add or remove elements, so what may appear waits in the template with `begin="indefinite"`. A reset update holds the whole state, for a viewer who joins part-way. Updates travel as samples of a track or are pushed by the host; a document never fetches data itself (see Live updates). |
| Motion tracking | A `track` element: a compact list of per-frame samples that means exactly what a `keyframes` element with one linear key per sample means (see Element reference). |
| Perspective | A corner pin: `pin` names the four points an element's box goes to, and a `track` of kind `corner-pin` carries one pin for each frame. It is the map of a flat picture, not a 3D scene: there is no camera, depth or lighting. `full` profile. |
| Filters | `shadow`, `outline`, `blur` and `backdrop`, in a list applied in order. What a profile must draw exactly follows what a filter costs the player, not its name, and a player draws a defined fallback for the rest instead of refusing the file (see Graphics profile). |
| Blur cap | A `core` player draws a shadow blur up to 1/90 of the canvas height. The figure is set by what a lower third's soft shadow needs, not by what a processor can spare. Measured with the reference renderer on one thread at 1080p, a line of text that moves every frame costs 0.6 ms a frame more with a shadow at the cap than with a shadow that has no blur on a desktop processor, and 12 ms more on a Raspberry Pi 3, whose Cortex-A53 cores are the kind many televisions use. There the line takes 13 ms with no blur, 22 ms at half the cap and 24 ms at the cap, against the 16.7 ms of a frame at 60 frames a second. The cost grows steadily with the blur, with no step at any size, so a smaller cap would take soft shadows from every player and still not fit a renderer on that processor, and a larger one is not needed. A player on such a device draws on its graphics chip, or on more than one thread. More threads help less than their number suggests, because most of the work there is moving memory: on all four cores the frame at the cap takes 19 ms. With the chip compositing it takes 20 ms, of which the processor is busy for 6. The `blur_cap` example of the reference renderer and `blur-cap.html` beside the web player take the same measurement on other devices. |
| Licence | The specification text is under CC BY 4.0. Code, including the reference renderer, is under MIT or Apache 2.0, at the user's choice. |

## Name and registration

Clashes with existing uses of the name and extensions should be checked early, before the media types are registered with IANA under the vendor tree. A first check on 12 December 2026 found:

- No media type containing `golf`, and none beginning `vnd.gol`, in the IANA `application` registry.
- No established use of `.golx`, `.golj` or `.golz` in the file-extension databases searched.
- `.gol` is listed in one file-extension database with no program or format attached to it.
- No other graphics or video format named GOLF.

This was a web search and a registry lookup, not a trademark search. Still to do:

- Run a fuller clash check, including trademarks.
- Register the media types with IANA.

## Open questions

None at present. The last, the blur cap, is settled under Decisions.

Left out on purpose: bevel, emboss, inner shadow and inner glow, which few graphics use now; filters that act on the video and not on the overlay, such as chroma key, colour correction and sharpening; and shadows that follow the scene's depth or lighting, which depend on analysing the video.
