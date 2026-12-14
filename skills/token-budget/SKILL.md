---
name: token-budget
description: Track anthropic API token usage and cost across sessions. Monitor current 5-hour windows and 7-day history. Detect when opus window opens (< 30 min left).
---

# Token Budget

Tracks anthropic API usage by reading session JSONL files. Finds 5-hour windows (starting after gaps > 5h), calculates tokens per model, and maintains a 7-day history.

## API

- `token_budget.status()` — returns dict with `window` (current 5-hour window stats), `history_7d` (7-day aggregate), and `timestamp`.

Window dict: `window_start`, `window_end`, `minutes_left`, `opus_window_open` (bool, true when < 30 min left), `by_model` (tokens per model), `total` (input/output/cache/cost).

## CLI

```
token-budget
```

Prints JSON status or errors.

## Rules

- Reads ~/.prime/agent/sessions and ~/.prime/agent/session-artifacts
- Filters: provider == anthropic only
- Dedupes by responseId
- Skips files older than 8 days
- Window logic: first message after gap > 5h = window start, then 5h window
- Stdlib only; no dependencies
