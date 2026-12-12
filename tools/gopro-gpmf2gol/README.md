# gopro-gpmf2gol

Lists the telemetry a GoPro camera embeds in its video files, and turns it into a GOLF overlay. Version 0.1.0.

GoPro cameras from the HERO5 on store a metadata track, [GPMF](https://github.com/gopro/gpmf-parser), inside each MP4. `gopro-gpmf2gol.py` reads it straight from the file and writes a `.gol` overlay with:

- readouts for speed, altitude, g-force, latitude, longitude, the time (UTC, from GPS) and the camera's ISO and shutter time;
- a north-up map of the path, with a marker that follows it and points along the course.

A file with no usable GPS still gets g-force and exposure.

## Use

It needs Python 3.8 or later and nothing else. The script imports [`tools/common/telemetry_overlay.py`](../common/telemetry_overlay.py), so keep the `tools` folder together.

```sh
tools/gopro-gpmf2gol/gopro-gpmf2gol.py GOPR0001.MP4 --info        # what is in the file
tools/gopro-gpmf2gol/gopro-gpmf2gol.py GOPR0001.MP4 -o ride.gol --title "Morning ride" --updates 10
golf render ride.gol --video GOPR0001.MP4 -o ride-with-telemetry.mp4
```

The file must be as the camera wrote it. Editing or re-encoding usually drops the metadata track.

The overlay names two font files, `Inter-Regular.woff2` and `Inter-Bold.woff2`, in a `fonts` folder beside it. Copies are in [`examples/fonts/`](../../examples/fonts/); `--fonts` points it somewhere else.

| Option | Meaning | Default |
| --- | --- | --- |
| `--info` | List the streams in the file and the state of its GPS, and write nothing | |
| `-o FILE` | Where to write the overlay | (required without `--info`) |
| `--title TEXT` | Heading in the top-left corner | `GoPro` |
| `--place TEXT` | A line under the heading | none |
| `--credit TEXT` | A small line along the bottom, also stored as the document's `rights` | none |
| `--fonts DIR` | Folder holding the two Inter files, as a path relative to the overlay | `fonts` |
| `--speed-unit UNIT` | `km/h`, `mph`, `m/s` or `kn` | `km/h` |
| `--max-dop N` | Ignore GPS samples whose dilution of precision is this or worse | `10` |
| `--start TIME` | Where the overlay starts in the clip: seconds (`20` or `20s`) or frames (`600f`) | `0` |
| `--duration TIME` | How much of the clip to cover | to the end |
| `--updates N` | How many times a second the readouts and the map marker change | whenever the data does |
| `--version` | Print the version | |

`--start`, `--duration` and `--updates` work as they do in [dji-srt2gol](../dji-srt2gol/README.md#part-of-a-clip): the first two write the overlay for part of a clip and print the ffmpeg command that cuts the same frames, and the third lets a player skip the frames between updates.

## What `--info` shows

```
$ tools/gopro-gpmf2gol/gopro-gpmf2gol.py hero5.mp4 --info
hero5.mp4
  recorded by Camera
  video: 829 frames at 24000/1001 fps, 34.6 s
  metadata: 34 payloads over 34.0 s

  key   per second  name and units
  ACCL       201.9  Accelerometer (up/down, right/left, forward/back) [m/s²]
  GYRO       403.7  Gyroscope (z,x,y) [rad/s]
  GPS5        18.2  GPS (Lat., Long., Alt., 2D speed, 3D speed) [deg, deg, m, m/s, m/s]
  ISOG        24.0  Sensor gain (ISO x100)
  SHUT        24.0  Exposure time (shutter speed) [s]

  GPS: 618 of 618 samples with a usable fix, from 0.0 s to 34.0 s
       starts at 33.12650, -117.32735, altitude -20 m
       2017-04-17 17:31:03 UTC at 0.0 s into the clip
```

## What the cameras record

Read from GoPro's own [sample files](https://github.com/gopro/gpmf-parser/tree/main/samples) and a HERO11 sample from [gopro-telemetry](https://github.com/JuanIrache/gopro-telemetry):

| Camera | Motion | GPS | Camera and picture |
| --- | --- | --- | --- |
| HERO5 Black | Accelerometer, gyroscope | Position, altitude, speed, 18 a second | ISO, shutter |
| HERO6 Black | The same | The same | Adds white balance and faces |
| HERO7 Black | The same | The same | Adds average luminance, image uniformity, scene classification, predominant hues |
| HERO8 Black | Adds camera orientation, image orientation, gravity vector | The same | Adds wind and wet-microphone flags |
| Fusion | As the HERO5, with a magnetometer | The same | ISO, shutter |
| MAX | As the HERO8, with a magnetometer | The same | As the HERO7 |
| HERO11 Black | As the HERO8 | A second stream (`GPS9`) with the time, precision and fix in every sample, 10 a second | As the HERO8 |

Not checked here, because no openly licensed sample was found: the HERO9 and HERO10 (reported to have GPS like the HERO8), the HERO12 (reported to have no GPS receiver at all, so no position, speed or altitude, with the motion and camera streams still present) and the HERO13 (reported to have GPS again). A HERO12 file should get the same overlay as any file with no fix: g-force and exposure.

## What is measured and what is worked out

- **Speed** is the receiver's own ground speed, averaged over half a second.
- **Course**, the way the map marker points, is worked out from the positions. It is the direction of travel, not the way the camera faces.
- **Altitude** is the receiver's, and can be tens of metres from the height above sea level: it is measured from a mathematical model of the Earth, and a receiver is least accurate vertically. In the samples a car park by the Californian coast reads −20 m.
- **G-force** is the size of the accelerometer's reading averaged over each frame, in units of standard gravity. It includes gravity, so a camera at rest reads 1.0 g.
- **The clock** is GPS time, in UTC. Without a fix there is no clock.
- **ISO and shutter** are rounded as a camera shows them.

## GPS that cannot be trusted

A GoPro writes GPS samples whether or not it knows where it is. The script uses a sample only when the receiver had a fix, its dilution of precision was under `--max-dop`, and it has not jumped further from the sample before it than its own speed allows (receivers do that while they find themselves again). Where there is no trusted sample within half a second, the readouts show a dash; the map joins the trusted stretches with a straight line.

GoPro suggests a dilution of precision under 5 for good data. The default here is 10, which keeps more of a short clip and still drops the value the receiver writes when it has no idea, 99.99.

## Limits

- It reads `GPS5` and `GPS9`, `ACCL`, `ISOE` or `ISOG`, and `SHUT`. The gyroscope, orientation, white balance and scene streams are listed by `--info` but not drawn.
- It reads one file. A long recording that the camera split into chapters needs one overlay per chapter.
- The whole file is read into memory.
- Altitude is in metres and numbers use a decimal point in every language, for the reason given in [dji-srt2gol's limits](../dji-srt2gol/README.md#limits).

## Licence

MIT or Apache-2.0, like the rest of the repository's code.
