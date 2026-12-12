# Demo: burned-in graphics versus GOLF

Two short clips from open films and one drone clip with flight telemetry, each with a GOLF overlay, and a script that sends each clip to the viewer by two routes through the same small, heavily compressed encode:

| Route | What is encoded | What the player does |
| --- | --- | --- |
| Burned in | The master with the graphics drawn into it | Upscales the picture, graphics included |
| GOLF | The clean master; the overlay travels as a few kilobytes of text | Upscales the picture, then draws the overlay at display resolution |

The video costs the same number of bits either way. In the burned-in route the titles, the lower third and the small credit line are downscaled, quantised and upscaled with the picture. In the GOLF route they are as sharp as the display, in whichever language the viewer picks.

## Run it

Needs `curl`, `python3`, [FFmpeg](https://ffmpeg.org/) and Rust.

```sh
demo/fetch.sh            # download the films (about 1.2 GB) and cut the clips
demo/build.sh bbb        # Big Buck Bunny, 3840x2160 master
demo/build.sh tos        # Tears of Steel, 1920x800 master

demo/fetch.sh narwhal    # download the drone clip and its flight data (245 MB)
demo/build.sh narwhal    # drone telemetry, 3840x2160 master
```

Everything is written to `demo/media/`, which git ignores. Look at `demo/media/<sample>/compare.mp4` (burned in on the left, GOLF on the right), or the stills `compare.png` and `compare-crop.png`.

The delivery encode defaults to 360 lines at 150 kbit/s with x264. Change it with environment variables; [build.sh](build.sh) lists them all:

```sh
LOW_HEIGHT=240 LOW_BITRATE=80k demo/build.sh bbb
CODEC=libsvtav1 LOW_BITRATE=100k demo/build.sh tos
LANG_TAG=ar demo/build.sh bbb          # the same delivery file, Arabic graphics
                                       # (es, fr, de, uk, zh-Hans, ja, ko, hi, th, ar, he)
DISPLAY_SIZE=3840x2160 demo/build.sh bbb
```

## Files

| File | Contents |
| --- | --- |
| [bbb.gol](bbb.gol), [tos.gol](tos.gol) | The overlays: title card, lower third, name labels that follow the characters, a persistent credit line. Twelve languages: English, Spanish, French, German, Ukrainian, Simplified Chinese, Japanese, Korean, Hindi, Thai, Arabic and Hebrew |
| [narwhal.gol](narwhal.gol) | A telemetry overlay for the drone clip: altitude, speed, course, position and camera settings, a map of the flight path and a scale bar. English only. Written by [dji-srt2gol](../tools/dji-srt2gol/) from the clip's flight data; the command is below |
| [fonts/](fonts/) | Subsets of Noto Sans for the scripts Inter does not cover, and [subset.py](fonts/subset.py), which rebuilds them when the strings change |
| [label-burned.gol](label-burned.gol), [label-golf.gol](label-golf.gol) | The labels on the two halves of the comparison |
| [fetch.sh](fetch.sh) | Downloads the films and cuts the clips |
| [build.sh](build.sh) | Builds both routes and the comparison |

## The telemetry overlay

`narwhal.gol` is generated, not written by hand. After `demo/fetch.sh narwhal`, this rebuilds it:

```sh
tools/dji-srt2gol/dji-srt2gol.py demo/media/narwhal/flight.srt -o demo/narwhal.gol \
  --fonts ../examples/fonts --updates 10 \
  --title "Narwhal survey flight" \
  --place "Inglefield Bredning, Northwest Greenland" \
  --credit "Footage and flight data: M. Ogawa, M. Kristiansen and E. A. Podolskiy, 2026 · CC BY 4.0 · doi.org/10.5281/zenodo.23794236"
```

`--updates 10` makes the readouts and the map marker change ten times a second, so a player redraws one frame in three.

The small figures are where burning in hurts most: at 360 lines the coordinates and camera settings are a few pixels tall. The clip shows the research boat moored to an ice floe; no narwhals are in this one. Speed, course and the scale bar are worked out from the recorded positions, altitude and lens, as the tool's [README](../tools/dji-srt2gol/README.md) explains.

## Credits

The films and the drone clip are not part of this repository; `fetch.sh` downloads the films from download.blender.org and the drone clip from Zenodo.

- *Big Buck Bunny* © 2008 Blender Foundation, [www.bigbuckbunny.org](https://www.bigbuckbunny.org), licensed [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).
- *Tears of Steel* (CC) Blender Foundation, [mango.blender.org](https://mango.blender.org), licensed [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).
- The drone clip (`DJI_0129.MP4`) and its flight data are from *Drone-based observations of narwhals, Inglefield Bredning, Greenland (August 2025)* by Monica Ogawa, Mamarut Kristiansen and Evgeny A. Podolskiy, [doi.org/10.5281/zenodo.23794236](https://doi.org/10.5281/zenodo.23794236), licensed [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). `narwhal.gol` contains positions and camera settings taken from that data.

The fonts in [fonts/](fonts/) are subsets of Noto Sans fonts (SC, JP, KR, Devanagari, Thai, Arabic and Hebrew), under the [SIL Open Font License](fonts/LICENSE.txt).

The translations were written with the overlays and have not been reviewed by native speakers.

The overlays and scripts here are under the repository's code licence, MIT or Apache-2.0.
