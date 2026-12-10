# Installing prime-agent from a local checkout

`scripts/install-dev.sh` builds this checkout in release mode and installs it
to `~/.local/bin`. Run it from any directory:

```bash
scripts/install-dev.sh
```

## What it does

1. Builds `pa-cli` (the `prime-agent` binary) and `pa-daemon` with
   `cargo build --release -p pa-cli -p pa-daemon`. Honors `CARGO_TARGET_DIR`.
2. Installs `prime-agent` and `pa-daemon` to `~/.local/bin/`, overwriting any
   existing copies.
3. Replaces `~/.local/bin/prime-agent-runtime/` with the repo's
   `prime-agent-runtime/` directory. The old directory is removed first, so no
   stale files remain.
4. Runs `~/.local/bin/prime-agent --version` to verify.

The script stops at the first error, so a failed build never installs stale
binaries.

## Prerequisites

- Rust toolchain with Cargo
- Write access to `~/.local/bin`, which should be on your `PATH`

## Manual install

```bash
cargo build --release -p pa-cli -p pa-daemon
mkdir -p ~/.local/bin
install -m 755 target/release/prime-agent ~/.local/bin/prime-agent
install -m 755 target/release/pa-daemon ~/.local/bin/pa-daemon
rm -rf ~/.local/bin/prime-agent-runtime
cp -R prime-agent-runtime ~/.local/bin/prime-agent-runtime
~/.local/bin/prime-agent --version
```

## Updating

Re-run `scripts/install-dev.sh` after pulling or rebasing.
