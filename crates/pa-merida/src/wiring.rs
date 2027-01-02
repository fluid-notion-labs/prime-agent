//! Live wiring: turns the gpui skeleton into a real daemon client. The
//! connect loop drives `AppState::set_status`, the event pump demuxes wire
//! frames into transcript rows, and [`DaemonSink`] routes composer sends
//! through [`DaemonClient::send_prompt`].

use std::path::Path;
use std::time::Duration;

use pa_types::daemon::PromptMode;
use serde_json::Value;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tracing::{debug, warn};

use crate::app_state::{ConnectionStatus, MessageSink, TranscriptRow, UiUpdate};
use crate::current_model::CurrentModel;
use crate::daemon_client::{DaemonClient, DaemonEvent};
use crate::devforge::{parse_directive, DevforgeCmd, DevforgeSeam};
use crate::model_chooser::ModelEntry;
use crate::rolling_model::RollingModel;
use crate::session_tree_model::{SessionListRequest, SessionTreeModel};
use crate::task_item::TaskItem;
use crate::transcript::TranscriptModel;

/// Connect attempts before giving up (1s then 2s between attempts).
const CONNECT_ATTEMPTS: u32 = 3;
const CONNECT_BACKOFF_MS: u64 = 1_000;

#[derive(Clone)]
struct SessionScope {
    session: String,
    generation: u64,
}

impl SessionScope {
    fn send(&self, ui: &UnboundedSender<UiUpdate>, update: UiUpdate) {
        let _ = ui.send(UiUpdate::Scoped {
            session: self.session.clone(),
            generation: self.generation,
            update: Box::new(update),
        });
    }
}

/// One request from the UI to the wiring task.
#[derive(Debug, PartialEq, Eq)]
enum Outgoing {
    Prompt(String),
    ListModels,
    ListSessions(SessionListRequest),
    GetRolling,
    OpenSession(String),
    SetModel { provider: String, model_id: String },
}

/// The real sink: hands composer sends to the wiring task's outbox.
pub struct DaemonSink {
    outbox: UnboundedSender<Outgoing>,
}

impl MessageSink for DaemonSink {
    fn send_message(&mut self, text: &str) {
        let _ = self.outbox.send(Outgoing::Prompt(text.to_owned()));
    }

    fn request_models(&mut self) {
        let _ = self.outbox.send(Outgoing::ListModels);
    }

    fn request_rolling(&mut self) {
        let _ = self.outbox.send(Outgoing::GetRolling);
    }

    fn request_sessions(&mut self, request: SessionListRequest) {
        let _ = self.outbox.send(Outgoing::ListSessions(request));
    }

    fn open_session(&mut self, active_session_id: &str) {
        let _ = self
            .outbox
            .send(Outgoing::OpenSession(active_session_id.to_owned()));
    }

    fn select_model(&mut self, provider: &str, model_id: &str) {
        let _ = self.outbox.send(Outgoing::SetModel {
            provider: provider.to_owned(),
            model_id: model_id.to_owned(),
        });
    }
}

/// Start the wiring on the tokio runtime. Returns the sink the composer
/// sends through and the channel the UI pump drains into `AppState`. The
/// devforge seam's notices are forwarded into the session as `[devforge]`
/// prompts, and `devforge …` lines in assistant replies are parsed back
/// into daemon commands.
pub fn launch(
    runtime: &tokio::runtime::Handle,
    socket_path: std::path::PathBuf,
    devforge: DevforgeSeam,
) -> (DaemonSink, UnboundedReceiver<UiUpdate>) {
    let (outbox, outbox_rx) = mpsc::unbounded_channel();
    let (ui, ui_rx) = mpsc::unbounded_channel();
    runtime.spawn(run(socket_path, ui, outbox_rx, devforge));
    (DaemonSink { outbox }, ui_rx)
}

