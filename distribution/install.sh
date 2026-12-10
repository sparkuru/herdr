#!/bin/sh
set -eu

printf '%s\n' \
	'This fork does not install upstream Herdr binaries.' \
	'Build the fork from source or download an available fork release:' \
	'https://github.com/sparkuru/herdr/releases' \
	'Build guide: https://github.com/sparkuru/herdr/blob/master/docs/fork-release.md' >&2
exit 1
