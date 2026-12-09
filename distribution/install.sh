#!/bin/sh
set -eu

printf '%s\n' \
	'This fork does not install upstream Herdr binaries.' \
	'Build the fork with ./hako release, or download a fork release:' \
	'https://github.com/sparkuru/herdr/releases' >&2
exit 1
