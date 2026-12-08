#!/bin/sh
set -eu

REPOSITORY="https://github.com/hxrshu0/tune-tui"
INSTALL_ROOT="${CARGO_INSTALL_ROOT:-$HOME/.local}"
BIN_DIR="$INSTALL_ROOT/bin"
COMMIT_API_URL="https://api.github.com/repos/hxrshu0/tune-tui/commits/main"

fail() {
    printf 'tune-tui installer: %s\n' "$1" >&2
    exit 1
}

for command_name in curl tar cargo rustc; do
    if ! command -v "$command_name" >/dev/null 2>&1; then
        case "$command_name" in
            cargo|rustc)
                fail "Rust is required. Install it from https://rustup.rs, then run this installer again."
                ;;
            *)
                fail "Required command '$command_name' was not found. Install it, then run this installer again."
                ;;
        esac
    fi
done

missing_runtime=""
for command_name in yt-dlp mpv; do
    if ! command -v "$command_name" >/dev/null 2>&1; then
        missing_runtime="$missing_runtime $command_name"
    fi
done
if [ -n "$missing_runtime" ]; then
    fail "Install these runtime dependencies first:$missing_runtime. On Arch Linux: sudo pacman -S yt-dlp mpv"
fi

temporary_dir="$(mktemp -d "${TMPDIR:-/tmp}/tune-tui-install.XXXXXX")" || fail "Could not create a temporary directory."

cleanup() {
    rm -rf "$temporary_dir"
}

mkdir -p "$temporary_dir/source"
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
commit_json="$(curl --fail --location --silent --show-error --retry 3 \
    --header 'Accept: application/vnd.github+json' "$COMMIT_API_URL")" \
    || fail "Could not check the latest Tune TUI commit."
commit_sha="$(printf '%s\n' "$commit_json" | grep -m 1 '"sha":' | sed 's/.*"sha":[[:space:]]*"\([0-9a-f]*\)".*/\1/')"
if [ -z "$commit_sha" ]; then
    fail "GitHub did not return a commit ID."
fi
archive_url="$REPOSITORY/archive/$commit_sha.tar.gz"
printf 'Downloading tune-tui source...\n'
curl --fail --location --silent --show-error --retry 3 "$archive_url" -o "$temporary_dir/source.tar.gz" || fail "Could not download the source archive."
tar -xzf "$temporary_dir/source.tar.gz" --strip-components=1 -C "$temporary_dir/source" || fail "Could not unpack the source archive."

if [ -f "$temporary_dir/source/rust-player/Cargo.toml" ]; then
    project_dir="$temporary_dir/source/rust-player"
elif [ -f "$temporary_dir/source/Cargo.toml" ]; then
    project_dir="$temporary_dir/source"
else
    fail "The downloaded archive does not contain the tune-tui Rust project."
fi

printf 'Building and installing tune-tui into %s...\n' "$BIN_DIR"
TUNE_TUI_BUILD_COMMIT="$commit_sha" cargo install --path "$project_dir" --root "$INSTALL_ROOT" --locked --force

printf 'Installed tune-tui at %s/tune-tui\n' "$BIN_DIR"
case ":${PATH:-}:" in
    *":$BIN_DIR:"*) ;;
    *) printf 'Add it to your PATH with: export PATH="%s:$PATH"\n' "$BIN_DIR" ;;
esac
printf 'Run it with: %s/tune-tui\n' "$BIN_DIR"
