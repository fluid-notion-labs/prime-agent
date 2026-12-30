#!/usr/bin/env bash
# Self-contained pa-merida dev run. Nothing here reads ~/.prime or the live daemon.
# usage: run.sh up [--relay] [--window] [--no-merida] [--session ID] | merida [--relay] [--session ID] | down | status | shot [file] | keys <wtype args> | env | logs
#   up           private headless sway + private daemon (faux model) + merida (own window inside that sway)
#   up --window  skip sway: open merida in YOUR compositor (WAYLAND_DISPLAY from your shell), daemon still private
# Env: FAUX_TPS (faux tokens/s, default 60), FAUX_REPLY_WORDS (reply length, default 400),
#      FAUX_FILL (first N replies are one word, then the long reply repeats; for growing a session fast)
set -u
RUN=$(cd "$(dirname "$0")" && pwd)
E=$RUN/env; BIN=$RUN/bin
mkdir -p "$E/agent" "$E/home" "$E/xdg/run" "$E/xdg/data" "$E/xdg/config" "$E/project" "$RUN/logs"
chmod 700 "$E/xdg/run"
alive(){ [ -f "$1" ] && kill -0 "$(cat "$1")" 2>/dev/null; }
# scrub every inherited variable that could point at a live install
for v in $(env | grep -o '^\(PRIME_AGENT\|PI_\|PA_\)[A-Za-z_0-9]*'); do unset "$v"; done
unset DISPLAY SWAYSOCK HYPRLAND_INSTANCE_SIGNATURE WAYLAND_DISPLAY
FAUX_TPS=${FAUX_TPS:-60}; FAUX_REPLY_WORDS=${FAUX_REPLY_WORDS:-400}; FAUX_FILL=${FAUX_FILL:-0}
setenv(){
  export HOME=$E/home XDG_RUNTIME_DIR=$E/xdg/run XDG_DATA_HOME=$E/xdg/data XDG_CONFIG_HOME=$E/xdg/config XDG_CACHE_HOME=$E/xdg/cache
  export PRIME_AGENT_CODING_AGENT_DIR=$E/agent PRIME_AGENT_DAEMON_SOCKET=$E/daemon.sock PRIME_AGENT_KERNEL_VENV=$E/kernel-venv
  export PI_OFFLINE=1 PI_SKIP_VERSION_CHECK=1 PRIME_AGENT_TELEMETRY=0
  export PA_MERIDA_TRACE_FACET=1 PA_MERIDA_TRACE_FRAMES=1
}
mksession(){
  python3 - "$E/daemon.sock" "$E/faux.json" "$E/project" <<'PY'
import json,socket,sys
sock,script,cwd=sys.argv[1:4]
s=socket.socket(socket.AF_UNIX); s.settimeout(30); s.connect(sock); f=s.makefile("rw")
f.write(json.dumps({"type":"command","id":"mk","protocol":{"name":"prime-agent.daemon","version":7},"command":{"type":"create","config":{"cwd":cwd,"script":script}}})+"\n"); f.flush()
while True:
    d=json.loads(f.readline())
    if d.get("id")=="mk": print(d["data"]["activeSessionId"]); break
PY
}
start_merida(){
  if [ $RELAY = 1 ] && ! alive "$E/relay.pid"; then
    setsid nohup dev-relay serve --port 8642 </dev/null >"$RUN/logs/relay.log" 2>&1 & echo $! > "$E/relay.pid"; sleep 1
  fi
  [ $RELAY = 1 ] && export PA_RELAY_URL=http://127.0.0.1:8642
  [ -n "$SESSION" ] || SESSION=$(mksession)
  export PA_MERIDA_SESSION=$SESSION; echo "$SESSION" > "$E/session.id"
  setsid nohup "$BIN/pa-merida" --daemon-socket "$E/daemon.sock" </dev/null >"$RUN/logs/merida.log" 2>&1 &
  echo $! > "$E/merida.pid"; sleep 4; "$0" status
}
case "${1:-status}" in
env) setenv; env | grep -E '^(HOME|XDG_|PRIME_AGENT|PI_|PA_|WAYLAND|RUST)' | sort ;;
up)
  shift; RELAY=0; OWN=1; SESSION=""; NOMERIDA=0
  while [ $# -gt 0 ]; do case "$1" in --relay) RELAY=1;; --window) OWN=0;; --session) SESSION=$2; shift;; --no-merida) NOMERIDA=1;; esac; shift; done
  "$0" down >/dev/null 2>&1
  setenv
  python3 - "$FAUX_TPS" "$FAUX_REPLY_WORDS" "$E/faux.json" "$FAUX_FILL" <<'PY'
import json,sys
tps,words,out,fill=int(sys.argv[1]),int(sys.argv[2]),sys.argv[3],int(sys.argv[4])
text="\n".join(" ".join(f"word{j}" for j in range(i,min(i+12,words))) for i in range(0,words,12))
json.dump({"engine":"faux","repeatLastResponse":True,"tokensPerSecond":tps,"responses":["ok"]*fill+[text]},open(out,"w"))
PY
  rm -f "$E/daemon.sock"
  PRIME_AGENT_INTERNAL_DAEMON_WORKER_SCRIPT=$E/faux.json setsid nohup "$BIN/prime-agent" --mode daemon --daemon-socket "$E/daemon.sock" </dev/null >"$RUN/logs/daemon.log" 2>&1 &
  echo $! > "$E/daemon.pid"
  for i in $(seq 60); do [ -S "$E/daemon.sock" ] && break; sleep 0.5; done
  [ -S "$E/daemon.sock" ] || { echo "daemon socket never appeared"; tail -5 "$RUN/logs/daemon.log"; exit 1; }
  if [ $OWN = 1 ]; then
    printf 'output * mode 1280x800\n' > "$E/sway.conf"
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 setsid nohup sway -c "$E/sway.conf" </dev/null >"$RUN/logs/sway.log" 2>&1 &
    echo $! > "$E/sway.pid"; sleep 3
    export WAYLAND_DISPLAY=wayland-1
  else
    export XDG_RUNTIME_DIR=${USER_XDG_RUNTIME_DIR:-/run/user/$(id -u)}
    [ -n "${USER_WAYLAND_DISPLAY:-}" ] && export WAYLAND_DISPLAY=$USER_WAYLAND_DISPLAY || export WAYLAND_DISPLAY=wayland-1
  fi
  if [ $NOMERIDA = 1 ]; then "$0" status; exit 0; fi
  start_merida ;;
merida)
  shift; RELAY=0; SESSION=""; OWN=1
  while [ $# -gt 0 ]; do case "$1" in --relay) RELAY=1;; --session) SESSION=$2; shift;; esac; shift; done
  setenv; export WAYLAND_DISPLAY=wayland-1
  alive "$E/merida.pid" && { kill "$(cat "$E/merida.pid")"; sleep 0.5; }
  start_merida ;;
down)
  for n in merida relay sway daemon; do alive "$E/$n.pid" && { kill "$(cat "$E/$n.pid")"; sleep 0.5; alive "$E/$n.pid" && kill -9 "$(cat "$E/$n.pid")"; }; rm -f "$E/$n.pid"; done
  rm -f "$E/daemon.sock" ;;
status)
  for n in daemon sway relay merida; do alive "$E/$n.pid" && echo "$n UP pid $(cat "$E/$n.pid")" || echo "$n down"; done ;;
shot)
  OUT=${2:-$RUN/runs/shot-$(date +%H%M%S).png}; mkdir -p "$(dirname "$OUT")"
  XDG_RUNTIME_DIR=$E/xdg/run WAYLAND_DISPLAY=wayland-1 grim "$OUT" && echo "$OUT" ;;
keys) shift; XDG_RUNTIME_DIR=$E/xdg/run WAYLAND_DISPLAY=wayland-1 wtype "$@" ;;
logs) tail -n 20 "$RUN"/logs/*.log ;;
*) echo "usage: run.sh up [--relay] [--window] [--no-merida] [--session ID] | merida [--relay] [--session ID] | down | status | shot [file] | keys ... | env | logs"; exit 2 ;;
esac
