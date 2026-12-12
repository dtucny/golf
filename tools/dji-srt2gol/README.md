# dji-srt2gol

Turns the flight data a DJI drone records beside a video into a GOLF telemetry overlay. Version 0.2.0.

DJI drones can write a `.SRT` file next to each clip (turn on video captions in the camera settings). It has one entry per video frame, with the time, the camera's settings and the drone's position and altitude. `dji-srt2gol.py` reads that file and writes a `.gol` overlay with:

- readouts for altitude, speed, course, latitude, longitude, the recorder's clock and the camera settings;
- a north-up map of the flight path, with a marker that follows it and points along the course;
- a scale bar for the picture, worked out from the altitude and the lens.

[`demo/narwhal.gol`](../../demo/narwhal.gol) is its output for a 15-second clip filmed over a fjord in Greenland; see the [demo](../../demo/).

## Use

It needs Python 3.8 or later and nothing else. The script imports [`tools/common/telemetry_overlay.py`](../common/telemetry_overlay.py), so keep the `tools` folder together.

```sh
tools/dji-srt2gol/dji-srt2gol.py DJI_0129.SRT -o flight.gol \
  --title "Narwhal survey flight" \
  --place "Inglefield Bredning, Northwest Greenland" \
  --credit "Footage: A. Pilot · CC BY 4.0"
golf render flight.gol --video DJI_0129.MP4 -o flight-with-telemetry.mp4
```

The overlay names two font files, `Inter-Regular.woff2` and `Inter-Bold.woff2`, in a `fonts` folder beside it. Copies are in [`examples/fonts/`](../../examples/fonts/); `--fonts` points it somewhere else.

| Option | Meaning | Default |
| --- | --- | --- |
| `-o FILE` | Where to write the overlay | (required) |
| `--title TEXT` | Heading in the top-left corner | `Drone flight` |
| `--place TEXT` | A line under the heading | none |
| `--credit TEXT` | A small line along the bottom, also stored as the document's `rights` | none |
| `--fonts DIR` | Folder holding the two Inter files, as a path relative to the overlay | `fonts` |
| `--start TIME` | Where the overlay starts in the clip: seconds (`20` or `20s`) or frames (`600f`) | `0` |
| `--duration TIME` | How much of the clip to cover | to the end |
| `--updates N` | How many times a second the readouts and the map marker change | whenever the data does |
| `--scale-bar METRES` | Length of the picture's scale bar | `10` |
| `--sensor-aspect W:H` | Shape of the camera's sensor | `4:3` |
| `--video-aspect W:H` | Shape of the video | `16:9` |
| `--version` | Print the version | |

## How often it updates

The drone records every frame, and by default the overlay follows it: a readout changes on the frame its value does, and the marker glides along the path. Something then changes on almost every frame, so the player redraws on almost every frame.

`--updates N` makes everything change together, N times a second, and hold in between. The frames in between are identical, and a player that notices draws nothing for them. Ten a second still reads as live:

| | Size, gzipped | Frames redrawn | Mean time per frame |
| --- | --- | --- | --- |
| Default | 5.0 KB | all | 7.6 ms |
| `--updates 10` | 5.9 KB | 1 in 3 | 2.7 ms |
| `--updates 5` | 4.6 KB | 1 in 6 | 1.4 ms |
| `--updates 2` | 3.5 KB | 1 in 15 | 0.6 ms |

Measured on the 15-second demo clip with the reference renderer at 2560 by 1440, natively; a browser is slower. Speed and course never change more than twice a second, and the clock once.

## Part of a clip

The overlay's first frame is the clip's first frame, so a trimmed video needs an overlay trimmed to match. `--start` and `--duration` write the overlay for one part of the flight and print the ffmpeg command that cuts the same frames from the video:

```sh
$ tools/dji-srt2gol/dji-srt2gol.py DJI_0129.SRT -o part.gol --start 5s --duration 6s
part.gol: 180 frames at 30000/1001 fps, 28 m travelled, mean 4.6 m/s
it covers frames 150 to 329 of the clip; cut the same frames from the video with:
  ffmpeg -ss 5.0050 -i CLIP.MP4 -frames:v 180 -map 0:v:0 -map 0:a? -c:v libx264 -crf 14 -c:a aac PART.mp4
```

The cut re-encodes the video, which is what makes it exact to the frame; a stream copy (`-c copy`) can only start on a keyframe. Times are rounded to whole frames. Speed and course are worked out from the whole flight before the cut, so they are as good at the edges as in the middle. The map shows only the part kept.

For a video that was already trimmed, give the same start and length that were used to trim it.

## What is measured and what is worked out

The file records position, altitude and camera settings. It does not record speed, heading or the camera's tilt, so:

- **Speed and course** come from the positions. Those are stored to five decimal places of a degree, about a metre, so the path is smoothed over two seconds first. Speed is the distance covered across the second centred on each frame, and the readout changes twice a second. Below 0.5 m/s the course holds its last value.
- **Course is the direction of travel**, not the way the drone or camera is facing.
- **The scale bar** assumes the camera points straight down at a flat surface, and that the altitude is measured from that surface. That is roughly true for a drone launched from a boat and looking at the sea, and wrong for a tilted camera or over hills. It uses the mean altitude of the clip and the lens's 35 mm-equivalent focal length, and ignores lens distortion.
- **The clock** is printed as the drone recorded it, with no time zone.

## Limits

- It reads the format written by recent DJI drones, with bracketed fields such as `[latitude: 77.44231]` and `[rel_alt: 52.600 abs_alt: 57.295]`. It was tested with files from a Mavic 3. Older models that use other layouts are not handled.
- It does not cut video itself. For part of a clip it trims the overlay and prints the ffmpeg command for the video (see above).
- Units are metric, and numbers use a decimal point in every language. GOLF 0.1 has no way to format a number for the viewer's language: each value is a piece of text.
- Every value is a separate timed `<text>` element, so the overlay grows with the length of the flight: about 35 KB (5 KB gzipped) for 15 seconds. `--updates` with a low rate makes it smaller.

## Licence

MIT or Apache-2.0, like the rest of the repository's code.
