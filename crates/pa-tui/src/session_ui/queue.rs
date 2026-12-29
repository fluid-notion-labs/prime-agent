//! Browsing, reordering, and editing the parked steering/follow-up messages. The browse walks the
//! user-typed items only (operator decision 2026-10-16): internal prompts are a separate channel,
//! shown only as the strip's condensed row.
use super::{
    anyhow, AgentView, DaemonClient, DaemonCommand, Duration, Map, QueueBrowseDirection, QueueLane,
    Result, SessionUi, Value, UI_REQUEST_TIMEOUT_MS,
};

/// The stable lease key for the queue-edit input pause: one held pause per
/// session at a time, scoped to this connection by the supervisor.
const QUEUE_EDIT_LEASE_KEY: &str = "tui-queue-edit";

/// The daemon input-pause lease held while a queued message is browsed/edited.
/// Acquire and release ride background tasks so the key path and paint never
/// wait on the daemon; the lease is connection-scoped, so a dropped client
/// releases it. `wanted` tracks the browse, `acquiring` fences a slow acquire,
/// and `held` is the (pause id, session) once the acquire reply lands.
#[derive(Default)]
pub(super) struct QueueEditPause {
    wanted: bool,
    acquiring: bool,
    held: Option<(String, String)>,
}

impl SessionUi {
    pub(crate) fn sync_queue_selection(&mut self, view: &mut AgentView) {
        view.queue_selected = self.queue_selection.selected().cloned();
        // Hold the daemon's queued input while a parked message is browsed, and
        // release it the moment the browse ends, so an edit is applied before the
        // item can be delivered. This sync is the choke point every browse/reset
        // path passes through, so no reset can strand the pause.
        if self.queue_selection.is_browsing() {
            let mut pause = self.queue_edit_pause.lock().unwrap();
            if pause.wanted || pause.acquiring || pause.held.is_some() {
                pause.wanted = true;
                return;
            }
            pause.wanted = true;
            pause.acquiring = true;
            let shared = std::sync::Arc::clone(&self.queue_edit_pause);
            let client = self.client.clone();
            let session_id = self.active_session_id.clone();
            drop(pause);
            tokio::spawn(async move {
                let reply = tokio::time::timeout(
                    Duration::from_millis(UI_REQUEST_TIMEOUT_MS),
                    client.request_ok(DaemonCommand::AcquireSessionInputPause {
                        id: None,
                        active_session_id: session_id.clone(),
                        lease_key: QUEUE_EDIT_LEASE_KEY.to_string(),
                        rest: Map::default(),
                    }),
                )
                .await;
                let pause_id = reply.ok().and_then(Result::ok).and_then(|data| {
                    data.get("pauseId")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
                let mut pause = shared.lock().unwrap();
                pause.acquiring = false;
                let Some(pause_id) = pause_id else { return };
                if pause.wanted {
                    pause.held = Some((pause_id, session_id));
                } else {
                    // The browse ended while the acquire was in flight: lift it at once.
                    drop(pause);
                    tokio::spawn(release_input_pause(client, session_id, pause_id));
                }
            });
        } else {
            self.release_queue_edit_pause();
        }
    }

    /// Release any held queue-edit pause (browse end, session switch, detach).
    /// A still-in-flight acquire releases itself when its reply lands.
    pub(super) fn release_queue_edit_pause(&self) {
        let mut pause = self.queue_edit_pause.lock().unwrap();
        pause.wanted = false;
        let Some((pause_id, session_id)) = pause.held.take() else {
            return;
        };
        let client = self.client.clone();
        drop(pause);
        tokio::spawn(release_input_pause(client, session_id, pause_id));
    }

    /// Report a queue-edit adoption event (`tui queue edited`), fire-and-forget.
    fn emit_queue_edit(&self, action: &'static str) {
        if let Some(telemetry) = self.telemetry.clone() {
            tokio::spawn(async move {
                telemetry.queue_edited(action).await;
            });
        }
    }

    /// Move the selection one parked message older/newer and show it in the editor. Entering the
    /// browse stashes the editor draft; reaching the draft again restores it.
    pub(crate) fn browse_queue_selection(
        &mut self,
        direction: QueueBrowseDirection,
        view: &mut AgentView,
    ) {
        let entering = !self.queue_selection.is_browsing();
        let text = self
            .queue_selection
            .browse(&view.queued, &view.editor.get_text(), direction);
        if let Some(text) = text {
            view.editor.set_text(&text);
        }
        // Entering the browse (first selection of a parked message) is the
        // queue-edit adoption signal; per-arrow moves are not.
        if entering && self.queue_selection.is_browsing() {
            self.emit_queue_edit("select");
        }
        self.sync_queue_selection(view);
    }

    /// Send one `mutate_queued_message` and return its status string (every outcome answers
    /// `success` with `{ status }`; only a malformed request fails the command).
    async fn queue_mutation(
        &self,
        lane: QueueLane,
        index: usize,
        expected_text: &str,
        mutation: Value,
    ) -> Result<Option<String>> {
        let data = self
            .bounded_request(
                Duration::from_millis(UI_REQUEST_TIMEOUT_MS),
                DaemonCommand::MutateQueuedMessage {
                    id: None,
                    active_session_id: self.active_session_id.clone(),
                    lane: Value::String(lane.wire_name().to_string()),
                    index: index as u64,
                    expected_text: expected_text.to_string(),
                    mutation,
                    rest: Map::default(),
                },
            )
            .await
            .map_err(|error| anyhow!("{error:#}"))?;
        Ok(data
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_string))
    }

    /// Swap the selected message with the adjacent user message in its lane (a silent no-op at the
    /// lane's first/last user message); the move is mirrored locally — the `session_action_update`
    /// event may land after the response.
    pub(crate) async fn move_queue_selection(
        &mut self,
        direction: i64,
        view: &mut AgentView,
    ) -> Result<()> {
        let Some(selected) = self.queue_selection.selected().cloned() else {
            return Ok(());
        };
        // Internal items keep their positions: the swap partner is the adjacent user item, so
        // the daemon's move direction spans any internal items between the two.
        let Some(target) = self.queue_selection.reorder_target(direction) else {
            return Ok(());
        };
        let status = self
            .queue_mutation(
                selected.lane,
                selected.index,
                &selected.text,
                serde_json::json!({ "type": "move", "direction": target as i64 - selected.index as i64 }),
            )
            .await;
        match status {
            Ok(Some(status)) if status == "applied" => {
                self.emit_queue_edit("reorder");
                crate::queued::mirror_lane_move(
                    &mut view.queued,
                    selected.lane,
                    selected.index,
                    target,
                );
                self.queue_selection.refresh_at(
                    &view.queued,
                    selected.lane,
                    target,
                    &selected.text,
                );
                self.sync_queue_selection(view);
                self.dirty = true;
            }
            Ok(Some(status)) => self.note(&queue_mutation_status_note(&status, false), view),
            // A malformed request (never sent by this build) surfaces the
            // daemon error like every other command.
            Ok(None) => {}
            Err(error) => self.note(&format!("{error:#}"), view),
        }
        Ok(())
    }

    /// Apply the edited editor text to the selected parked message: empty text deletes it;
    /// otherwise the edit replaces it and moves it to `target_lane` (Enter steers).
    pub(crate) async fn apply_queue_selection(
        &mut self,
        text: &str,
        target_lane: QueueLane,
        view: &mut AgentView,
    ) -> Result<()> {
        let Some(selected) = self.queue_selection.selected().cloned() else {
            return Ok(());
        };
        let trimmed = text.trim();
        // `images` stays absent on a replace: the server keeps the item's
        // attachments (some markers cannot be resolved by this client).
        let mutation = if trimmed.is_empty() {
            serde_json::json!({ "type": "delete" })
        } else {
            serde_json::json!({ "type": "replace", "text": trimmed, "lane": target_lane.wire_name() })
        };
        let status = self
            .queue_mutation(selected.lane, selected.index, &selected.text, mutation)
            .await;
        match status {
            Ok(Some(status)) if status == "applied" => {
                self.emit_queue_edit(if trimmed.is_empty() { "delete" } else { "edit" });
                if !trimmed.is_empty() {
                    view.editor.add_to_history(trimmed);
                }
                let draft = self.queue_selection.reset();
                view.editor.set_text(&draft);
            }
            Ok(Some(status)) => {
                // Enter submissions clear the editor before the mutation;
                // a failed edit returns to the editor, never swallowed.
                view.editor.set_text(text);
                self.note(&queue_mutation_status_note(&status, true), view);
            }
            Ok(None) => {}
            Err(error) => {
                view.editor.set_text(text);
                self.note(&format!("{error:#}"), view);
            }
        }
        self.sync_queue_selection(view);
        self.dirty = true;
        Ok(())
    }
}

/// One bounded background release of a queue-edit input pause. Shared by the
/// browse-end release and the acquire task that lands after the browse ended.
async fn release_input_pause(client: DaemonClient, session_id: String, pause_id: String) {
    let _ = tokio::time::timeout(
        Duration::from_millis(UI_REQUEST_TIMEOUT_MS),
        client.request_ok(DaemonCommand::ReleaseSessionInputPause {
            id: None,
            active_session_id: session_id,
            pause_id,
            rest: Map::default(),
        }),
    )
    .await;
}

/// The mutation status vocabulary (`applied`, `rejected`, `invalid`,
/// `unsupported`) maps to the status rows; `is_edit` picks the edit phrasing.
fn queue_mutation_status_note(status: &str, is_edit: bool) -> String {
    match status {
        "invalid" => {
            "Edited command is not a valid session command; edit kept in the editor".to_string()
        }
        "unsupported" => "Queue editing requires a newer daemon".to_string(),
        _ if is_edit => "Queue changed; edit kept in the editor".to_string(),
        _ => "Queue changed; reorder not applied".to_string(),
    }
}

#[cfg(all(test, unix))]
mod queue_edit_pause_tests {
    use super::*;
    use crate::queued::QueuedMessages;
    use crate::view::AgentView;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    /// Poll until the recording daemon link has seen `kind` (observable
    /// readiness; the outer timeout bounds it).
    async fn wait_for_command(recorded: &Arc<Mutex<Vec<Value>>>, kind: &str) {
        loop {
            if recorded.lock().unwrap().iter().any(|c| c["type"] == kind) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    /// Browsing a parked message holds the daemon's queued input (acquire on
    /// browse entry) and releases it only after the replace lands, so the item
    /// is never delivered with its old text mid-edit.
    #[tokio::test]
    async fn browsing_a_queued_message_pauses_input_until_the_edit_applies() {
        tokio::time::timeout(Duration::from_secs(10), async {
            let dir = tempfile::tempdir().unwrap();
            let socket = dir.path().join("queue-edit.sock");
            let recorded: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&recorded);
            let (mut session, server) = super::super::lifecycle::mock_session_with_handler(
                &socket,
                tokio::sync::mpsc::unbounded_channel().0,
                &[],
                move |kind, command| {
                    sink.lock().unwrap().push(command.clone());
                    match kind {
                        "acquire_session_input_pause" => Some(json!({ "pauseId": "pause-1" })),
                        "mutate_queued_message" => Some(json!({ "status": "applied" })),
                        _ => None,
                    }
                },
            )
            .await;
            let mut view = AgentView::new(crate::theme::Theme::builtin(
                "prime",
                crate::theme::ColorMode::TrueColor,
            ));
            view.queued = QueuedMessages {
                follow_ups: vec!["old".to_string()],
                ..Default::default()
            };
            // Enter the browse: the parked item lands in the editor, input pauses.
            session.browse_queue_selection(QueueBrowseDirection::Older, &mut view);
            assert_eq!(view.editor.get_text(), "old");
            wait_for_command(&recorded, "acquire_session_input_pause").await;
            // Edit, then apply: the replace must land before the release.
            view.editor.set_text("new");
            session
                .apply_queue_selection("new", QueueLane::Steering, &mut view)
                .await
                .unwrap();
            wait_for_command(&recorded, "release_session_input_pause").await;

            let commands = recorded.lock().unwrap();
            let kinds: Vec<&str> = commands
                .iter()
                .map(|c| c["type"].as_str().unwrap())
                .collect();
            let acquire = kinds
                .iter()
                .position(|k| *k == "acquire_session_input_pause")
                .unwrap();
            let mutate = kinds
                .iter()
                .position(|k| *k == "mutate_queued_message")
                .unwrap();
            let release = kinds
                .iter()
                .position(|k| *k == "release_session_input_pause")
                .unwrap();
            assert!(
                acquire < mutate && mutate < release,
                "command order: {kinds:?}"
            );
            let session_id = session.active_session_id.clone();
            assert_eq!(
                commands[acquire],
                json!({
                    "type": "acquire_session_input_pause",
                    "activeSessionId": session_id,
                    "leaseKey": "tui-queue-edit",
                })
            );
            assert_eq!(
                commands[mutate],
                json!({
                    "type": "mutate_queued_message",
                    "activeSessionId": session_id,
                    "lane": "followUp",
                    "index": 0,
                    "expectedText": "old",
                    "mutation": { "type": "replace", "text": "new", "lane": "steering" },
                })
            );
            assert_eq!(
                commands[release],
                json!({
                    "type": "release_session_input_pause",
                    "activeSessionId": session_id,
                    "pauseId": "pause-1",
                })
            );
            drop(session);
            server.abort();
        })
        .await
        .expect("queue-edit pause flow completes within ten seconds");
    }
}
