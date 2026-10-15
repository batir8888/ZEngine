#!/bin/sh
# Usage: scripts/build.sh [Release|Debug] [target]     (the Linux counterpart of scripts/build.cmd)
set -e
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONFIG="${1:-Release}"
TARGET="$2"
BUILD="$ROOT/build/$CONFIG"
if [ ! -f "$BUILD/build.ninja" ]; then
  cmake -S "$ROOT" -B "$BUILD" -G Ninja -DCMAKE_BUILD_TYPE="$CONFIG"
fi
if [ -n "$TARGET" ]; then
  cmake --build "$BUILD" --target "$TARGET"
else
  cmake --build "$BUILD"
fi
