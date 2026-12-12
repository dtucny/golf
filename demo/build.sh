#!/usr/bin/env bash
# Builds the comparison that shows what GOLF is for.
#
#   demo/build.sh [bbb|tos|narwhal]    (default: bbb; run demo/fetch.sh first)
#
# The same clip takes two routes to the viewer, through the same small,
# heavily compressed encode:
#
#   burned in   overlay drawn into the master, then downscaled and compressed,
#               then upscaled by the player. The graphics are compressed along
#               with the picture.
#   GOLF        the clean master is downscaled and compressed, and the player
#               draws the overlay at display resolution, from a few kilobytes
#               of text.
#
# Tunables (environment variables):
#   LOW_HEIGHT   height of the delivery encode            (default 360)
#   LOW_BITRATE  video bitrate of the delivery encode     (default 150k)
#   CODEC        ffmpeg encoder for the delivery encode   (default libx264)
#   PRESET       encoder preset   (default slow for x264/x265, else the encoder's)
#   DISPLAY_SIZE size the player shows, WxH   (default 1920x1080, tos 1920x800)
#   LANG_TAG     language for the GOLF route              (default: document's)
#   STILL_AT     time of the comparison stills, seconds   (default 7)
#   GOLF         the golf binary       (default: built with cargo --release)
#
# Outputs, in demo/media/<sample>/:
#   delivery-clean.mp4    what a GOLF service ships (plus the .gol file)
#   delivery-burned.mp4   what a burned-in service ships
#   view-golf.mp4         what the viewer sees: GOLF route
#   view-burned.mp4       what the viewer sees: burned-in route
#   compare.mp4           the two side by side
#   compare.png, compare-crop.png   stills of the same
set -euo pipefail
cd "$(dirname "$0")"

sample="${1:-bbb}"
case "$sample" in
  bbb) default_size=1920x1080 ;;
  tos) default_size=1920x800 ;;
  narwhal) default_size=1920x1080 ;;
  *) echo "unknown sample '$sample' (expected bbb, tos or narwhal)" >&2; exit 2 ;;
esac
LOW_HEIGHT="${LOW_HEIGHT:-360}"
LOW_BITRATE="${LOW_BITRATE:-150k}"
CODEC="${CODEC:-libx264}"
DISPLAY_SIZE="${DISPLAY_SIZE:-$default_size}"
STILL_AT="${STILL_AT:-7}"

dir="media/$sample"
clip="$dir/clip.mp4"
overlay="$sample.gol"
[[ -f "$clip" ]] || { echo "$clip is missing; run demo/fetch.sh $sample" >&2; exit 1; }

if [[ -z "${GOLF:-}" ]]; then
  cargo build --release --locked -p golf-cli --manifest-path ../Cargo.toml
  GOLF=../target/release/golf
fi
preset=()
case "$CODEC" in libx264 | libx265) preset=(-preset "${PRESET:-slow}") ;; esac
[[ -n "${PRESET:-}" ]] && preset=(-preset "$PRESET")
lang=()
[[ -n "${LANG_TAG:-}" ]] && lang=(--lang "$LANG_TAG")
ff() { ffmpeg -v error -y "$@"; }
# Say what the picture is, so players do not have to guess.
tags=setparams=colorspace=bt709:color_primaries=bt709:color_trc=bt709:range=tv
deliver() { # in out: the small, low-bitrate encode both routes go through
  ff -i "$1" -vf "scale=-2:$LOW_HEIGHT:flags=lanczos,$tags" -c:v "$CODEC" "${preset[@]}" \
    -b:v "$LOW_BITRATE" -pix_fmt yuv420p -c:a aac -b:a 48k -movflags +faststart "$2"
}
w="${DISPLAY_SIZE%x*}"
h="${DISPLAY_SIZE#*x}"

echo "1/6 burned-in master"
"$GOLF" render "$overlay" --video "$clip" "${lang[@]}" --crf 12 -o "$dir/master-burned.mp4"
echo "2/6 delivery encodes (${LOW_HEIGHT}p, $LOW_BITRATE, $CODEC)"
deliver "$dir/master-burned.mp4" "$dir/delivery-burned.mp4"
deliver "$clip" "$dir/delivery-clean.mp4"
echo "3/6 viewer, burned-in route: upscale to $DISPLAY_SIZE"
"$GOLF" render label-burned.gol --video "$dir/delivery-burned.mp4" \
  --size "$DISPLAY_SIZE" --crf 14 -o "$dir/view-burned.mp4"
echo "4/6 viewer, GOLF route: upscale to $DISPLAY_SIZE and draw the overlay"
"$GOLF" render "$overlay" --video "$dir/delivery-clean.mp4" "${lang[@]}" \
  --size "$DISPLAY_SIZE" --crf 14 -o "$dir/view-golf-unlabelled.mp4"
"$GOLF" render label-golf.gol --video "$dir/view-golf-unlabelled.mp4" \
  --crf 14 -o "$dir/view-golf.mp4"
rm "$dir/view-golf-unlabelled.mp4"
echo "5/6 side by side"
ff -i "$dir/view-burned.mp4" -i "$dir/view-golf.mp4" \
  -filter_complex "[0:v][1:v]hstack=inputs=2,$tags" -map 1:a? -c:a copy \
  -c:v libx264 -preset medium -crf 16 -pix_fmt yuv420p -movflags +faststart "$dir/compare.mp4"
echo "6/6 stills at ${STILL_AT}s"
ff -ss "$STILL_AT" -i "$dir/compare.mp4" -frames:v 1 -update 1 "$dir/compare.png"
# The bottom third of each view (lower third and credit line), stacked.
ff -ss "$STILL_AT" -i "$dir/compare.mp4" -frames:v 1 -update 1 -filter_complex \
  "[0:v]split[a][b];[a]crop=$w:$((h/3)):0:$((h*2/3))[l];[b]crop=$w:$((h/3)):$w:$((h*2/3))[r];[l][r]vstack" \
  "$dir/compare-crop.png"

size() { stat -c %s "$1"; }
printf '\n%-22s %10s\n' file bytes
for f in delivery-burned.mp4 delivery-clean.mp4; do printf '%-22s %10d\n' "$f" "$(size "$dir/$f")"; done
printf '%-22s %10d   (%d gzipped)\n' "$overlay" "$(size "$overlay")" "$(gzip -9c "$overlay" | wc -c)"
echo "see $PWD/$dir/compare.mp4"
