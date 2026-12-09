#!/bin/sh
set -eu

case "${HERDR_MACOS_ZIG_TARGET:-}" in
x86_64-macos | aarch64-macos) ;;
*)
    printf 'Error: HERDR_MACOS_ZIG_TARGET must name a supported macOS target\n' >&2
    exit 1
    ;;
esac
: "${HERDR_MACOS_SDK:?HERDR_MACOS_SDK must name a macOS SDK}"
exec "${ZIG:-zig}" c++ -target "$HERDR_MACOS_ZIG_TARGET" -isysroot "$HERDR_MACOS_SDK" \
    -F "$HERDR_MACOS_SDK/System/Library/Frameworks" -L "$HERDR_MACOS_SDK/usr/lib" "$@"
