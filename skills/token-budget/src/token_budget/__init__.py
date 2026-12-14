"""Prime Agent token-budget skill: track anthropic API usage across sessions."""
from __future__ import annotations
import json
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any

_DIRS = [Path.home() / ".prime" / "agent" / "sessions",
         Path.home() / ".prime" / "agent" / "session-artifacts"]
_WINDOW_H = 5
_MIN_GAP_H = 5
_MAX_AGE_DAYS = 8
_HISTORY_DAYS = 7

def status() -> dict[str, Any]:
    """Return token budget status."""
    msgs = _load()
    return {"error": "no data"} if not msgs else {
        "window": _window(msgs),
        "history_7d": _history(msgs),
        "timestamp": datetime.now(timezone.utc).isoformat().replace("+00:00", "Z"),
    }

def _load() -> list[dict[str, Any]]:
    """Load anthropic assistant messages, deduplicated by responseId."""
    msgs, seen = [], set()
    cutoff = datetime.now(timezone.utc) - timedelta(days=_MAX_AGE_DAYS)
    for d in _DIRS:
        if not d.exists(): continue
        for f in d.rglob("*.jsonl"):
            if datetime.fromtimestamp(f.stat().st_mtime, tz=timezone.utc) < cutoff:
                continue
            for line in f.open():
                if not line.strip(): continue
                try:
                    data = json.loads(line)
                    msg = data.get("message", {})
                    if msg.get("role") != "assistant" or msg.get("provider") != "anthropic":
                        continue
                    ts = data.get("timestamp")
                    if not ts: continue
                    rid = msg.get("responseId", ts)
                    if rid in seen: continue
                    seen.add(rid)
                    msgs.append({"ts": ts, "model": msg.get("model"), "usage": msg.get("usage", {})})
                except json.JSONDecodeError: pass
    msgs.sort(key=lambda m: m["ts"])
    return msgs

def _window(msgs: list[dict]) -> dict:
    """Analyze current 5-hour window."""
    ws = None
    for i in range(1, len(msgs)):
        gap_h = (datetime.fromisoformat(msgs[i]["ts"].replace("Z", "+00:00")) -
                 datetime.fromisoformat(msgs[i-1]["ts"].replace("Z", "+00:00"))).total_seconds() / 3600
        if gap_h > _MIN_GAP_H:
            ws = datetime.fromisoformat(msgs[i]["ts"].replace("Z", "+00:00"))
            break
    if ws is None:
        ws = datetime.fromisoformat(msgs[-1]["ts"].replace("Z", "+00:00"))
    we = ws + timedelta(hours=_WINDOW_H)
    by_model, totals = {}, [0]*5
    for m in msgs:
        mt = datetime.fromisoformat(m["ts"].replace("Z", "+00:00"))
        if not (ws <= mt < we): continue
        u = m["usage"]
        mod = m["model"] or "unknown"
        if mod not in by_model:
            by_model[mod] = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0, "cost": 0.0}
        by_model[mod]["input"] += u.get("input", 0)
        by_model[mod]["output"] += u.get("output", 0)
        by_model[mod]["cacheRead"] += u.get("cacheRead", 0)
        by_model[mod]["cacheWrite"] += u.get("cacheWrite", 0)
        by_model[mod]["total"] += u.get("totalTokens", 0)
        by_model[mod]["cost"] += u.get("cost", {}).get("total", 0)
        totals[0] += u.get("input", 0)
        totals[1] += u.get("output", 0)
        totals[2] += u.get("cacheRead", 0)
        totals[3] += u.get("cacheWrite", 0)
        totals[4] += u.get("cost", {}).get("total", 0)
    ml = max(0, int((we - datetime.now(timezone.utc)).total_seconds() / 60))
    return {"window_start": ws.isoformat().replace("+00:00", "Z"),
            "window_end": we.isoformat().replace("+00:00", "Z"),
            "minutes_left": ml, "opus_window_open": 0 < ml <= 30,
            "by_model": by_model,
            "total": {"input": totals[0], "output": totals[1], "cacheRead": totals[2],
                      "cacheWrite": totals[3], "total": sum(totals[:4]), "cost": round(totals[4], 6)}}

def _history(msgs: list[dict]) -> dict:
    """Analyze last 7 days."""
    cutoff = datetime.now(timezone.utc) - timedelta(days=_HISTORY_DAYS)
    h_msgs = [m for m in msgs if datetime.fromisoformat(m["ts"].replace("Z", "+00:00")) >= cutoff]
    if not h_msgs: return {"days": 0, "cost": 0.0}
    cost = sum(m["usage"].get("cost", {}).get("total", 0) for m in h_msgs)
    tokens = sum(m["usage"].get("totalTokens", 0) for m in h_msgs)
    return {"days": _HISTORY_DAYS, "messages": len(h_msgs), "total_tokens": tokens, "cost": round(cost, 6)}
