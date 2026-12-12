# dji-djmd2gol

Lists the telemetry a DJI Osmo camera embeds in its video files, and turns it into a GOLF overlay. Version 0.1.0.

DJI's Osmo 360 and Osmo Action cameras write no file beside the video. They store a metadata track, `djmd`, inside it, with one entry per frame. `dji-djmd2gol.py` reads it straight from the file and writes a `.gol` overlay with:

- readouts for speed, altitude, g-force, latitude, longitude, the time, and the camera's ISO, shutter time and colour temperature;
- a north-up map of the path, with a marker that follows it and points along the course.

A file with no GPS still gets g-force and exposure.

For DJI drones, which write a `.SRT` file beside each clip, use [dji-srt2gol](../dji-srt2gol/).

## Use

It needs Python 3.8 or later and nothing else. The script imports modules from [`tools/common/`](../common/), so keep the `tools` folder together.

```sh
tools/dji-djmd2gol/dji-djmd2gol.py CAM_0017_D.OSV --info        # what is in the file
tools/dji-djmd2gol/dji-djmd2gol.py CAM_0017_D.OSV -o ride.gol --title "Morning ride" --updates 10
```

The file must be as the camera wrote it: an `.OSV` from an Osmo 360, or an `.MP4` from an Osmo Action.

The overlay names two font files, `Inter-Regular.woff2` and `Inter-Bold.woff2`, in a `fonts` folder beside it. Copies are in [`examples/fonts/`](../../examples/fonts/); `--fonts` points it somewhere else.

| Option | Meaning | Default |
| --- | --- | --- |
| `--info` | List what the file's metadata holds and how much of it has GPS, and write nothing | |
| `-o FILE` | Where to write the overlay | (required without `--info`) |
| `--title TEXT` | Heading in the top-left corner | the camera's model |
| `--place TEXT` | A line under the heading | none |
| `--credit TEXT` | A small line along the bottom, also stored as the document's `rights` | none |
| `--fonts DIR` | Folder holding the two Inter files, as a path relative to the overlay | `fonts` |
| `--speed-unit UNIT` | `km/h`, `mph`, `m/s` or `kn` | `km/h` |
| `--start TIME` | Where the overlay starts in the clip: seconds (`20` or `20s`) or frames (`600f`) | `0` |
| `--duration TIME` | How much of the clip to cover | to the end |
| `--updates N` | How many times a second the readouts and the map marker change | whenever the data does |
| `--version` | Print the version | |

`--start`, `--duration` and `--updates` work as they do in [dji-srt2gol](../dji-srt2gol/README.md#part-of-a-clip).

## What `--info` shows

```
$ tools/dji-djmd2gol/dji-djmd2gol.py CAM_0017_D.OSV --info
CAM_0017_D.OSV
  recorded by Osmo 360, firmware 10.00.25.29, layout dvtm_oq101.proto
  created ... UTC by the camera's clock
  video: 3616 frames at 30000/1001 fps, 120.7 s
  metadata: 3616 entries, one per frame

  ISO                  in 3616 of 3616 frames
  shutter time         in 3616 of 3616 frames
  colour temperature   in 3616 of 3616 frames
  accelerometer        in 3616 of 3616 frames
  attitude             in 3616 of 3616 frames
  motion samples       about 1003 a second

  GPS: in 1399 of 3616 frames, from 71.8 s to 120.6 s, 290 positions
       starts at ..., altitude 42 m
```

The date and the position are left out of this example.

## Which cameras

| Camera | Layout name in the file | Status |
| --- | --- | --- |
| Osmo 360 | `dvtm_oq101.proto` | Tried on a real file |
| Osmo Action 4, 5 Pro, 6 | `dvtm_ac203.proto`, `dvtm_ac204.proto`, `dvtm_ac206.proto` | Not tried. ExifTool's tables give them the same layout as the Osmo 360 |
| Anything else | | Refused, with the layout's name |

DJI drones carry a `djmd` track too, each model with a layout of its own. A Mavic 3 clip tried here holds only camera settings in it; the flight data is in the `.SRT`.

None of these cameras has a GPS receiver. Position is written only while a GPS source, DJI's GPS Bluetooth remote, is connected, and only once it has a fix: in the file above that was the last 49 seconds of two minutes.

## What is measured and what is worked out

- **Position** is reported about once a second, and every frame repeats the last report. The script takes the frames where it changes, moves steadily between them and smooths over a second each side.
- **Speed and course** are worked out from that path. Course is the direction of travel, not the way the camera faces.
- **Altitude** is the receiver's.
- **G-force** is the size of the accelerometer's reading for each frame. It includes gravity, so a camera at rest reads about 1.0 g.
- **The clock** is the file's creation time, by the camera's own clock, plus the time into the clip. The file also carries a time with each GPS report; in the file tried it was eight hours behind UTC for a camera set eight hours ahead, so it is not used.
- **ISO, shutter and colour temperature** are rounded as a camera shows them.

Before the first GPS report, and in a file with none, the position readouts show a dash.

## Limits

- The entries are protocol buffers with no published schema. The fields used here are the ones [ExifTool's DJI tables](https://exiftool.org/TagNames/DJI.html) name, checked against a file; the rest are ignored.
- The attitude and the thousand motion samples a second are counted by `--info` but not drawn.
- An Osmo 360 file holds the two lenses' pictures before they are stitched. A video exported from DJI Studio carries none of the telemetry, so run the script on the camera's file and play the overlay over the export. The overlay's times are in seconds, so it fits an export that starts at the first frame and runs at the same speed, whatever its frame rate. Three DJI Studio exports of one Osmo 360 recording (flat 16:9, panorama and the DaVinci Resolve format, each at 60 frames a second from a 29.97 source) all kept the camera file's timing from start to end.
- Units are metric apart from speed, and numbers use a decimal point in every language, for the reason given in [dji-srt2gol's limits](../dji-srt2gol/README.md#limits).

## Licence

MIT or Apache-2.0, like the rest of the repository's code.
