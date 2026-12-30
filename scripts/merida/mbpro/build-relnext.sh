#!/bin/bash
set -uo pipefail
export PATH=$HOME/bin:$PATH
LOG=$HOME/build-relnext.log
echo "start $(date)" > "$LOG"
cd $HOME/Projects/buildbot/repos/prime-agent
git fetch origin release/next >> "$LOG" 2>&1
WT=$HOME/Projects/buildbot/repos/prime-agent-relnext
git worktree remove "$WT" --force 2>/dev/null || true
git worktree add "$WT" origin/release/next --detach >> "$LOG" 2>&1
cd "$WT"
target-slot refresh-base "$WT" >> "$LOG" 2>&1
SLOT=$(target-slot acquire)
echo "slot=$SLOT" >> "$LOG"
target-slot cargo "$SLOT" -- build --profile dist --locked -p pa-cli --bin prime-agent -p pa-merida -p pa-daemon >> "$LOG" 2>&1
echo "exit=$? $(date)" >> "$LOG"
