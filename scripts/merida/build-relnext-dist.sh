#!/bin/bash
# build-relnext-dist.sh - build release/next dist binaries on mbpro and copy them out of the slot.
#
# Flow: checkout origin/release/next -> acquire a target-slot -> build --profile release-fast ->
#       copy+strip prime-agent / pa-merida / pa-daemon to ~/out/relnext-<shortsha>/ (BEFORE the
#       slot is freed, so the next build cannot overwrite them) -> write BUILD.txt -> release slot.
#
# Run it standalone, or queue it:  build-queue.py add 5 relnext-dist -- bash ~/build-relnext-dist.sh
# The queue runner runs jobs one at a time, so with the single build slot builds queue naturally.
#
# The release cadence builds with release-fast (no LTO). BQ_PROFILE=dist builds the stable posture.
#
# Env overrides: BQ_PROFILE (release-fast or dist, default release-fast),
#                BQ_REPO (worktree, default ~/Projects/buildbot/repos/prime-agent-relnext),
#                BQ_OUT  (artifact root, default ~/out).
set -uo pipefail
export PATH="$HOME/bin:$PATH"

LOG="$HOME/build-relnext-dist.log"
echo "start $(date)" > "$LOG"

REPO="${BQ_REPO:-$HOME/Projects/buildbot/repos/prime-agent-relnext}"
OUT_ROOT="${BQ_OUT:-$HOME/out}"
PROFILE="${BQ_PROFILE:-release-fast}"

cd "$REPO" || { echo "no worktree: $REPO" >> "$LOG"; exit 9; }
git checkout --quiet --detach origin/release/next 2>>"$LOG" || true
SHA="$(git rev-parse HEAD)"
SHORT="$(git rev-parse --short HEAD)"

slot="$(target-slot acquire 2>>"$LOG")" || { echo "acquire failed (all slots taken?)" >> "$LOG"; exit 9; }
echo "slot=$slot sha=$SHA" >> "$LOG"
n="${slot##*-}"

# Every binary is named: one --bin filter applies to all -p packages and silently skips the rest.
target-slot cargo "$n" -- build --profile "$PROFILE" --locked \
  -p pa-cli -p pa-merida -p pa-daemon \
  --bin prime-agent --bin pa-merida --bin pa-daemon >> "$LOG" 2>&1
code=$?
echo "exit=$code $(date)" >> "$LOG"

# Copy artifacts out of the slot BEFORE releasing it.
if [ "$code" -eq 0 ]; then
  OUT="$OUT_ROOT/relnext-$SHORT"
  mkdir -p "$OUT"
  copied=0
  for bin in prime-agent pa-merida pa-daemon; do
    if [ -f "$slot/$PROFILE/$bin" ]; then
      cp "$slot/$PROFILE/$bin" "$OUT/" && strip "$OUT/$bin" 2>/dev/null && copied=$((copied+1))
    else
      echo "WARN: missing binary in slot $PROFILE: $bin" >> "$LOG"
    fi
  done
  {
    echo "commit=$SHA"
    echo "short=$SHORT"
    echo "branch=release/next"
    echo "built_at=$(date -Iseconds)"
    echo "host=$(hostname)"
    echo "profile: $(grep -h 'Finished' "$LOG" | tail -1)"
    echo "profile_name=$PROFILE"
    echo "binaries_copied=$copied"
  } > "$OUT/BUILD.txt"
  echo "artifacts -> $OUT ($copied binaries)" >> "$LOG"
else
  echo "build failed (exit=$code); no artifacts copied" >> "$LOG"
fi

target-slot release "$n" >> "$LOG" 2>&1 || true
