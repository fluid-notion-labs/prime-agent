#!/usr/bin/env bash
# mb-build-watch.sh - watch a build running on mbpro.
# Polls the newest build log over ssh, prints the log tail and swap use, exits when the log has an `exit=` line.
# On swap over the limit or an OOM kill it prints a -j4 restart command (-j6 builds are the usual trouble).
# usage: mb-build-watch.sh [--once] [remote-log-path]
# env:   MB_HOST (default nick@192.168.1.172), WATCH_INTERVAL (sec, default 75), WATCH_SWAP_MB (default 3072)
# exit:  0 build ok, 1 build failed, 2 no log, 3 ssh failed; --once: 0 running or ok, 1 failed, 4 memory guard
set -u
MB_HOST=${MB_HOST:-nick@192.168.1.172}
SSH_OPTS=(-o ControlMaster=auto -o ControlPath=/tmp/ssh-mb-bt -o ControlPersist=300 -o ConnectTimeout=8 -o BatchMode=yes)
INTERVAL=${WATCH_INTERVAL:-75}
SWAP_MB=${WATCH_SWAP_MB:-3072}

# Remote side: print the poll record for log $1 (or the newest log when empty).
REMOTE_POLL='log=$1
if [ -z "$log" ]; then
  log=$(ls -t ~/Projects/buildbot/repos/prime-agent/tmp/direct-*.log ~/Projects/buildbot/queue/*release-build*.log 2>/dev/null | head -1)
fi
echo "log=$log"
[ -n "$log" ] || exit 0
echo "swap_used_mb=$(free -m | awk "/Swap/{print \$3}")"
grep -m1 "^exit=" "$log" || true
grep -qE "signal: 9|Killed|out of memory" "$log" && echo oom=1
echo "tail=$(tail -n 2 "$log" | tr "\n" " ")"'

# Parse one poll record on stdin. Prints key=value lines: log, state, exit, swap_mb, oom, guard, tail.
parse_poll() {
  local swap_limit=${1:-$SWAP_MB} log="" swap="" code="" oom=0 tail="" line
  while IFS= read -r line; do
    case $line in
      log=*) log=${line#log=} ;;
      swap_used_mb=*) swap=${line#swap_used_mb=} ;;
      exit=*) code=${line#exit=} ;;
      oom=1) oom=1 ;;
      tail=*) tail=${line#tail=} ;;
    esac
  done
  local state=running guard=0
  if [ -n "$code" ]; then
    if [ "$code" = 0 ]; then state=ok; else state=failed; fi
  fi
  if [ "$oom" = 1 ] || { [[ $swap =~ ^[0-9]+$ ]] && [ "$swap" -gt "$swap_limit" ]; }; then guard=1; fi
  printf 'log=%s\nstate=%s\nexit=%s\nswap_mb=%s\noom=%s\nguard=%s\ntail=%s\n' \
    "$log" "$state" "$code" "$swap" "$oom" "$guard" "$tail"
}

restart_hint() {
  echo "MEMORY GUARD: swap over ${SWAP_MB}MB or OOM kill seen. Restart at -j4 (not -j6):"
  echo "  ssh ${SSH_OPTS[*]} $MB_HOST 'cd ~/Projects/buildbot/repos/prime-agent && ~/bin/target-slot --repo prime-agent cargo 1 -- build --release -p pa-merida -j4'"
}

poll() {
  ssh "${SSH_OPTS[@]}" "$MB_HOST" bash -c "'$REMOTE_POLL'" _ "${1:-}" 2>/dev/null
}

main() {
  local once=0 log=""
  if [ "${1:-}" = "--once" ]; then once=1; shift; fi
  log=${1:-}
  local start out parsed state guard warned=0 elapsed
  start=$(date +%s)
  while :; do
    out=$(poll "$log") || out=""
    if [ -z "$out" ]; then echo "ssh failed"; return 3; fi
    parsed=$(printf '%s\n' "$out" | parse_poll)
    state=$(sed -n 's/^state=//p' <<<"$parsed")
    guard=$(sed -n 's/^guard=//p' <<<"$parsed")
    log=$(sed -n 's/^log=//p' <<<"$parsed")
    if [ -z "$log" ]; then echo "no build log found on mbpro"; return 2; fi
    elapsed=$(( $(date +%s) - start ))
    echo "[${elapsed}s] $log state=$state swap=$(sed -n 's/^swap_mb=//p' <<<"$parsed")MB $(sed -n 's/^tail=//p' <<<"$parsed")"
    [ "$state" = running ] || { echo "build finished: exit=$(sed -n 's/^exit=//p' <<<"$parsed")"; [ "$state" = ok ] && return 0 || return 1; }
    if [ "$guard" = 1 ] && [ "$warned" = 0 ]; then restart_hint; warned=1; [ "$once" = 1 ] && return 4; fi
    [ "$once" = 1 ] && return 0
    sleep "$INTERVAL"
  done
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then main "$@"; fi