/// The whole wiring lifetime: connect (with retries), discover and attach a
/// session, then pump events and composer sends until the connection dies.
async fn run(
    socket_path: std::path::PathBuf,
    ui: UnboundedSender<UiUpdate>,
    outbox: UnboundedReceiver<Outgoing>,
    devforge: DevforgeSeam,
) {
    let _ = ui.send(UiUpdate::Status(ConnectionStatus::Connecting));
    let Some((client, events)) = connect_with_retries(&socket_path, &ui, CONNECT_ATTEMPTS).await
    else {
        let _ = ui.send(UiUpdate::Status(ConnectionStatus::Disconnected));
        return;
    };

    let Some((client, events, session)) = discover_session(client, events, &ui).await else {
        let _ = ui.send(UiUpdate::Status(ConnectionStatus::Disconnected));
        return;
    };
    #[cfg(debug_assertions)]
    if let Ok(ms_str) = std::env::var("PA_MERIDA_SLOW_ATTACH_MS") {
        if let Ok(ms) = ms_str.parse::<u64>() {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
    }
    let scope = SessionScope {
        session,
        generation: 0,
    };
    let _ = ui.send(UiUpdate::Status(ConnectionStatus::Connected {
        session: scope.session.clone(),
    }));
    spawn_startup_model(&client, scope.clone(), &ui);
    spawn_list_models(&client, scope.clone(), &ui);
    pump(client, events, scope, ui, outbox, devforge).await;
}

/// Split `provider/model-id` at the first `/` (model ids may hold more).
fn parse_model_spec(spec: &str) -> Option<(&str, &str)> {
    let (provider, model_id) = spec.split_once('/')?;
    (!provider.is_empty() && !model_id.is_empty()).then_some((provider, model_id))
}

/// Switch the session to `PA_MERIDA_MODEL` (`provider/model-id`) once after
/// attach, off the pump so a slow daemon never delays the first events. The
/// daemon saves the pick as its default model. A refusal (unknown model, no
/// credential) is shown as an error and the session keeps its model.
fn spawn_startup_model(client: &DaemonClient, scope: SessionScope, ui: &UnboundedSender<UiUpdate>) {
    let client = client.clone();
    let ui = ui.clone();
    tokio::spawn(async move {
        if let Ok(spec) = std::env::var("PA_MERIDA_MODEL") {
            match parse_model_spec(&spec) {
                None => {
                    scope.send(
                        &ui,
                        UiUpdate::Error(format!(
                            "PA_MERIDA_MODEL must be provider/model-id, got {spec:?}"
                        )),
                    );
                }
                Some((provider, model_id)) => {
                    if let Err(error) = client.set_model(&scope.session, provider, model_id).await {
                        warn!("PA_MERIDA_MODEL {spec}: {error:#}");
                        scope.send(&ui, UiUpdate::Error(format!("Model not changed: {error}")));
                    }
                }
            }
        }
        report_model(&client, &scope, &ui).await;
    });
}

/// Fetch the available models off the pump and hand them to the chooser.
fn spawn_list_models(client: &DaemonClient, scope: SessionScope, ui: &UnboundedSender<UiUpdate>) {
    let client = client.clone();
    let ui = ui.clone();
    tokio::spawn(async move {
        match client.get_available_models(&scope.session).await {
            Ok(data) => {
                scope.send(&ui, UiUpdate::Models(ModelEntry::from_reply(&data)));
            }
            Err(error) => {
                warn!("get_available_models: {error:#}");
                scope.send(
                    &ui,
                    UiUpdate::Error(format!("Could not list models: {error}")),
                );
            }
        }
    });
}

/// Fetch the rolling summaries report off the paint path.
fn spawn_rolling_report(
    client: &DaemonClient,
    scope: SessionScope,
    ui: &UnboundedSender<UiUpdate>,
) {
    let client = client.clone();
    let ui = ui.clone();
    tokio::spawn(async move {
        let model = match client.get_rolling_report(&scope.session).await {
            Ok(data) => RollingModel::from_reply(&data),
            Err(error) => {
                warn!("get_rolling_report: {error:#}");
                RollingModel::Failed(format!("Could not load rolling summaries: {error}"))
            }
        };
        scope.send(&ui, UiUpdate::Rolling(model));
    });
}

/// Refresh the session tree off the paint path.
fn spawn_session_tree_refresh(
    client: &DaemonClient,
    ui: &UnboundedSender<UiUpdate>,
    request: SessionListRequest,
) {
    let client = client.clone();
    let ui = ui.clone();
    tokio::spawn(async move {
        crate::facet_trace::log(&format!("list_all start gen={}", request.generation));
        let data = match client.list_all().await {
            Ok(data) => data,
            Err(error) => {
                warn!("list all sessions: {error:#}");
                let _ = ui.send(UiUpdate::SessionTreeError {
                    request,
                    error: format!("Could not list sessions: {error}"),
                });
                return;
            }
        };
        let tree = SessionTreeModel::from_list_reply(&data);
        crate::facet_trace::log(&format!("list_all done gen={}", request.generation));
        let _ = ui.send(UiUpdate::Sessions { request, tree });
    });
}

/// Read the session's model and thinking level and hand them to the UI.
#[tracing::instrument(level = "debug", target = "pa_merida::span", skip_all)]
async fn report_model(client: &DaemonClient, scope: &SessionScope, ui: &UnboundedSender<UiUpdate>) {
    match client.get_state(&scope.session).await {
        Ok(data) => {
            if let Some(model) = CurrentModel::from_state(&data) {
                scope.send(&ui, UiUpdate::Model(model));
            }
        }
        Err(error) => warn!("get_state: {error:#}"),
    }
}

/// Connect with 1s-doubling backoff: `None` when every attempt fails.
#[tracing::instrument(level = "debug", target = "pa_merida::span", skip_all)]
async fn connect_with_retries(
    socket_path: &Path,
    _ui: &UnboundedSender<UiUpdate>,
    attempts: u32,
) -> Option<(DaemonClient, UnboundedReceiver<DaemonEvent>)> {
    for attempt in 0..attempts {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(CONNECT_BACKOFF_MS << (attempt - 1))).await;
        }
        match DaemonClient::connect(socket_path).await {
            Ok(pair) => return Some(pair),
            Err(error) => warn!("daemon connect: {error:#}"),
        }
    }
    None
}

