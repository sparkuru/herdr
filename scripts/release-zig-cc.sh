#!/bin/sh
set -eu

case "${HERDR_ZIG_CC_TARGET:-}" in
x86_64-linux-musl | aarch64-linux-musl) ;;
*)
    printf 'Error: HERDR_ZIG_CC_TARGET must name a supported musl target\n' >&2
    exit 1
    ;;
esac
exec "${ZIG:-zig}" cc -target "$HERDR_ZIG_CC_TARGET" "$@"
