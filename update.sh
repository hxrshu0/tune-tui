#!/bin/sh
set -eu

installer_url="https://raw.githubusercontent.com/hxrshu0/tune-tui/main/install.sh"
temporary_installer="$(mktemp "${TMPDIR:-/tmp}/tune-tui-update.XXXXXX")"
trap 'rm -f "$temporary_installer"' EXIT
trap 'exit 1' HUP INT TERM

curl --fail --location --silent --show-error --retry 3 "$installer_url" -o "$temporary_installer"
sh "$temporary_installer"
