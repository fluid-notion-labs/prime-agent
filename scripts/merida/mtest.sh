#!/usr/bin/env bash
# mtest: manual test of pa-merida on a PRIVATE daemon. Never touches the live daemon or ~/.prime sessions.
# usage: mtest.sh up [binary] | status | stop | shot [file]
set -u
ROOT=${MTEST_DIR:-/tmp/mtest-$(id -u)}
SOCK=$ROOT/daemon.sock; AGENT=$ROOT/agent
DLOG=$ROOT/daemon.log; MLOG=$ROOT/merida.log
LIVE_AGENT=$HOME/.prime/agent
alive(){ [ -f "$1" ] && kill -0 "$(cat "$1")" 2>/dev/null; }
# scrub inherited prime-agent env so nothing points at the live daemon or agent dir
clean_env(){ for v in $(env | grep -o '^PRIME_AGENT[A-Z_]*'); do unset "$v"; done; }
newest(){ ls -t /mnt/data/releases/cfg/*/pa-merida 2>/dev/null | head -1; }
case "${1:-status}" in
up)
  BIN=${2:-$(newest)}; [ -x "$BIN" ] || { echo "no binary: $BIN"; exit 1; }
  mkdir -p "$ROOT" "$AGENT"
  for f in auth.json settings.json models.json; do [ -e "$LIVE_AGENT/$f" ] && ln -sfn "$LIVE_AGENT/$f" "$AGENT/$f"; done
  clean_env
  export PRIME_AGENT_CODING_AGENT_DIR=$AGENT PRIME_AGENT_DAEMON_SOCKET=$SOCK
  [ -d "$LIVE_AGENT/kernel-venv" ] && export PRIME_AGENT_KERNEL_VENV=$LIVE_AGENT/kernel-venv
  if alive $ROOT/daemon.pid; then echo "daemon already up pid $(cat $ROOT/daemon.pid)"; else
    rm -f "$SOCK"; : > "$DLOG"
    setsid nohup ~/.local/bin/prime-agent --mode daemon --daemon-socket "$SOCK" </dev/null >>"$DLOG" 2>&1 &
    echo $! > $ROOT/daemon.pid
    for i in $(seq 40); do [ -S "$SOCK" ] && break; sleep 0.5; done
    [ -S "$SOCK" ] || { echo "daemon socket never appeared; see $DLOG"; tail -5 "$DLOG"; exit 1; }
  fi
  if alive $ROOT/merida.pid; then echo "merida already up pid $(cat $ROOT/merida.pid)"; else
    echo "$BIN" > $ROOT/binary; : > "$MLOG"
    cd "$ROOT"; export WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-wayland-1}
    setsid nohup "$BIN" --daemon-socket "$SOCK" </dev/null >>"$MLOG" 2>&1 &
    echo $! > $ROOT/merida.pid; sleep 3
    alive $ROOT/merida.pid || { echo "merida died; see $MLOG"; tail -5 "$MLOG"; exit 1; }
  fi
  "$0" status ;;
status)
  echo "root=$ROOT socket=$SOCK"
  alive $ROOT/daemon.pid && echo "daemon pid $(cat $ROOT/daemon.pid) UP" || echo "daemon DOWN"
  alive $ROOT/merida.pid && echo "merida pid $(cat $ROOT/merida.pid) UP ($(cat $ROOT/binary 2>/dev/null))" || echo "merida DOWN"
  echo "logs: $DLOG $MLOG"
  [ -S "$SOCK" ] && (clean_env; ~/.local/bin/prime-agent list --daemon-socket "$SOCK" 2>&1 | head -8) ;;
stop)
  for n in merida daemon; do
    if alive $ROOT/$n.pid; then kill "$(cat $ROOT/$n.pid)"; sleep 1; alive $ROOT/$n.pid && kill -9 "$(cat $ROOT/$n.pid)"; echo "stopped $n"; fi
    rm -f $ROOT/$n.pid
  done; rm -f "$SOCK" ;;
shot)
  OUT=${2:-$ROOT/shot-$(date +%H%M%S).png}; mkdir -p "$ROOT"
  WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-wayland-1} grim "$OUT" && echo "$OUT" ;;
*) echo "usage: mtest.sh up [binary] | status | stop | shot [file]"; exit 2 ;;
esac
