#!/usr/bin/env bash
# mtest: manual test of pa-merida on a PRIVATE daemon. Never touches the live daemon or ~/.prime.
# usage: mtest.sh up [--lite|--fresh|--live-auth] [binary] | run [--lite|--live-auth] <binary> [-- <args>] | status | stop | shot [file]
# RUN mode (used by run-release.py): same private root/daemon setup as `up` (no wipe),
# then runs the given binary in the FOREGROUND with its args; stops the private daemon on exit.
# LITE mode (default for `up`, alias --fresh) = the standard test environment:
#   - fresh private root /tmp/mtest-<uid>, wiped on every `up` (sessions, agent dir, sockets)
#   - empty config: own agent dir and HOME for the daemon, no symlinks to live ~/.prime
#   - faux model: scripted replies via PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT, no auth needed
#   - no live links: live daemon, auth and sessions are never read or written
# --live-auth: keep root, symlink live auth/settings/models + kernel venv (real model, real auth).
# MTEST_DAEMON env overrides the daemon binary (default ~/.local/bin/prime-agent); used by run-release selftest.
set -u
SELF=$(readlink -f "$0")
ROOT=${MTEST_DIR:-/tmp/mtest-$(id -u)}
SOCK=$ROOT/daemon.sock; AGENT=$ROOT/agent
DLOG=$ROOT/daemon.log; MLOG=$ROOT/merida.log
LIVE_AGENT=$HOME/.prime/agent
DAEMON=${MTEST_DAEMON:-$HOME/.local/bin/prime-agent}
alive(){ [ -f "$1" ] && kill -0 "$(cat "$1")" 2>/dev/null; }
# scrub inherited prime-agent env so nothing points at the live daemon or agent dir
clean_env(){ for v in $(env | grep -o '^\(PRIME_AGENT\|PI_\)[A-Z_]*'); do unset "$v"; done; }
newest(){ ls -t /mnt/data/releases/prime-agent/*/pa-merida 2>/dev/null | head -1; }
# setup_root <mode:lite|live> <wipe:yes|no> — private root, scrubbed env, private daemon up.
setup_root(){
  "$SELF" stop >/dev/null 2>&1
  if [ "$1" = lite ] && [ "$2" = yes ]; then
    case "$ROOT" in /tmp/mtest-*) rm -rf "$ROOT" ;; *) echo "refusing to wipe $ROOT"; exit 1 ;; esac
  fi
  mkdir -p "$ROOT" "$AGENT" "$ROOT/home"
  clean_env
  export PRIME_AGENT_CODING_AGENT_DIR=$AGENT PRIME_AGENT_DAEMON_SOCKET=$SOCK
  if [ "$1" = lite ]; then
    cat > "$ROOT/faux.json" <<'EOF'
{"engine":"faux","repeatLastResponse":true,"tokensPerSecond":60,"responses":["Hello from the faux model. This is the lite test environment."]}
EOF
    export PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT=$ROOT/faux.json DAEMON_HOME=$ROOT/home
  else
    for f in auth.json settings.json models.json; do [ -e "$LIVE_AGENT/$f" ] && ln -sfn "$LIVE_AGENT/$f" "$AGENT/$f"; done
    [ -d "$LIVE_AGENT/kernel-venv" ] && export PRIME_AGENT_KERNEL_VENV=$LIVE_AGENT/kernel-venv
  fi
  if alive $ROOT/daemon.pid; then echo "daemon already up pid $(cat $ROOT/daemon.pid)"; else
    rm -f "$SOCK"; : > "$DLOG"
    HOME=${DAEMON_HOME:-$HOME} setsid nohup "$DAEMON" --mode daemon --daemon-socket "$SOCK" </dev/null >>"$DLOG" 2>&1 &
    echo $! > $ROOT/daemon.pid
    for i in $(seq 40); do [ -S "$SOCK" ] && break; sleep 0.5; done
    [ -S "$SOCK" ] || { echo "daemon socket never appeared; see $DLOG"; tail -5 "$DLOG"; exit 1; }
  fi
}
case "${1:-status}" in
up)
  MODE=lite; shift
  while [ $# -gt 0 ]; do case "$1" in --lite|--fresh) MODE=lite ;; --live-auth) MODE=live ;; *) BINARG=$1 ;; esac; shift; done
  BIN=${BINARG:-$(newest)}; [ -x "$BIN" ] || { echo "no binary: $BIN"; exit 1; }
  setup_root "$MODE" yes
  if alive $ROOT/merida.pid; then echo "merida already up pid $(cat $ROOT/merida.pid)"; else
    echo "$BIN" > $ROOT/binary; : > "$MLOG"
    cd "$ROOT"; export WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-wayland-1}
    env -u PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT ${DAEMON_HOME:+HOME=$DAEMON_HOME} setsid nohup "$BIN" --daemon-socket "$SOCK" </dev/null >>"$MLOG" 2>&1 &
    echo $! > $ROOT/merida.pid; sleep 3
    alive $ROOT/merida.pid || { echo "merida died; see $MLOG"; tail -5 "$MLOG"; exit 1; }
  fi
  "$SELF" status ;;
run)
  # run-release.py integration: private root + daemon like `up` (never wiped), then the
  # given binary in the FOREGROUND with its args. Stops the private daemon when it exits.
  # usage: mtest.sh run [--lite|--live-auth] <binary> [-- <args...>]
  MODE=lite; BINARG=""; REST=()
  shift
  while [ $# -gt 0 ]; do
    case "$1" in
      --lite|--fresh) MODE=lite ;;
      --live-auth)    MODE=live ;;
      --)             shift; while [ $# -gt 0 ]; do REST+=("$1"); shift; done; break ;;
      *)              BINARG=$1 ;;
    esac
    shift
  done
  BIN=${BINARG:-$(newest)}; [ -x "$BIN" ] || { echo "no binary: $BIN"; exit 1; }
  setup_root "$MODE" no
  echo "$BIN" > $ROOT/binary
  cd "$ROOT"; export WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-wayland-1}
  env -u PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT ${DAEMON_HOME:+HOME=$DAEMON_HOME} "$BIN" --daemon-socket "$SOCK" "${REST[@]}"
  rc=$?
  "$SELF" stop >/dev/null 2>&1
  "$(dirname "$SELF")/scan-errors.sh" "${MTEST_RUN_DIR:-$ROOT}" "$MLOG" "$DLOG" || rc=1
  exit $rc ;;
sway-up)
  # headless sway + lite daemon + merida, all private. Drive with: mtest.sh sway-env then wtype/grim.
  BIN=${2:-$(newest)}; [ -x "$BIN" ] || { echo "no binary: $BIN"; exit 1; }
  "$SELF" stop >/dev/null 2>&1; "$SELF" sway-stop >/dev/null 2>&1
  case "$ROOT" in /tmp/mtest-*) rm -rf "$ROOT" ;; *) exit 1 ;; esac
  mkdir -p "$AGENT" "$ROOT/home" "$ROOT/run" "$ROOT/shots"; chmod 700 "$ROOT/run"
  echo '{"engine":"faux","repeatLastResponse":true,"responses":["Hello from the faux model."]}' > "$ROOT/faux.json"
  clean_env; unset WAYLAND_DISPLAY DISPLAY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE
  export PRIME_AGENT_CODING_AGENT_DIR=$AGENT PRIME_AGENT_DAEMON_SOCKET=$SOCK
  PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT=$ROOT/faux.json HOME=$ROOT/home setsid nohup ~/.local/bin/prime-agent --mode daemon --daemon-socket "$SOCK" </dev/null >"$DLOG" 2>&1 &
  echo $! > $ROOT/daemon.pid
  for i in $(seq 40); do [ -S "$SOCK" ] && break; sleep 0.5; done
  printf 'output * mode 1280x800\n' > $ROOT/sway.conf
  export XDG_RUNTIME_DIR=$ROOT/run
  WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 setsid nohup sway -c $ROOT/sway.conf </dev/null >$ROOT/sway.log 2>&1 &
  echo $! > $ROOT/sway.pid; sleep 3
  HOME=$ROOT/home WAYLAND_DISPLAY=wayland-1 setsid nohup "$BIN" --daemon-socket "$SOCK" </dev/null >"$MLOG" 2>&1 &
  echo $! > $ROOT/merida.pid; echo "$BIN" > $ROOT/binary; sleep 5
  echo "sway env: export XDG_RUNTIME_DIR=$ROOT/run WAYLAND_DISPLAY=wayland-1 (then wtype / grim)"; "$SELF" status ;;
sway-stop)
  for n in merida sway daemon; do alive $ROOT/$n.pid && kill "$(cat $ROOT/$n.pid)"; rm -f $ROOT/$n.pid; done ;;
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
*) echo "usage: mtest.sh up [--lite|--fresh|--live-auth] [binary] | run [--lite|--live-auth] <binary> [-- <args>] | status | stop | shot [file]"; exit 2 ;;
esac