/// List the daemon's live sessions, attach to the one named by
/// `PA_MERIDA_SESSION` (else the first), and return the client, its event
/// stream, and the session id. With no live session it creates one; any
/// failure is reported to the UI as an error.
#[tracing::instrument(level = "debug", target = "pa_merida::span", skip_all)]
async fn discover_session(
    client: DaemonClient,
    events: UnboundedReceiver<DaemonEvent>,
    ui: &UnboundedSender<UiUpdate>,
) -> Option<(DaemonClient, UnboundedReceiver<DaemonEvent>, String)> {
    let data = match client.list().await {
        Ok(data) => data,
        Err(error) => {
            warn!("session discovery: {error:#}");
            let _ = ui.send(UiUpdate::Error(format!("Could not list sessions: {error}")));
            return None;
        }
    };
    let listed = session_id_from_list(&data, std::env::var("PA_MERIDA_SESSION").ok().as_deref());
    let session = match listed {
        Some(session) => session,
        None => {
            let cwd = std::env::current_dir().unwrap_or_default();
            match client.create(&cwd.display().to_string()).await {
                Ok(session) => session,
                Err(error) => {
                    warn!("create session: {error:#}");
                    let _ = ui.send(UiUpdate::Error(format!(
                        "Could not create a session: {error}"
                    )));
                    return None;
                }
            }
        }
    };
    let session = match client.attach(&session).await {
        Ok(session) => session,
        Err(error) => {
            warn!("attach {session}: {error:#}");
            let _ = ui.send(UiUpdate::Error(format!(
                "Could not attach to {session}: {error}"
            )));
            return None;
        }
    };
    Some((client, events, session))
}

/// The live session id from a `list` response's data: `preferred` when it is
/// listed, else the first one.
fn session_id_from_list(data: &Value, preferred: Option<&str>) -> Option<String> {
    let mut ids = data
        .get("sessions")?
        .as_array()?
        .iter()
        .filter_map(|session| session.get("activeSessionId").and_then(Value::as_str))
        .filter(|id| !id.is_empty());
    let first = ids.next()?;
    let preferred = preferred.filter(|want| *want == first || ids.any(|id| id == *want));
    Some(preferred.unwrap_or(first).to_owned())
}

/// Load the subagent children for the tasklist view.
#[tracing::instrument(level = "debug", target = "pa_merida::span", skip_all)]
async fn session_tasks(client: &DaemonClient, session: &str) -> Vec<TaskItem> {
    // cfg(debug_assertions): PA_MERIDA_TASK_FIXTURE overrides with a fixture JSON file.
    #[cfg(debug_assertions)]
    let tasks = if let Ok(fixture_path) = std::env::var("PA_MERIDA_TASK_FIXTURE") {
        match std::fs::read_to_string(&fixture_path)
            .map_err(|e| anyhow::anyhow!("{e}"))
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).map_err(Into::into))
        {
            Ok(data) => TaskItem::from_children_response(&data),
            Err(e) => {
                warn!("PA_MERIDA_TASK_FIXTURE read failed: {e:#}");
                Vec::new()
            }
        }
    } else {
        match client.get_rlm_children(session).await {
            Ok(data) => TaskItem::from_children_response(&data),
            Err(e) => {
                warn!("get_rlm_children: {e:#}");
                Vec::new()
            }
        }
    };
    #[cfg(not(debug_assertions))]
    let tasks = match client.get_rlm_children(session).await {
        Ok(data) => TaskItem::from_children_response(&data),
        Err(e) => {
            warn!("get_rlm_children: {e:#}");
            Vec::new()
        }
    };
    tasks
}

