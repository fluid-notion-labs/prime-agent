# merida-stubd notes

Branch feat/merida-stubd (off feat/merida-live-fixtures). Build: tmp/final-target.

## What works
- `pa-merida-stubd --script F --socket S --log L`: hello, list, attach, get_rlm_children, prompt replies (per-script `prompt_replies`, last repeats), events after `after_attach` / `after_prompt` with `delay_ms`. JSONL log of every received/sent frame.
- Verified by hand with a raw socket client: busy-reject (1st prompt success:false, 2nd ok), turn-error (turn_started then turn_end+error).
- pa-merida (debug) attached to the stub via `PA_MERIDA_SOCKET`: stub log shows list, attach, get_rlm_children.
- Runner: `--stub-map` (tag -> script), `--stubd-bin`, `--merida-bin`; starts stub + pa-merida per scenario with pinned `PA_RELAY_SESSION`, `PA_RELAY_URL` as http://; 'daemon receives / did not receive' steps read the stub log. Without these flags the live mode is unchanged.
- send_busy story: per-scenario tags busy-queue / busy-reject (queued scenario needs the live daemon).

## Not green
- Last full runs (before the pinned-session change) failed: stub saw no `prompt` after Enter, so no turn_started / alert. Cause not confirmed: keys likely did not reach the stub-connected pa-merida (relay session routing). The run with pinned PA_RELAY_SESSION was cut off; result unknown.
- 14 live regression scenarios: NOT re-run.
- Second pass: not done. Seams (PA_MERIDA_SLOW_ATTACH_MS etc.) kept.

## Gotchas
- PA_RELAY_URL for pa-merida must be http://host:port (not ws://).
- Relay `sessions` lists only sessions with inputs; a fresh pa-merida is not listed.
- dev-relay dies with a bash() call unless started persistent=True.

## Headless (added)
tests/a11y_headless.rs now has 3 stub tests: busy-reject, turn-error, error-then-ok. Each spawns pa-merida-stubd (CARGO_BIN_EXE), connects the real wiring::launch to it, drives the real MeridaApp in gpui test-support (no display, no relay). `cargo test -p pa-merida --test a11y_headless`: 14/14 pass (11 old + 3 stub), 1.1 s.
The relay-based stub mode in the runner stays unverified (keys did not reach the stub pa-merida).
