#!/usr/bin/env bash
# Builds the plugin and lays it out as an OpenFX bundle, GOLF.ofx.bundle,
# in the folder named (default: target/ofx).
#
#   crates/golf-ofx/bundle.sh [FOLDER]
#
# On Windows, run it from Git Bash, or follow the README.
set -euo pipefail
cd "$(dirname "$0")/../.."
out="${1:-target/ofx}"

cargo build --release --locked -p golf-ofx

case "$(uname -s)" in
  Linux) arch="Linux-x86-64"; [[ "$(uname -m)" == aarch64 ]] && arch="Linux-arm-64"
         built="target/release/libgolf_ofx.so" ;;
  Darwin) arch="MacOS"; built="target/release/libgolf_ofx.dylib" ;;
  MINGW* | MSYS* | CYGWIN*) arch="Win64"; built="target/release/golf_ofx.dll" ;;
  *) echo "bundle.sh does not know $(uname -s)" >&2; exit 1 ;;
esac

bundle="$out/GOLF.ofx.bundle"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/$arch"
cp "$built" "$bundle/Contents/$arch/GOLF.ofx"
echo "$bundle"
