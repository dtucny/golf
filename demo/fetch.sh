#!/usr/bin/env bash
# Downloads the demo's source films and cuts a short clip from each.
#
#   demo/fetch.sh [bbb] [tos]      (default: both)
#
# Everything lands in demo/media/, which git ignores. The downloads are
# about 630 MB (Big Buck Bunny, 3840x2160) and 580 MB (Tears of Steel,
# 1920x800). Needs curl, python3 and ffmpeg.
#
# Both films are (c) Blender Foundation, licensed CC BY 3.0:
#   Big Buck Bunny   https://peach.blender.org/
#   Tears of Steel   https://mango.blender.org/
set -euo pipefail
cd "$(dirname "$0")"

BASE=https://download.blender.org/demo/movies
mkdir -p media/src

fetch() { # url
  local zip="media/src/$(basename "$1")"
  local file="${zip%.zip}"
  if [[ ! -f "$file" ]]; then
    echo "downloading $(basename "$1")"
    curl --fail --location --continue-at - --retry 5 --progress-bar -o "$zip" "$1"
    python3 -m zipfile -e "$zip" media/src/
    rm "$zip"
  fi
}

clip() { # name source start duration
  local out="media/$1/clip.mp4"
  [[ -f "$out" ]] && return
  mkdir -p "media/$1"
  echo "cutting $out ($4 s from $3 s)"
  # Re-encode at near-lossless quality so the cut is frame-exact, and tag
  # the result as BT.709: the sources carry no colour tags.
  ffmpeg -v error -stats -y -ss "$3" -t "$4" -i "media/src/$2" \
    -map 0:v:0 -map 0:a:0 -c:v libx264 -preset medium -crf 12 -pix_fmt yuv420p \
    -vf setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv \
    -c:a aac -b:a 160k -movflags +faststart "$out"
}

for sample in "${@:-bbb tos}"; do
  for s in $sample; do
    case "$s" in
      bbb)
        fetch "$BASE/BBB/bbb_sunflower_2160p_30fps_normal.mp4.zip"
        clip bbb bbb_sunflower_2160p_30fps_normal.mp4 84.5 12
        ;;
      tos)
        fetch "$BASE/ToS/tears_of_steel_1080p.mov.zip"
        clip tos tears_of_steel_1080p.mov 25.6 13.4
        ;;
      *) echo "unknown sample '$s' (expected bbb or tos)" >&2; exit 2 ;;
    esac
  done
done