/// Pump daemon events into transcript updates and composer sends into
/// `send_prompt` requests, until the connection dies or the UI goes away.
async fn pump(
    client: DaemonClient,
    mut events: UnboundedReceiver<DaemonEvent>,
    mut scope: SessionScope,
    ui: UnboundedSender<UiUpdate>,
    mut outbox: UnboundedReceiver<Outgoing>,
    mut devforge: DevforgeSeam,
) {
    let mut model = TranscriptModel::default();
    let tasks = session_tasks(&client, &scope.session).await;
    scope.send(&ui, UiUpdate::Tasks(tasks));
    // Signal that the initial data is loaded (drains any queued early-input mode).
    let _ = ui.send(UiUpdate::Ready);
    // Directives already steered from a given assistant message id: a
    // message replays as both `message` and `message_delta` frames.
    let mut steered: std::collections::HashSet<(String, DevforgeCmd)> =
        std::collections::HashSet::new();
    let mut notices_open = true;
    loop {
        tokio::select! {
            event = events.recv() => match event {
                None => {
                    let _ = ui.send(UiUpdate::Status(ConnectionStatus::Disconnected));
                    return;
                }
                Some(event) => {
                    let event_session = match &event {
                        DaemonEvent::SessionEvent { active_session_id, .. }
                        | DaemonEvent::SnapshotChunk { active_session_id, .. } => {
                            Some(active_session_id)
                        }
                        DaemonEvent::DaemonClosing { .. } | DaemonEvent::Other(_) => None,
                    };
                    if event_session.is_some_and(|session| session != &scope.session) {
                        continue;
                    }
                    if let DaemonEvent::SessionEvent { event, .. } = &event {
                        if let Some((id, text)) = assistant_text(event) {
                            if let Some(cmd) = parse_directive(&text) {
                                if steered.insert((id, cmd.clone())) {
                                    devforge.handle.send(cmd);
                                }
                            }
                        }
                    }
                    let wire_started = std::time::Instant::now();
                    let updates = wire_update(&mut model, &event);
                    let update_count = updates.len();
                    for update in updates {
                        scope.send(&ui, update);
                    }
                    debug!(
                        target: "pa_merida::pump",
                        event = event_kind(&event),
                        backlog = events.len(),
                        updates = update_count,
                        model_rows = model.rows().len(),
                        elapsed_us = wire_started.elapsed().as_micros() as u64,
                        "wire_update"
                    );
                }
            },
            notice = devforge.notices.recv(), if notices_open => {
                let Some(notice) = notice else {
                    // A closed receiver resolves immediately on every poll.
                    notices_open = false;
                    continue;
                };
                {
                    let sender = client.clone();
                    let scope = scope.clone();
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        if let Err(error) = sender
                            .send_prompt(
                                &scope.session,
                                &format!("[devforge] {notice}"),
                                true,
                                PromptMode::Chat,
                            )
                            .await
                        {
                            warn!("devforge notice send failed: {error:#}");
                            scope.send(&ui, UiUpdate::Error(format!("send failed: {error:#}")));
                        }
                    });
                }
            },
            request = outbox.recv() => match request {
                None => return,
                Some(Outgoing::ListModels) => {
                    spawn_list_models(&client, scope.clone(), &ui);
                }
                Some(Outgoing::GetRolling) => {
                    spawn_rolling_report(&client, scope.clone(), &ui);
                }
                Some(Outgoing::ListSessions(request)) => {
                    spawn_session_tree_refresh(&client, &ui, request);
                }
                Some(Outgoing::OpenSession(target)) => {
                    if target == scope.session {
                        let _ = ui.send(UiUpdate::SessionOpened {
                            session: scope.session.clone(),
                            generation: scope.generation,
                        });
                        continue;
                    }
                    let attached_session = match client.attach(&target).await {
                        Ok(session) => session,
                        Err(error) => {
                            warn!("attach {target}: {error:#}");
                            scope.send(
                                &ui,
                                UiUpdate::Error(format!("Could not attach to {target}: {error}")),
                            );
                            continue;
                        }
                    };
                    if attached_session == scope.session {
                        let _ = ui.send(UiUpdate::SessionOpened {
                            session: scope.session.clone(),
                            generation: scope.generation,
                        });
                        continue;
                    }
                    let previous_session = scope.session.clone();
                    scope = SessionScope {
                        session: attached_session,
                        generation: scope.generation + 1,
                    };
                    model = TranscriptModel::default();
                    steered.clear();
                    let _ = ui.send(UiUpdate::SessionOpened {
                        session: scope.session.clone(),
                        generation: scope.generation,
                    });
                    if let Err(error) = client.detach(&previous_session).await {
                        warn!("detach {previous_session}: {error:#}");
                        scope.send(
                            &ui,
                            UiUpdate::Error(format!(
                                "Could not detach from {previous_session}: {error}"
                            )),
                        );
                    }
                    let task_client = client.clone();
                    let task_scope = scope.clone();
                    let task_ui = ui.clone();
                    tokio::spawn(async move {
                        let tasks = session_tasks(&task_client, &task_scope.session).await;
                        task_scope.send(&task_ui, UiUpdate::Tasks(tasks));
                    });
                    let model_client = client.clone();
                    let model_scope = scope.clone();
                    let model_ui = ui.clone();
                    tokio::spawn(async move {
                        report_model(&model_client, &model_scope, &model_ui).await;
                    });
                }
                Some(Outgoing::SetModel { provider, model_id }) => {
                    let client = client.clone();
                    let scope = scope.clone();
                    let ui = ui.clone();
                    tokio::spawn(async move {
                        match client.set_model(&scope.session, &provider, &model_id).await {
                            Ok(()) => report_model(&client, &scope, &ui).await,
                            Err(error) => {
                                warn!("set_model {provider}/{model_id}: {error:#}");
                                scope.send(
                                    &ui,
                                    UiUpdate::Error(format!("Model not changed: {error}")),
                                );
                            }
                        }
                    });
                }
                Some(Outgoing::Prompt(text)) => {
                    debug!(session = %scope.session, chars = text.len(), "composer send");
                    scope.send(&ui, UiUpdate::Busy(true));
                    let sender = client.clone();
                    let scope = scope.clone();
                    let ui = ui.clone();
                    #[cfg(debug_assertions)]
                    let queue_if_busy =
                        std::env::var("PA_MERIDA_REJECT_BUSY").as_deref() != Ok("1");
                    #[cfg(not(debug_assertions))]
                    let queue_if_busy = true;
                    tokio::spawn(async move {
                        if let Err(error) = sender
                            .send_prompt(&scope.session, &text, queue_if_busy, PromptMode::Chat)
                            .await
                        {
                            warn!("send failed: {error:#}");
                            scope.send(&ui, UiUpdate::Error("Message could not be sent".to_owned()));
                        }
                    });
                }
            },
        }
    }
}

