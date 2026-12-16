# Merida Interaction Stories: Live Relay Run Findings

**Run timestamp**: 2026-12-16 15:50:29
**PA_RELAY_URL**: `ws://localhost:8642/relay` (normalized: `http://localhost:8642`)

## Summary Table

| Story | Scenario | Steps Total | Passed | Skipped | Status | Duration | A11y Gap / Failure Details |
|-------|----------|-------------|--------|---------|--------|----------|----------------------------|
| Click the composer to focus it | Textbox receives focus after click | 4 | 4 | 0 | **PASS** | 0.16s | - |
| Click the composer to focus it | Typing is received after click | 4 | 4 | 0 | **PASS** | 0.65s | - |
| Send a message while idle | Message appears in transcript and daemon queues it | 7 | 6 | 1 | **PASS** | 0.61s | - |
| Attach merida to a session that is already mid-turn | Busy indicator is visible on attach | 3 | 3 | 0 | **PASS** | 0.01s | - |
| Attach merida to a session that is already mid-turn | Transcript shows existing history on attach | 3 | 3 | 0 | **PASS** | 0.02s | - |
| Composer Motions & Word Kill | Word motion and kill | 8 | 8 | 0 | **PASS** | 0.66s | - |
| Early Input Queuing | Input queued while connecting | 5 | 2 | 0 | **FAIL** | 2.05s | static_text 'Connecting' not found within 2.0s |
| Send a message while the agent is busy | Message is queued and shown while agent is mid-turn | 7 | 4 | 0 | **FAIL** | 2.65s | list_item 'second message' in list 'Transcript' not found within 2.0s |
| Send a message while the agent is busy | Error is surfaced when daemon rejects the message | 6 | 4 | 1 | **FAIL** | 3.67s | A11Y-GAP: Daemon send rejection alert not surfaced in a11y tree |
| Send error is shown when the daemon cannot reach the model | Error alert appears after failed send | 8 | 4 | 2 | **FAIL** | 3.64s | A11Y-GAP: Send error alert not surfaced in a11y tree |
| Send error is shown when the daemon cannot reach the model | User can retry after error | 8 | 4 | 1 | **FAIL** | 0.57s | A11Y-GAP: Dismiss button has no aria_label in a11y tree |
| Settings Menu Keyboard Flow | Open settings with Ctrl-comma and navigate | 7 | 2 | 0 | **FAIL** | 2.04s | menu 'settings-menu' not found within 2.0s |
| Project Sidebar Expansion | Expand project folder in sidebar | 5 | 1 | 0 | **FAIL** | 0.01s | tree_item 'prime-agent' not found in tree |
| Tasklist Detail Inspection | Navigate tasklist with Up/Down | 6 | 3 | 0 | **FAIL** | 2.06s | list_item 'task-1' in list 'tasklist' not found within 2.0s |
| Tasklist Full-Screen Toggle | Toggle tasklist with Ctrl-T | 5 | 2 | 0 | **FAIL** | 2.08s | group 'tasklist' not found within 2.0s |
| Transcript Keyboard Scroll | Scroll transcript with PageUp/PageDown | 9 | 9 | 0 | **PASS** | 0.05s | - |
| View Filter Query Search | Type in view picker query filters results | 5 | 3 | 0 | **FAIL** | 5.22s | textbox 'vp-query' not found within 5.0s |
| View Filter Selection & Commit | Navigate and select view filter | 6 | 4 | 0 | **FAIL** | 2.06s | list_item 'UserOnly' in list 'vp-results' not found within 2.0s |
| View Picker Open & Close | Open view picker with Ctrl-P | 4 | 2 | 0 | **FAIL** | 2.06s | group 'view-picker' not found within 2.0s |
| View Picker Open & Close | Close view picker with Escape | 4 | 3 | 0 | **FAIL** | 0.02s | unrecognised step: 'no group "view-picker" is visible' |

## A11y Gaps Identified

- **A11Y-GAP: Daemon send rejection alert not surfaced in a11y tree**
- **A11Y-GAP: Dismiss button has no aria_label in a11y tree**
- **A11Y-GAP: Send error alert not surfaced in a11y tree**
- **alert 'Error' not found within 3.0s — A11Y-GAP: Send error alert not surfaced in a11y tree**
- **alert 'Message could not be sent' not found within 3.0s — A11Y-GAP: Daemon send rejection alert not surfaced in a11y tree**
- **button 'Dismiss' not found in tree — A11Y-GAP: Dismiss button has no aria_label in a11y tree**

## Binary Check

Found existing binaries (no cargo build used):
- `target/release/pa-merida`
- `/mnt/sdb1/projects/nursery/prime-agent/.jj-old/workspaces/pa-stack/target/release/prime-agent`
- `/mnt/sdb1/projects/nursery/prime-agent/.jj-old/workspaces/pa-stack/target/release/pa-merida`
- `/mnt/sdb1/projects/nursery/prime-agent/.jj-old/workspaces/merida-a11y-pass/target/debug/pa-merida`
- `/home/nick/.local/bin/pa-merida`
- `/home/nick/.local/bin/prime-agent`
