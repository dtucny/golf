# sony-mxf2gol

Lists the per-frame metadata a Sony camera embeds in its MXF files, and turns it into a GOLF overlay. Version 0.1.0.

Sony's cinema and broadcast cameras record XAVC video in MXF files, and write the camera's state into every frame as ancillary data packets. `sony-mxf2gol.py` reads them straight from the file and writes a `.gol` overlay with readouts for:

- g-force, from the accelerometer;
- how fast the camera is turning, from the gyroscope;
- the time;
- the camera's ISO, shutter time, shutter angle and colour temperature.

There is no map and no speed: the script does not read positions (see [Limits](#limits)).

## Use

It needs Python 3.8 or later and nothing else. The script imports a module from [`tools/common/`](../common/), so keep the `tools` folder together.

```sh
tools/sony-mxf2gol/sony-mxf2gol.py 254_0110.MXF --info        # what is in the file
tools/sony-mxf2gol/sony-mxf2gol.py 254_0110.MXF -o take.gol --title "Take 3" --updates 10
```

The file must be as the camera wrote it.

The overlay names two font files, `Inter-Regular.woff2` and `Inter-Bold.woff2`, in a `fonts` folder beside it. Copies are in [`examples/fonts/`](../../examples/fonts/); `--fonts` points it somewhere else.

| Option | Meaning | Default |
| --- | --- | --- |
| `--info` | List what the file's metadata holds, and write nothing | |
| `-o FILE` | Where to write the overlay | (required without `--info`) |
| `--title TEXT` | Heading in the top-left corner | the camera's model |
| `--place TEXT` | A line under the heading | none |
| `--credit TEXT` | A small line along the bottom, also stored as the document's `rights` | none |
| `--fonts DIR` | Folder holding the two Inter files, as a path relative to the overlay | `fonts` |
| `--start TIME` | Where the overlay starts in the clip: seconds (`20` or `20s`) or frames (`600f`) | `0` |
| `--duration TIME` | How much of the clip to cover | to the end |
| `--updates N` | How many times a second the readouts change | whenever the data does |
| `--version` | Print the version | |

`--start`, `--duration` and `--updates` work as they do in [dji-srt2gol](../dji-srt2gol/README.md#part-of-a-clip).

## What `--info` shows

For a clip from an FX6 on a tripod, with a lens that does not report itself:

```
$ tools/sony-mxf2gol/sony-mxf2gol.py 254_0110.MXF --info
254_0110.MXF
  recorded by ILME-FX6V
  written 2021-01-24 15:50:43 UTC by the camera's clock
  video: 886 frames at 50 fps, 17.7 s

  ISO                  in 886 of 886 frames, 12800
  shutter time         in 886 of 886 frames, 1/100 s
  shutter angle        in 886 of 886 frames, 180°
  colour temperature   in 886 of 886 frames, 5600 K
  lens                 not recorded
  gyroscope            in 886 of 886 frames, about 2007 readings a second
  accelerometer        in 886 of 886 frames, about 2007 readings a second
```

## Which cameras

| Camera | Status |
| --- | --- |
| FX6 (`ILME-FX6V`), XAVC Intra in MXF | Tried on one real file |
| Other Sony cameras that write MXF (FX9, Venice, FS7 and others) | Not tried. They carry the same kind of packets, but may not record the gyroscope and accelerometer |
| Sony cameras that write MP4 (the Alpha range, FX3, FX30) | Not handled. They carry much the same sets in a track of their own, `rtmd`, which this script does not read |

## What is measured and what is worked out

- **G-force** is the size of the accelerometer's reading, averaged over each frame's readings and then over a quarter of a second. It includes gravity, so a camera at rest reads 1.00 g.
- **Turning** is the size of the gyroscope's reading in degrees a second, averaged the same way. A camera at rest reads a little above zero, which is the sensor's noise: about 0.5 °/s in the file tried.
- **The clock** is the time the file's header gives, by the camera's own clock, plus the time into the clip.
- **ISO, shutter and colour temperature** are shown as the camera recorded them.

## Limits

- The camera and lens sets follow SMPTE RDD 18. The gyroscope and accelerometer are in sets of Sony's own, with no published description; the tags used here are the ones the [telemetry-parser](https://github.com/AdrianEddy/telemetry-parser) project names, checked against one file.
- Only one file has been tried, and in it nothing but the two motion sensors changes from frame to frame.
- The lens's name is read, but its focal length, aperture and focus distance are not: the file tried has a lens that reports none of them.
- Positions are not read. The format has tags for them, filled when a camera has a GPS source; the file tried has none.
- The overlay's canvas is 16:9. Over a 17:9 picture, such as the FX6's 4096 by 2160, a player fits the canvas inside the picture.
- Numbers use a decimal point in every language, for the reason given in [dji-srt2gol's limits](../dji-srt2gol/README.md#limits).

## Licence

MIT or Apache-2.0, like the rest of the repository's code.
