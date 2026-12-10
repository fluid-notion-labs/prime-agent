#!/usr/bin/env bash
# Build prime-agent from this checkout and install it to ~/.local/bin.
# Usage: scripts/install-dev.sh   (works from any directory)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
BIN_DIR="$HOME/.local/bin"
RELEASE_DIR="${CARGO_TARGET_DIR:-$REPO_DIR/target}/release"

cd "$REPO_DIR"

echo "Building prime-agent and pa-daemon..."
cargo build --release -p pa-cli -p pa-daemon

mkdir -p "$BIN_DIR"

echo "Installing binaries to $BIN_DIR..."
install -m 755 "$RELEASE_DIR/prime-agent" "$BIN_DIR/prime-agent"
install -m 755 "$RELEASE_DIR/pa-daemon" "$BIN_DIR/pa-daemon"

# Replace the runtime directory entirely so stale files don't linger.
echo "Installing prime-agent-runtime..."
rm -rf "$BIN_DIR/prime-agent-runtime"
cp -R "$REPO_DIR/prime-agent-runtime" "$BIN_DIR/prime-agent-runtime"

echo "Verifying installation..."
"$BIN_DIR/prime-agent" --version
echo "Installed to $BIN_DIR (make sure it is on your PATH)."