/// Short name of a daemon event for logs: the session event's `type`, else the frame kind.
fn event_kind(event: &DaemonEvent) -> &str {
    match event {
        DaemonEvent::SessionEvent { event, .. } => event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("session_event"),
        DaemonEvent::SnapshotChunk { .. } => "snapshot_chunk",
        DaemonEvent::DaemonClosing { .. } => "daemon_closing",
        DaemonEvent::Other(_) => "other",
    }
}

/// Assistant text and message id out of a session event payload, when the
/// event carries a complete assistant message.
fn assistant_text(event: &Value) -> Option<(String, String)> {
    let message = event.get("message")?;
    if message.get("role")?.as_str()? != "assistant" {
        return None;
    }
    let id = message
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let mut text = String::new();
    if let Some(blocks) = message.get("content").and_then(Value::as_array) {
        for block in blocks {
            if block.get("type").and_then(Value::as_str) == Some("text") {
                if let Some(chunk) = block.get("text").and_then(Value::as_str) {
                    text.push_str(chunk);
                }
            }
        }
    }
    (!text.is_empty()).then_some((id, text))
}

/// Demux one wire event into UI updates; empty when nothing the UI
/// renders happened. An assistant message ends the busy state.
fn wire_update(model: &mut TranscriptModel, event: &DaemonEvent) -> Vec<UiUpdate> {
    match event {
        DaemonEvent::SnapshotChunk { messages, .. } => {
            if model.fill_snapshot(messages) {
                vec![UiUpdate::Rows(rows(model))]
            } else {
                Vec::new()
            }
        }
        DaemonEvent::SessionEvent { event, .. } => {
            let mut updates = Vec::new();
            if model.apply_event(event) {
                updates.push(UiUpdate::Rows(rows(model)));
            }
            match event.get("type").and_then(Value::as_str) {
                Some("agent_start") => updates.push(UiUpdate::Busy(true)),
                Some("agent_end") => updates.push(UiUpdate::Busy(false)),
                Some("turn_end") => {
                    if event.get("error").and_then(Value::as_str).is_some() {
                        updates.push(UiUpdate::Error("Error".to_owned()));
                        updates.push(UiUpdate::Busy(false));
                    }
                }
                _ => {}
            }
            updates
        }
        DaemonEvent::DaemonClosing { .. } => vec![UiUpdate::Status(ConnectionStatus::Disconnected)],
        DaemonEvent::Other(_) => Vec::new(),
    }
}

