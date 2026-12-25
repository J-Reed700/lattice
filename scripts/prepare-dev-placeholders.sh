#!/usr/bin/env bash
# Prepare empty build placeholders (`dist/` and host llama-server sidecar stubs)
# so bare `cargo check` / `cargo test` runs from the repo root without needing
# a frontend build or downloaded sidecar binaries first.
#
# Never overwrites existing sidecar binaries.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

mkdir -p "$ROOT/dist"

if ! command -v rustc >/dev/null 2>&1; then
    echo "error: rustc not found in PATH; install the Rust toolchain first" >&2
    exit 1
fi

triple="$(rustc -vV | awk '/^host:/ { print $2 }' | tr -d '\r')"
if [ -z "$triple" ]; then
    echo "error: could not detect host target triple from \`rustc -vV\`" >&2
    exit 1
fi

BIN_DIR="$ROOT/crates/lattice-desktop/binaries"
mkdir -p "$BIN_DIR"

placeholders=()
case "$triple" in
    *-windows-*)
        placeholders=(
            "$BIN_DIR/lattice-llama-server-${triple}.exe"
            "$BIN_DIR/lattice-llama-server-cpu-${triple}.exe"
        )
        ;;
    *-linux-*)
        placeholders=(
            "$BIN_DIR/lattice-llama-server-${triple}"
            "$BIN_DIR/lattice-llama-server-cpu-${triple}"
        )
        ;;
    *)
        placeholders=(
            "$BIN_DIR/lattice-llama-server-${triple}"
        )
        ;;
esac

created=0
kept=0
for path in "${placeholders[@]}"; do
    if [ -e "$path" ]; then
        kept=$((kept + 1))
    else
        : > "$path"
        created=$((created + 1))
    fi
done

echo "Dev placeholders ready for ${triple} (created ${created}, kept ${kept} existing) — you can now run \`cargo check\` or \`cargo test\` from the repo root."