/// The model's rows, flattened for the simple UI rows.
fn rows(model: &TranscriptModel) -> Vec<TranscriptRow> {
    model
        .rows()
        .iter()
        .map(|row| match row {
            crate::transcript::TranscriptRow::User { text } => {
                TranscriptRow::User { text: text.clone() }
            }
            crate::transcript::TranscriptRow::Assistant { text, .. } => {
                TranscriptRow::Assistant { text: text.clone() }
            }
            crate::transcript::TranscriptRow::ToolCall {
                name, arguments, ..
            } => TranscriptRow::Tool {
                name: name.clone(),
                text: arguments.clone(),
            },
            crate::transcript::TranscriptRow::ToolResult {
                tool_name,
                text,
                is_error,
                ..
            } => TranscriptRow::Tool {
                name: tool_name.clone(),
                text: if *is_error {
                    format!("error: {text}")
                } else {
                    text.clone()
                },
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use pa_types::daemon::{DAEMON_PROTOCOL_NAME, DAEMON_PROTOCOL_VERSION};
    use serde_json::json;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn without_scope(update: UiUpdate) -> UiUpdate {
        match update {
            UiUpdate::Scoped { update, .. } => *update,
            other => other,
        }
    }

    #[test]
    fn model_spec_splits_at_the_first_slash() {
        assert_eq!(
            parse_model_spec("anthropic/claude-sonnet-5-5"),
            Some(("anthropic", "claude-sonnet-5-5"))
        );
        assert_eq!(
            parse_model_spec("openrouter/z-ai/glm-5.3"),
            Some(("openrouter", "z-ai/glm-5.3"))
        );
        assert_eq!(parse_model_spec("sonnet"), None);
        assert_eq!(parse_model_spec("/sonnet"), None);
        assert_eq!(parse_model_spec("anthropic/"), None);
    }

    /// A scripted fake daemon: hello, a canned success reply to every
    /// command (`list` answers with `list_data`), then `trailing_frames`,
    /// then it keeps answering and forwards every later envelope (prompts
    /// and steering) to the returned channel.
    async fn serve_scripted(
        dir: &std::path::Path,
        list_data: Value,
        trailing_frames: Vec<Value>,
        keep_alive_after_attach: bool,
    ) -> (std::path::PathBuf, UnboundedReceiver<Value>) {
        use tokio::net::UnixListener;
        let (prompts_tx, prompts_rx) = mpsc::unbounded_channel();
        let socket_path = dir.join("daemon.sock");
        let listener = UnixListener::bind(&socket_path).expect("bind fake daemon");
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let (reader, mut writer) = stream.into_split();
            let hello = json!({
                "type": "daemon_hello",
                "protocol": { "name": DAEMON_PROTOCOL_NAME, "version": DAEMON_PROTOCOL_VERSION }
            });
            writer
                .write_all(format!("{hello}\n").as_bytes())
                .await
                .expect("write hello");
            let mut reader = BufReader::new(reader);
            let mut line = String::new();
            let mut attached = false;
            loop {
                line.clear();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                let Ok(envelope) = serde_json::from_str::<Value>(line.trim()) else {
                    continue;
                };
                let command = envelope
                    .pointer("/command/type")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                if attached {
                    let _ = prompts_tx.send(envelope.clone());
                }
                let data = if command == "list" {
                    list_data.clone()
                } else if command == "create" {
                    json!({ "activeSessionId": "created" })
                } else {
                    json!({})
                };
                let reply = json!({
                    "id": envelope.get("id").cloned().unwrap_or(Value::Null),
                    "command": command,
                    "success": true,
                    "data": data
                });
                writer
                    .write_all(format!("{reply}\n").as_bytes())
                    .await
                    .expect("write reply");
                if command == "attach" && !attached {
                    attached = true;
                    for frame in &trailing_frames {
                        writer
                            .write_all(format!("{frame}\n").as_bytes())
                            .await
                            .expect("write frame");
                    }
                } else if attached && !keep_alive_after_attach {
                    // The pump's first post-attach request (`get_rlm_children`) is
                    // answered above; close only after it so the pump never waits
                    // on a dead socket.
                    break;
                }
            }
        });
        (socket_path, prompts_rx)
    }

    #[test]
    fn session_id_from_list_picks_the_first_live_session() {
        assert_eq!(
            session_id_from_list(
                &json!({
                    "sessions": [
                        { "id": "s1", "activeSessionId": "abc" },
                        { "id": "s2", "activeSessionId": "def" }
                    ]
                }),
                None
            ),
            Some("abc".to_owned())
        );
        let two = json!({ "sessions": [
            { "id": "s1", "activeSessionId": "abc" },
            { "id": "s2", "activeSessionId": "def" }
        ] });
        assert_eq!(
            session_id_from_list(&two, Some("def")),
            Some("def".to_owned())
        );
        assert_eq!(
            session_id_from_list(&two, Some("nope")),
            Some("abc".to_owned())
        );
        assert_eq!(
            session_id_from_list(&json!({ "sessions": [{ "id": "s1" }] }), None),
            None
        );
        assert_eq!(session_id_from_list(&json!({}), None), None);
    }

    #[tokio::test]
    async fn run_creates_a_session_when_the_daemon_has_none() {
        let dir = tempfile::tempdir().unwrap();
        let (socket_path, _prompts) =
            serve_scripted(dir.path(), json!({ "sessions": [] }), vec![], false).await;
        let (_outbox, outbox_rx) = mpsc::unbounded_channel();
        let (ui, mut ui_rx) = mpsc::unbounded_channel();
        let (seam, _notices, _cmds) = crate::devforge::dead_seam();

        tokio::spawn(run(socket_path, ui, outbox_rx, seam));

        let mut statuses = Vec::new();
        while let Ok(Some(update)) =
            tokio::time::timeout(Duration::from_secs(2), ui_rx.recv()).await
        {
            if let UiUpdate::Status(status) = without_scope(update) {
                let done = status == ConnectionStatus::Disconnected;
                statuses.push(status);
                if done {
                    break;
                }
            }
        }
        assert_eq!(
            statuses,
            vec![
                ConnectionStatus::Connecting,
                ConnectionStatus::Connected {
                    session: "created".to_owned(),
                },
                ConnectionStatus::Disconnected,
            ]
        );
    }

    #[tokio::test]
    async fn run_connects_attaches_and_streams_transcript_rows() {
        let dir = tempfile::tempdir().unwrap();
        let snapshot = json!({
            "type": "session_snapshot_chunk",
            "activeSessionId": "abc",
            "snapshotId": "s1",
            "messages": [{ "role": "user", "content": "hi" }]
        });
        let event = json!({
            "type": "session_event",
            "activeSessionId": "abc",
            "event": { "type": "message", "message": { "role": "assistant",
                "content": [{ "type": "text", "text": "hello" }] } }
        });
        let agent_end = json!({
            "type": "session_event",
            "activeSessionId": "abc",
            "event": { "type": "agent_end", "messages": [] }
        });
        let (socket_path, _prompts) = serve_scripted(
            dir.path(),
            json!({ "sessions": [{ "id": "s1", "activeSessionId": "abc" }] }),
            vec![snapshot, event, agent_end],
            false,
        )
        .await;
        let (outbox, outbox_rx) = mpsc::unbounded_channel();
        let (ui, mut ui_rx) = mpsc::unbounded_channel();
        let (seam, _notices, _cmds) = crate::devforge::dead_seam();

        tokio::spawn(run(socket_path, ui, outbox_rx, seam));

        let mut statuses = Vec::new();
        let mut rows = Vec::new();
        let mut busy = Vec::new();
        loop {
            let update = tokio::time::timeout(Duration::from_secs(2), ui_rx.recv())
                .await
                .map(|update| update.map(without_scope));
            match update {
                Ok(Some(UiUpdate::Status(status))) => {
                    let done = status == ConnectionStatus::Disconnected;
                    statuses.push(status);
                    if done {
                        break;
                    }
                }
                Ok(Some(UiUpdate::Rows(new_rows))) => rows = new_rows,
                Ok(Some(UiUpdate::Busy(now_busy))) => busy.push(now_busy),
                Ok(Some(UiUpdate::Tasks(_))) | Ok(Some(UiUpdate::Ready)) => {}
                _ => break,
            }
        }

        assert_eq!(
            statuses,
            vec![
                ConnectionStatus::Connecting,
                ConnectionStatus::Connected {
                    session: "abc".to_owned(),
                },
                ConnectionStatus::Disconnected,
            ],
            "rows: {rows:?}"
        );
        assert_eq!(
            rows,
            vec![
                TranscriptRow::User {
                    text: "hi".to_owned()
                },
                TranscriptRow::Assistant {
                    text: "hello".to_owned()
                },
            ]
        );
        assert_eq!(busy, vec![false], "agent_end ends the busy state");
    }

    #[tokio::test]
    async fn run_reports_disconnected_when_every_connect_attempt_fails() {
        let dir = tempfile::tempdir().unwrap();
        let socket_path = dir.path().join("nothing-here.sock");
        let (outbox, outbox_rx) = mpsc::unbounded_channel();
        let (ui, mut ui_rx) = mpsc::unbounded_channel();
        let (seam, _notices, _cmds) = crate::devforge::dead_seam();
        tokio::spawn(run(socket_path, ui, outbox_rx, seam));

        let mut statuses = Vec::new();
        while let Ok(update) = tokio::time::timeout(Duration::from_secs(5), ui_rx.recv()).await {
            match update.map(without_scope) {
                Some(UiUpdate::Status(status)) => statuses.push(status),
                Some(UiUpdate::Tasks(_)) | Some(UiUpdate::Ready) => {}
                _ => break,
            }
        }
        assert_eq!(
            statuses,
            vec![ConnectionStatus::Connecting, ConnectionStatus::Disconnected]
        );
        drop(outbox);
    }

    #[tokio::test]
    async fn connect_retries_until_the_daemon_appears() {
        let dir = tempfile::tempdir().unwrap();
        let socket_path = dir.path().join("daemon.sock");
        let serve_dir = dir.path().to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            serve_scripted(&serve_dir, json!({}), vec![], false).await;
        });

        let (ui, mut ui_rx) = mpsc::unbounded_channel();
        let pair = connect_with_retries(&socket_path, &ui, 3).await;
        assert!(
            pair.is_some(),
            "a later attempt should reach the late-starting daemon"
        );
        // The retry loop sends no status updates.
        assert!(ui_rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn sink_sends_route_into_the_outbox() {
        let (outbox, mut outbox_rx) = mpsc::unbounded_channel();
        let mut sink = DaemonSink { outbox };
        sink.send_message("hi daemon");
        assert_eq!(
            outbox_rx.recv().await,
            Some(Outgoing::Prompt("hi daemon".to_owned()))
        );
        sink.request_models();
        assert_eq!(outbox_rx.recv().await, Some(Outgoing::ListModels));
        sink.open_session("abc");
        assert_eq!(
            outbox_rx.recv().await,
            Some(Outgoing::OpenSession("abc".to_owned()))
        );
        sink.select_model("anthropic", "claude-sonnet-5-5");
        assert_eq!(
            outbox_rx.recv().await,
            Some(Outgoing::SetModel {
                provider: "anthropic".to_owned(),
                model_id: "claude-sonnet-5-5".to_owned(),
            })
        );
    }

    #[tokio::test]
    async fn devforge_notices_reach_the_session_as_prompts() {
        let dir = tempfile::tempdir().unwrap();
        let (socket_path, mut prompts) = serve_scripted(
            dir.path(),
            json!({ "sessions": [{ "id": "s1", "activeSessionId": "abc" }] }),
            vec![],
            true,
        )
        .await;
        let (outbox, outbox_rx) = mpsc::unbounded_channel();
        let (ui, _ui_rx) = mpsc::unbounded_channel();
        let (seam, notices, _cmds) = crate::devforge::dead_seam();
        tokio::spawn(run(socket_path, ui, outbox_rx, seam));

        notices.send("build: idle -> compiling".to_owned()).unwrap();
        let envelope = loop {
            let envelope = tokio::time::timeout(Duration::from_secs(2), prompts.recv())
                .await
                .unwrap()
                .unwrap();
            if envelope.pointer("/command/type").and_then(Value::as_str) == Some("prompt") {
                break envelope;
            }
        };
        assert_eq!(
            envelope.pointer("/command/message").and_then(Value::as_str),
            Some("[devforge] build: idle -> compiling")
        );
        assert_eq!(
            envelope
                .pointer("/command/queueIfBusy")
                .and_then(Value::as_bool),
            Some(true)
        );
        assert_eq!(
            envelope
                .pointer("/command/streamingBehavior")
                .and_then(Value::as_str),
            Some("followUp")
        );
    }

    #[tokio::test]
    async fn closed_devforge_notices_do_not_spin_the_loop() {
        struct CountPolls<F> {
            inner: std::pin::Pin<Box<F>>,
            polls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }
        impl<F: std::future::Future> std::future::Future for CountPolls<F> {
            type Output = F::Output;
            fn poll(
                mut self: std::pin::Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<Self::Output> {
                self.polls
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.inner.as_mut().poll(cx)
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let (socket_path, _prompts) = serve_scripted(
            dir.path(),
            json!({ "sessions": [{ "id": "s1", "activeSessionId": "abc" }] }),
            vec![],
            true,
        )
        .await;
        let (_outbox, outbox_rx) = mpsc::unbounded_channel();
        let (ui, mut ui_rx) = mpsc::unbounded_channel();
        let (seam, notices, _cmds) = crate::devforge::dead_seam();
        drop(notices);
        let polls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        tokio::spawn(CountPolls {
            inner: Box::pin(run(socket_path, ui, outbox_rx, seam)),
            polls: polls.clone(),
        });
        while !matches!(
            tokio::time::timeout(Duration::from_secs(2), ui_rx.recv())
                .await
                .unwrap(),
            Some(UiUpdate::Ready)
        ) {}
        // Each yield gives a spinning loop one more poll on this runtime.
        for _ in 0..200 {
            tokio::task::yield_now().await;
        }
        let polled = polls.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            polled < 50,
            "loop polled {polled} times after notices closed"
        );
    }

    #[tokio::test]
    async fn send_prompt_carries_idea_mode_and_leaves_chat_wire_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let (socket_path, mut prompts) = serve_scripted(dir.path(), json!({}), vec![], true).await;
        let (client, _events) = DaemonClient::connect(&socket_path).await.unwrap();
        client.attach("abc").await.unwrap();
        for (mode, text) in [(PromptMode::Idea, "idea"), (PromptMode::Chat, "chat")] {
            client.send_prompt("abc", text, true, mode).await.unwrap();
        }
        let mut modes = Vec::new();
        while modes.len() < 2 {
            let envelope = tokio::time::timeout(Duration::from_secs(2), prompts.recv())
                .await
                .unwrap()
                .unwrap();
            if envelope.pointer("/command/type").and_then(Value::as_str) == Some("prompt") {
                modes.push(envelope.pointer("/command/mode").cloned());
            }
        }
        assert_eq!(modes, vec![Some(json!("idea")), None]);
    }

    #[tokio::test]
    async fn assistant_replies_with_devforge_lines_steer_the_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let event = json!({
            "type": "session_event",
            "activeSessionId": "abc",
            "event": { "type": "message", "message": { "id": "m1", "role": "assistant",
                "content": [{ "type": "text", "text": "starting the build\ndevforge start build" }] } }
        });
        let (socket_path, _prompts) = serve_scripted(
            dir.path(),
            json!({ "sessions": [{ "id": "s1", "activeSessionId": "abc" }] }),
            vec![event],
            true,
        )
        .await;
        let (_outbox, outbox_rx) = mpsc::unbounded_channel();
        let (ui, _ui_rx) = mpsc::unbounded_channel();
        let (seam, _notices, mut cmds) = crate::devforge::dead_seam();
        tokio::spawn(run(socket_path, ui, outbox_rx, seam));

        let cmd = tokio::time::timeout(Duration::from_secs(2), cmds.recv())
            .await
            .unwrap()
            .expect("directive steers the daemon");
        assert_eq!(
            cmd,
            crate::devforge::DevforgeCmd::StartService("build".into())
        );
    }
}
