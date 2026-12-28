//! Shared client state: connection status, transcript, task list, and
//! the current UI mode.
//!
//! No transport lives here — the wiring (separate module) drives these
//! fields through [`AppState::apply_update`] and the [`MessageSink`] seam;
//! the composer draft lives in the composer's own editing model.

use crate::build_info::BuildInfo;
use crate::current_model::CurrentModel;
use crate::model_chooser::{ChooserState, ModelEntry};
use crate::session_detail::{SessionDetail, SessionDetailRequest};
use crate::session_tree_model::{FlatRow, SessionListRequest, SessionRef, SessionTreeModel};
use crate::synopsis_view::MOCK_TRANSCRIPT;
use crate::task_item::TaskItem;
use gpui::{ListAlignment, ListOffset, ListState, px};

/// Wire status of the daemon connection.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ConnectionStatus {
    /// No daemon socket; nothing is being attempted.
    Disconnected,
    /// Handshake in flight.
    Connecting,
    /// Established; carries the session id the daemon assigned.
    Connected { session: String },
}

/// One row in the transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum TranscriptRow {
    /// A message typed by the user.
    User { text: String },
    /// A reply produced by the agent.
    Assistant { text: String },
    /// A tool call or result, labeled with the tool name.
    Tool { name: String, text: String },
}

/// The active UI mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppMode {
    /// Normal chat view.
    Chat,
    /// Full-screen tasklist overlay.
    Tasklist,
    /// View-filter picker overlay (ctrl-p).
    ViewPicker,
    /// Provider and model chooser overlay (alt-m).
    ModelChooser,
    /// Full-screen session tree facet (ctrl-shift-S).
    SessionTree,
    /// Full-screen synopsis facet (ctrl-shift-Y).
    Synopsis,
    /// Help overlay listing the keymap (F1).
    Help,
}

impl AppMode {
    /// Whether this mode is a "facet" — one of the views the facet indicator
    /// strip shows and ctrl-shift-left/right cycles between. Overlays
    /// (tasklist, picker, chooser) are not facets.
    #[must_use]
    pub fn is_facet(self) -> bool {
        matches!(
            self,
            AppMode::Chat | AppMode::SessionTree | AppMode::Synopsis
        )
    }

    /// The facet order used by the indicator strip and facet cycling.
    pub const FACETS: &'static [AppMode] =
        &[AppMode::Chat, AppMode::SessionTree, AppMode::Synopsis];
}

/// One entry in the view-filter picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewFilter {
    // --- Conversation ---
    All,
    Chat,
    UserOnly,
    AssistantOnly,
    Thinking,
    // --- Tools ---
    Tools,
    Bash,
    FileEdits,
    PythonRepl,
    ToolErrors,
    // --- System ---
    Protocol,
    Compaction,
    // --- Agents ---
    AgentMessages,
    SubagentProgress,
    // --- Cost ---
    UsageCost,
}

impl Default for ViewFilter {
    fn default() -> Self {
        Self::All
    }
}

impl ViewFilter {
    /// Human-readable label shown in the picker.
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All messages",
            Self::Chat => "Chat",
            Self::UserOnly => "User input",
            Self::AssistantOnly => "Assistant replies",
            Self::Thinking => "Thinking",
            Self::Tools => "Tool calls",
            Self::Bash => "Bash",
            Self::FileEdits => "File edits",
            Self::PythonRepl => "Python REPL",
            Self::ToolErrors => "Tool errors",
            Self::Protocol => "Protocol (raw)",
            Self::Compaction => "Compaction",
            Self::AgentMessages => "Agent messages",
            Self::SubagentProgress => "Subagent progress",
            Self::UsageCost => "Usage / cost",
        }
    }

    /// Group label for the picker's visual grouping.
    pub fn group(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Chat | Self::UserOnly | Self::AssistantOnly | Self::Thinking => "Conversation",
            Self::Tools | Self::Bash | Self::FileEdits | Self::PythonRepl | Self::ToolErrors => {
                "Tools"
            }
            Self::Protocol | Self::Compaction => "System",
            Self::AgentMessages | Self::SubagentProgress => "Agents",
            Self::UsageCost => "Cost",
        }
    }

    /// Whether `row` should be shown under this filter.
    pub fn matches(self, row: &TranscriptRow) -> bool {
        match self {
            Self::All | Self::Protocol => true,
            Self::Chat => matches!(
                row,
                TranscriptRow::User { .. } | TranscriptRow::Assistant { .. }
            ),
            Self::UserOnly => matches!(row, TranscriptRow::User { .. }),
            Self::AssistantOnly => matches!(row, TranscriptRow::Assistant { .. }),
            Self::Thinking => false, // thinking stripped in wiring; no rows today
            Self::Tools => matches!(row, TranscriptRow::Tool { .. }),
            Self::Bash => {
                matches!(row, TranscriptRow::Tool { name, .. } if name == "bash")
            }
            Self::FileEdits => {
                matches!(row, TranscriptRow::Tool { name, .. } if name == "edit")
            }
            Self::PythonRepl => {
                matches!(row, TranscriptRow::Tool { name, .. } if name == "python_repl")
            }
            Self::ToolErrors => {
                matches!(row, TranscriptRow::Tool { text, .. } if text.starts_with("error:"))
            }
            // Future entries: 0 rows today.
            Self::Compaction | Self::AgentMessages | Self::SubagentProgress | Self::UsageCost => {
                false
            }
        }
    }

    /// All variants, in picker display order.
    pub const ALL: &'static [Self] = &[
        Self::All,
        Self::Chat,
        Self::UserOnly,
        Self::AssistantOnly,
        Self::Thinking,
        Self::Tools,
        Self::Bash,
        Self::FileEdits,
        Self::PythonRepl,
        Self::ToolErrors,
        Self::Protocol,
        Self::Compaction,
        Self::AgentMessages,
        Self::SubagentProgress,
        Self::UsageCost,
    ];
}

/// Early-input queue: one slot for inner-circle mode keys pressed before
/// the UI is ready.  Later presses overwrite earlier ones (last wins).
#[derive(Debug, Default)]
pub struct EarlyQueue {
    queued: Option<AppMode>,
}

impl EarlyQueue {
    /// Store a mode (overwrites any previous entry).
    pub fn enqueue(&mut self, mode: AppMode) {
        self.queued = Some(mode);
    }

    /// Drain the queue and return the stored mode, if any.
    pub fn drain(&mut self) -> Option<AppMode> {
        self.queued.take()
    }

    /// Whether a mode is waiting.
    pub fn has_queued(&self) -> bool {
        self.queued.is_some()
    }

    /// Label for the loading hint.
    pub fn hint(&self) -> Option<&'static str> {
        match self.queued {
            Some(AppMode::Tasklist) => Some("loading, tasklist queued"),
            Some(AppMode::ViewPicker) => Some("loading, view picker queued"),
            Some(AppMode::ModelChooser) => Some("loading, model chooser queued"),
            Some(AppMode::SessionTree) => Some("loading, session tree queued"),
            Some(AppMode::Synopsis) => Some("loading, synopsis queued"),
            Some(AppMode::Help) => Some("loading, help queued"),
            Some(AppMode::Chat) | None => None,
        }
    }
}

/// Sink for outgoing messages — the seam the composer sends through.
pub trait MessageSink {
    fn send_message(&mut self, text: &str);

    /// Ask the daemon for the models it can use now; the answer arrives as
    /// [`UiUpdate::Models`]. Sinks with no daemon behind them ignore it.
    fn request_models(&mut self) {}

    /// Refresh the read-only session tree and its first session's detail.
    fn request_sessions(&mut self, _request: SessionListRequest) {}

    /// Fetch one selected session's completed tool calls without attaching.
    fn request_session_detail(&mut self, _request: SessionDetailRequest) {}

    /// Attach to a session and open it in the main Chat facet.
    fn open_session(&mut self, _active_session_id: &str) {}

    /// Switch the session to `provider`/`model_id`; success arrives as
    /// [`UiUpdate::Model`], a refusal as [`UiUpdate::Error`]. Sinks with no
    /// daemon behind them ignore it.
    fn select_model(&mut self, _provider: &str, _model_id: &str) {}
}

/// Stand-in sink until the daemon client wires the real transport.
#[derive(Debug, Default)]
pub struct NoopSink;

impl MessageSink for NoopSink {
    fn send_message(&mut self, _text: &str) {}
}

/// Everything the UI reads and writes; the root view owns it as an entity.
#[derive(Debug)]
pub struct AppState {
    status: ConnectionStatus,
    session_generation: u64,
    socket_path: String,
    build: BuildInfo,
    transcript: Vec<TranscriptRow>,
    mode: AppMode,
    ui_ready: bool,
    early_queue: EarlyQueue,
    tasks: Vec<TaskItem>,
    view_filter: ViewFilter,
    /// Type-to-filter query while the picker is open.
    picker_query: String,
    /// Index into the filtered variant list; clamped on mutation.
    picker_selected: usize,
    /// The session's model, once the daemon has reported it.
    model: Option<CurrentModel>,
    chooser: ChooserState,
    /// Last send error from the wiring task; shown in the status bar.
    send_error: Option<String>,
    /// Whether the agent is currently processing a turn (waiting for response).
    busy: bool,
    /// Virtualized transcript list and scroll position, shared between [`TranscriptView`] and [`Composer`].
    transcript_list: ListState,
    /// Bumped on every transcript mutation so the view knows when to resync the list.
    transcript_revision: u64,
    /// Session tree facet: owned daemon rows and navigation state.
    session_tree: SessionTreeModel,
    /// Selected session's read-only tool-call detail.
    session_detail: SessionDetail,
    /// Generations reject late list and detail replies.
    session_list_generation: u64,
    session_detail_generation: u64,
    /// Synopsis facet: number of transcript rows scrolled past (from top).
    synopsis_scroll: usize,
}

impl AppState {
    /// Fresh state: disconnected, empty transcript, chat mode.
    #[must_use]
    pub fn new(socket_path: impl Into<String>) -> Self {
        Self {
            status: ConnectionStatus::Disconnected,
            session_generation: 0,
            socket_path: socket_path.into(),
            build: BuildInfo::dev(),
            transcript: Vec::new(),
            mode: AppMode::Chat,
            ui_ready: false,
            early_queue: EarlyQueue::default(),
            tasks: Vec::new(),
            view_filter: ViewFilter::default(),
            picker_query: String::new(),
            picker_selected: 0,
            model: None,
            chooser: ChooserState::default(),
            send_error: None,
            busy: false,
            transcript_list: ListState::new(0, ListAlignment::Top, px(400.0)),
            transcript_revision: 0,
            session_tree: SessionTreeModel::mock(),
            session_detail: SessionDetail::default(),
            session_list_generation: 0,
            session_detail_generation: 0,
            synopsis_scroll: 0,
        }
    }

    /// List state for the transcript — rendered by TranscriptView and scrolled by
    /// key handlers in the Composer.
    #[must_use]
    pub fn transcript_list(&self) -> &ListState {
        &self.transcript_list
    }

    /// Counter that changes whenever the transcript rows change.
    #[must_use]
    pub fn transcript_revision(&self) -> u64 {
        self.transcript_revision
    }

    // ── connection ────────────────────────────────────────────────────────

    #[must_use]
    pub fn status(&self) -> &ConnectionStatus {
        &self.status
    }

    pub fn set_status(&mut self, status: ConnectionStatus) {
        self.status = status;
    }

    fn set_open_session(&mut self, session: String, generation: u64) {
        let session_changed = match &self.status {
            ConnectionStatus::Connected {
                session: current_session,
            } => current_session != &session || self.session_generation != generation,
            ConnectionStatus::Disconnected | ConnectionStatus::Connecting => true,
        };
        self.session_generation = generation;
        self.set_status(ConnectionStatus::Connected { session });
        self.mode = AppMode::Chat;
        if session_changed {
            self.transcript.clear();
            self.tasks.clear();
            self.model = None;
            self.busy = false;
            self.send_error = None;
            self.transcript_revision += 1;
            self.transcript_list.scroll_to(ListOffset::default());
        }
    }

    /// Build identity shown in the status bar.
    #[must_use]
    pub fn build(&self) -> &BuildInfo {
        &self.build
    }

    /// Set the build identity shown in the status bar.
    pub fn set_build(&mut self, build: BuildInfo) {
        self.build = build;
    }

    /// Daemon socket path.
    #[must_use]
    pub fn socket_path(&self) -> &str {
        &self.socket_path
    }

    /// The session's current model, when known.
    #[must_use]
    pub fn model(&self) -> Option<&CurrentModel> {
        self.model.as_ref()
    }

    // ── transcript ────────────────────────────────────────────────────────

    #[must_use]
    pub fn transcript(&self) -> &[TranscriptRow] {
        &self.transcript
    }

    pub fn push_row(&mut self, row: TranscriptRow) {
        self.transcript.push(row);
        self.transcript_revision += 1;
    }

    pub fn replace_rows(&mut self, rows: Vec<TranscriptRow>) {
        self.transcript = rows;
        self.transcript_revision += 1;
    }

    // ── mode ──────────────────────────────────────────────────────────────

    /// The current UI mode.
    #[must_use]
    pub fn mode(&self) -> AppMode {
        self.mode
    }

    /// Whether the UI has finished its initial load.
    #[must_use]
    pub fn ui_ready(&self) -> bool {
        self.ui_ready
    }

    /// The early-queue hint, when a mode key was pressed before the UI was ready.
    #[must_use]
    pub fn loading_hint(&self) -> Option<&'static str> {
        if self.ui_ready {
            None
        } else {
            self.early_queue.hint()
        }
    }

    /// Mark the UI as ready and drain any queued mode into the active mode.
    pub fn set_ready(&mut self) -> bool {
        self.ui_ready = true;
        if let Some(mode) = self.early_queue.drain() {
            if mode == AppMode::ModelChooser {
                self.chooser.open();
            }
            self.mode = mode;
            true
        } else {
            false
        }
    }

    /// Toggle between Chat and Tasklist modes (or return to Chat).
    /// If the UI is not ready, the mode is queued.
    /// Returns `true` when the mode actually changed.
    pub fn toggle_tasklist(&mut self) -> bool {
        if !self.ui_ready {
            self.early_queue.enqueue(AppMode::Tasklist);
            return false;
        }
        self.mode = match self.mode {
            AppMode::Chat => AppMode::Tasklist,
            AppMode::Tasklist => AppMode::Chat,
            // Overlays and facet modes are closed by their own toggles,
            // not toggle_tasklist.
            AppMode::ViewPicker
            | AppMode::ModelChooser
            | AppMode::SessionTree
            | AppMode::Synopsis
            | AppMode::Help => self.mode,
        };
        true
    }

    /// Toggle the session tree facet (ctrl-shift-S). Opens from Chat or
    /// Synopsis; closes (back to Chat) when already open. Does not interrupt
    /// overlays or the tasklist. Before the UI is ready the press is queued.
    /// Returns `true` when the key was handled.
    pub fn toggle_session_tree(&mut self) -> bool {
        if !self.ui_ready {
            self.early_queue.enqueue(AppMode::SessionTree);
            return false;
        }
        match self.mode {
            AppMode::SessionTree => self.mode = AppMode::Chat,
            AppMode::Chat | AppMode::Synopsis => self.mode = AppMode::SessionTree,
            AppMode::Tasklist | AppMode::ViewPicker | AppMode::ModelChooser | AppMode::Help => {}
        }
        true
    }

    /// Toggle the synopsis facet (ctrl-shift-Y). Opens from Chat or
    /// SessionTree; closes (back to Chat) when already open. Does not
    /// interrupt overlays or the tasklist. Before the UI is ready the press
    /// is queued. Returns `true` when the key was handled.
    pub fn toggle_synopsis(&mut self) -> bool {
        if !self.ui_ready {
            self.early_queue.enqueue(AppMode::Synopsis);
            return false;
        }
        match self.mode {
            AppMode::Synopsis => self.mode = AppMode::Chat,
            AppMode::Chat | AppMode::SessionTree => self.mode = AppMode::Synopsis,
            AppMode::Tasklist | AppMode::ViewPicker | AppMode::ModelChooser | AppMode::Help => {}
        }
        true
    }

    /// Toggle the help overlay (F1). Opens from Chat, closes back to Chat;
    /// before the UI is ready the press is queued. Returns `true` when the
    /// mode changed.
    pub fn toggle_help(&mut self) -> bool {
        match self.mode {
            AppMode::Help => {
                self.mode = AppMode::Chat;
                true
            }
            AppMode::Chat => {
                if !self.ui_ready {
                    self.early_queue.enqueue(AppMode::Help);
                    return false;
                }
                self.mode = AppMode::Help;
                true
            }
            AppMode::Tasklist
            | AppMode::ViewPicker
            | AppMode::ModelChooser
            | AppMode::SessionTree
            | AppMode::Synopsis => false,
        }
    }

    /// Cycle between facets (ctrl-shift-left = prev, ctrl-shift-right =
    /// next). Only cycles among facet modes (chat, session tree, synopsis);
    /// from an overlay it does nothing. Before the UI is ready the target
    /// facet is queued (the current facet is Chat by default then).
    /// Returns `true` when the key was handled.
    pub fn cycle_facet(&mut self, direction: i32) -> bool {
        if !self.ui_ready {
            let target = if direction > 0 {
                AppMode::SessionTree
            } else {
                AppMode::Synopsis
            };
            self.early_queue.enqueue(target);
            return false;
        }
        if !self.mode.is_facet() {
            return false;
        }
        let facets = AppMode::FACETS;
        let idx = facets.iter().position(|&f| f == self.mode).unwrap_or(0);
        let len = facets.len() as i32;
        let next = ((idx as i32 + direction).rem_euclid(len)) as usize;
        self.mode = facets[next];
        true
    }

    /// Return to Chat mode from any overlay (Tasklist or ViewPicker).
    pub fn exit_mode(&mut self) -> bool {
        if self.mode == AppMode::Chat {
            return false;
        }
        self.mode = AppMode::Chat;
        true
    }

    // ── tasks ─────────────────────────────────────────────────────────────

    #[must_use]
    pub fn tasks(&self) -> &[TaskItem] {
        &self.tasks
    }

    pub fn replace_tasks(&mut self, tasks: Vec<TaskItem>) {
        self.tasks = tasks;
    }

    // ── view filter ───────────────────────────────────────────────────────

    /// The active view filter.
    #[must_use]
    pub fn view_filter(&self) -> ViewFilter {
        self.view_filter
    }

    /// Set the active view filter directly (called by picker_commit).
    pub fn set_view_filter(&mut self, filter: ViewFilter) {
        self.view_filter = filter;
    }

    /// The current type-to-filter query string.
    #[must_use]
    pub fn picker_query(&self) -> &str {
        &self.picker_query
    }

    /// The currently highlighted picker index (into the filtered list).
    #[must_use]
    pub fn picker_selected(&self) -> usize {
        self.picker_selected
    }

    /// Append a character to the picker query and reset selection to 0.
    pub fn picker_push_char(&mut self, ch: &str) {
        self.picker_query.push_str(ch);
        self.picker_selected = 0;
    }

    /// Remove the last character from the picker query.
    pub fn picker_backspace(&mut self) {
        self.picker_query.pop();
        self.picker_selected = 0;
    }

    /// Move the picker selection by `delta` (+1 down, -1 up), clamped.
    pub fn picker_move(&mut self, delta: i32) {
        let len = self.picker_filtered().len();
        if len == 0 {
            return;
        }
        let next = self.picker_selected as i32 + delta;
        self.picker_selected = next.clamp(0, len as i32 - 1) as usize;
    }

    /// Commit the highlighted entry: returns the selected filter (or the
    /// current one when nothing is highlighted).
    pub fn picker_commit(&mut self) -> ViewFilter {
        let filtered = self.picker_filtered();
        filtered
            .get(self.picker_selected)
            .copied()
            .unwrap_or(self.view_filter)
    }

    /// Filtered variant list matching the current query (case-insensitive
    /// substring on label or group).
    pub fn picker_filtered(&self) -> Vec<ViewFilter> {
        let q = self.picker_query.to_lowercase();
        ViewFilter::ALL
            .iter()
            .copied()
            .filter(|f| {
                if q.is_empty() {
                    return true;
                }
                f.label().to_lowercase().contains(&q) || f.group().to_lowercase().contains(&q)
            })
            .collect()
    }

    /// Toggle the view-picker overlay.  Only works from Chat mode (does not
    /// interrupt Tasklist mode).  Clears the query and resets selection when
    /// opening.  Returns `true` when the mode actually changed.
    pub fn toggle_view_picker(&mut self) -> bool {
        match self.mode {
            AppMode::ViewPicker => {
                self.mode = AppMode::Chat;
                true
            }
            AppMode::Chat => {
                if !self.ui_ready {
                    self.early_queue.enqueue(AppMode::ViewPicker);
                    return false;
                }
                self.picker_query.clear();
                self.picker_selected = 0;
                self.mode = AppMode::ViewPicker;
                true
            }
            AppMode::Tasklist
            | AppMode::ModelChooser
            | AppMode::SessionTree
            | AppMode::Synopsis
            | AppMode::Help => false,
        }
    }

    /// Toggle the model chooser overlay. Only opens from Chat mode; before
    /// the UI is ready the press is queued. Opening starts at the provider
    /// list. Returns `true` when the mode actually changed.
    pub fn toggle_model_chooser(&mut self) -> bool {
        match self.mode {
            AppMode::ModelChooser => {
                self.mode = AppMode::Chat;
                true
            }
            AppMode::Chat => {
                if !self.ui_ready {
                    self.early_queue.enqueue(AppMode::ModelChooser);
                    return false;
                }
                self.chooser.open();
                self.mode = AppMode::ModelChooser;
                true
            }
            AppMode::Tasklist
            | AppMode::ViewPicker
            | AppMode::SessionTree
            | AppMode::Synopsis
            | AppMode::Help => false,
        }
    }

    /// The model chooser's state.
    #[must_use]
    pub fn chooser(&self) -> &ChooserState {
        &self.chooser
    }

    /// Mutable chooser state, for the composer's key routing.
    pub fn chooser_mut(&mut self) -> &mut ChooserState {
        &mut self.chooser
    }

    // ── session tree facet ────────────────────────────────────────────────

    /// The flattened visible session-tree rows.
    #[must_use]
    pub fn session_tree_rows(&self) -> Vec<FlatRow<'_>> {
        self.session_tree.rows()
    }

    /// The currently selected session-tree row index.
    #[must_use]
    pub fn session_tree_selected(&self) -> usize {
        self.session_tree.selected()
    }

    /// The node id at the current selection, if any.
    #[must_use]
    pub fn session_tree_selected_id(&self) -> Option<&str> {
        self.session_tree.selected_id()
    }

    /// The session that owns the selected row.
    #[must_use]
    pub fn session_tree_selected_session(&self) -> Option<&SessionRef> {
        self.session_tree.selected_session()
    }

    /// The selected session's detail, or the last detail while a refresh loads.
    #[must_use]
    pub fn session_detail(&self) -> &SessionDetail {
        &self.session_detail
    }

    /// Start a tree refresh. The detail generation travels with it so the
    /// first session's history can be fetched by the same wiring task.
    pub fn session_tree_refresh_request(&mut self) -> SessionListRequest {
        self.session_list_generation += 1;
        self.session_detail_generation += 1;
        SessionListRequest {
            generation: self.session_list_generation,
            detail_generation: self.session_detail_generation,
        }
    }

    /// Start a detail fetch for the current selection and invalidate older replies.
    pub fn session_tree_detail_request(&mut self) -> Option<SessionDetailRequest> {
        let session = self.session_tree.selected_session().cloned();
        self.session_detail_generation += 1;
        let generation = self.session_detail_generation;
        self.session_detail = match session.as_ref() {
            Some(session) => SessionDetail {
                session_id: session.active_session_id.clone(),
                loading: true,
                ..SessionDetail::default()
            },
            None => SessionDetail::default(),
        };
        session.map(|session| SessionDetailRequest {
            session_id: session.active_session_id,
            session_file: session.session_file,
            generation,
        })
    }

    /// Move the session-tree selection down (clamped).
    pub fn session_tree_move_down(&mut self) {
        self.session_tree.move_down();
    }

    /// Move the session-tree selection up (clamped).
    pub fn session_tree_move_up(&mut self) {
        self.session_tree.move_up();
    }

    /// Expand the selected node if it has children and is collapsed.
    pub fn session_tree_expand(&mut self) {
        self.session_tree.expand();
    }

    /// Collapse the selected node if it is expanded.
    pub fn session_tree_collapse(&mut self) {
        self.session_tree.collapse();
    }

    // ── synopsis facet ────────────────────────────────────────────────────

    /// The number of synopsis rows scrolled past (from the top).
    #[must_use]
    pub fn synopsis_scroll(&self) -> usize {
        self.synopsis_scroll
    }

    /// The session label shown in the synopsis header (mock, S0).
    #[must_use]
    pub fn synopsis_session_label(&self) -> &'static str {
        "main session"
    }

    /// Scroll the synopsis down by one row (clamped to the last page).
    pub fn synopsis_move_down(&mut self) {
        let max = MOCK_TRANSCRIPT.len().saturating_sub(1);
        self.synopsis_scroll = (self.synopsis_scroll + 1).min(max);
    }

    /// Scroll the synopsis up by one row (clamped to the top).
    pub fn synopsis_move_up(&mut self) {
        self.synopsis_scroll = self.synopsis_scroll.saturating_sub(1);
    }

    // ── update dispatch ───────────────────────────────────────────────────

    pub fn apply_update(&mut self, update: UiUpdate, notify: &mut dyn FnMut()) {
        match update {
            UiUpdate::Scoped {
                session,
                generation,
                update,
            } => {
                let is_current = matches!(
                    &self.status,
                    ConnectionStatus::Connected {
                        session: current_session,
                    } if current_session == &session
                ) && self.session_generation == generation;
                if is_current {
                    self.apply_update(*update, notify);
                }
            }
            UiUpdate::Status(status) => {
                match status {
                    ConnectionStatus::Connected { session } => {
                        self.set_open_session(session, 0);
                    }
                    ConnectionStatus::Disconnected => {
                        self.set_status(ConnectionStatus::Disconnected);
                    }
                    ConnectionStatus::Connecting => {
                        self.set_status(ConnectionStatus::Connecting);
                    }
                }
                notify();
            }
            UiUpdate::SessionOpened {
                session,
                generation,
            } => {
                self.set_open_session(session, generation);
                notify();
            }
            UiUpdate::Rows(rows) => {
                self.replace_rows(rows);
                notify();
            }
            UiUpdate::Tasks(tasks) => {
                self.replace_tasks(tasks);
                notify();
            }
            UiUpdate::Sessions { request, tree } => {
                if request.generation == self.session_list_generation {
                    let previous_session = self
                        .session_tree
                        .selected_session()
                        .map(|session| session.active_session_id.clone());
                    self.session_tree = tree;
                    self.session_tree
                        .restore_selection(previous_session.as_deref());
                    let current_session = self
                        .session_tree
                        .selected_session()
                        .map(|session| session.active_session_id.clone());
                    if current_session != previous_session {
                        self.session_detail_generation = request.detail_generation;
                        self.session_detail = SessionDetail::default();
                    }
                    notify();
                }
            }
            UiUpdate::SessionTreeError { request, error } => {
                if request.generation == self.session_list_generation {
                    self.session_tree = SessionTreeModel::default();
                    self.session_detail_generation = request.detail_generation;
                    self.session_detail = SessionDetail {
                        error: Some(error),
                        ..SessionDetail::default()
                    };
                    notify();
                }
            }
            UiUpdate::SessionDetail { request, result } => {
                let selected_session = self
                    .session_tree
                    .selected_session()
                    .map(|session| session.active_session_id.as_str());
                if request.generation == self.session_detail_generation
                    && selected_session == Some(request.session_id.as_str())
                {
                    self.session_detail = match result {
                        Ok(detail) => detail,
                        Err(error) => SessionDetail {
                            session_id: request.session_id,
                            error: Some(error),
                            ..SessionDetail::default()
                        },
                    };
                    notify();
                }
            }
            UiUpdate::Ready => {
                let changed = self.set_ready();
                if changed {
                    notify();
                }
            }
            UiUpdate::Error(msg) => {
                self.send_error = Some(msg);
                notify();
            }
            UiUpdate::Models(models) => {
                self.chooser.set_models(models);
                notify();
            }
            UiUpdate::Model(model) => {
                self.model = Some(model);
                notify();
            }
            UiUpdate::Busy(busy) => {
                if self.busy != busy {
                    self.busy = busy;
                    notify();
                }
            }
        }
    }

    /// Clear the last send error (dismiss action).
    pub fn clear_send_error(&mut self) {
        self.send_error = None;
    }

    /// Last send error, if any.
    #[must_use]
    pub fn send_error(&self) -> Option<&str> {
        self.send_error.as_deref()
    }

    /// Whether the agent is currently processing a turn.
    #[must_use]
    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// Set the busy state.
    pub fn set_busy(&mut self, busy: bool) {
        if self.busy != busy {
            self.busy = busy;
        }
    }
}

/// One update from the wiring task into app state.
#[derive(Debug, Clone)]
pub enum UiUpdate {
    /// A session-scoped update, accepted only for the current open generation.
    Scoped {
        session: String,
        generation: u64,
        update: Box<UiUpdate>,
    },
    Status(ConnectionStatus),
    /// A different session attached, or the current session was chosen again.
    SessionOpened {
        session: String,
        generation: u64,
    },
    Rows(Vec<TranscriptRow>),
    /// Fresh task snapshot from `get_rlm_children`.
    Tasks(Vec<TaskItem>),
    /// Fresh read-only session tree from `list(all = true)`.
    Sessions {
        request: SessionListRequest,
        tree: SessionTreeModel,
    },
    /// The read-only session list failed; clear stale rows and show the error.
    SessionTreeError {
        request: SessionListRequest,
        error: String,
    },
    /// Completed bash and Python calls for one selected session.
    SessionDetail {
        request: SessionDetailRequest,
        result: Result<SessionDetail, String>,
    },
    /// The wiring has attached to a session; initial data is loaded.
    Ready,
    /// A send attempt failed; show without disconnecting.
    Error(String),
    /// Agent busy state changed (thinking/processing).
    Busy(bool),
    /// The session's model changed or was first reported (`get_state`).
    Model(CurrentModel),
    /// The daemon's available models (`get_available_models`).
    Models(Vec<ModelEntry>),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scoped_rows(session: &str, generation: u64, text: &str) -> UiUpdate {
        UiUpdate::Scoped {
            session: session.to_owned(),
            generation,
            update: Box::new(UiUpdate::Rows(vec![TranscriptRow::User {
                text: text.to_owned(),
            }])),
        }
    }

    #[test]
    fn status_transitions() {
        let mut state = AppState::new("sock");
        assert_eq!(state.status(), &ConnectionStatus::Disconnected);
        state.set_status(ConnectionStatus::Connecting);
        assert_eq!(state.status(), &ConnectionStatus::Connecting);
        state.set_status(ConnectionStatus::Connected {
            session: "sess-1".to_owned(),
        });
        assert_eq!(
            state.status(),
            &ConnectionStatus::Connected {
                session: "sess-1".to_owned(),
            }
        );
    }

    #[test]
    fn scoped_rows_follow_the_current_session_and_generation() {
        let mut state = AppState::new("sock");
        state.apply_update(
            UiUpdate::Status(ConnectionStatus::Connected {
                session: "a".to_owned(),
            }),
            &mut || {},
        );
        state.apply_update(UiUpdate::Ready, &mut || {});
        state.toggle_session_tree();
        state.apply_update(scoped_rows("a", 0, "old a"), &mut || {});
        state.set_busy(true);

        state.apply_update(
            UiUpdate::SessionOpened {
                session: "b".to_owned(),
                generation: 1,
            },
            &mut || {},
        );

        assert_eq!(state.mode(), AppMode::Chat);
        assert!(state.transcript().is_empty());
        assert!(!state.is_busy());
        state.apply_update(scoped_rows("a", 0, "stale a"), &mut || {});
        assert!(state.transcript().is_empty());
        state.apply_update(scoped_rows("b", 1, "current b"), &mut || {});
        assert_eq!(
            state.transcript(),
            vec![TranscriptRow::User {
                text: "current b".to_owned(),
            }]
        );

        state.apply_update(
            UiUpdate::SessionOpened {
                session: "a".to_owned(),
                generation: 2,
            },
            &mut || {},
        );
        state.apply_update(scoped_rows("a", 0, "ancient a"), &mut || {});
        assert!(state.transcript().is_empty());
    }

    #[test]
    fn transcript_push_and_replace() {
        let mut state = AppState::new("sock");
        state.push_row(TranscriptRow::User {
            text: "hi".to_owned(),
        });
        assert_eq!(state.transcript().len(), 1);
        state.replace_rows(vec![]);
        assert_eq!(state.transcript().len(), 0);
    }

    #[test]
    fn apply_update_drives_state() {
        let mut state = AppState::new("/tmp/daemon.sock");
        let mut n = 0;
        let mut notify = || n += 1;
        state.apply_update(UiUpdate::Status(ConnectionStatus::Connecting), &mut notify);
        state.apply_update(UiUpdate::Rows(vec![]), &mut notify);
        assert_eq!(n, 2);
    }

    #[test]
    fn model_update_sets_the_current_model() {
        let mut state = AppState::new("sock");
        assert_eq!(state.model(), None);
        let model = CurrentModel {
            provider: "anthropic".to_owned(),
            id: "claude-sonnet-5-5".to_owned(),
            thinking: "medium".to_owned(),
        };
        let mut notified = false;
        state.apply_update(UiUpdate::Model(model.clone()), &mut || notified = true);
        assert!(notified);
        assert_eq!(state.model(), Some(&model));
    }

    #[test]
    fn model_chooser_opens_from_chat_once_ready_and_closes_again() {
        let mut state = AppState::new("s");
        assert!(!state.toggle_model_chooser(), "queued while loading");
        assert_eq!(state.loading_hint(), Some("loading, model chooser queued"));
        let mut notified = false;
        state.apply_update(UiUpdate::Ready, &mut || notified = true);
        assert!(notified);
        assert_eq!(state.mode(), AppMode::ModelChooser, "queued open applied");
        assert!(state.toggle_model_chooser());
        assert_eq!(state.mode(), AppMode::Chat);
        assert!(state.toggle_model_chooser());
        assert_eq!(state.mode(), AppMode::ModelChooser);
    }

    #[test]
    fn model_chooser_does_not_open_over_other_overlays() {
        let mut state = AppState::new("s");
        state.apply_update(UiUpdate::Ready, &mut || {});
        state.toggle_view_picker();
        assert!(!state.toggle_model_chooser());
        assert_eq!(state.mode(), AppMode::ViewPicker);
        state.exit_mode();
        state.toggle_tasklist();
        assert!(!state.toggle_model_chooser());
        assert_eq!(state.mode(), AppMode::Tasklist);
    }

    #[test]
    fn noop_sink_is_harmless() {
        let mut sink = NoopSink;
        sink.send_message("anything");
    }

    #[test]
    fn toggle_tasklist_before_ready_queues_mode() {
        let mut state = AppState::new("s");
        assert!(!state.ui_ready());
        let changed = state.toggle_tasklist();
        assert!(!changed, "not ready: should not change mode");
        assert_eq!(state.mode(), AppMode::Chat, "mode unchanged while loading");
        assert!(state.loading_hint().is_some(), "hint shown while loading");
    }

    #[test]
    fn toggle_tasklist_after_ready_switches_mode() {
        let mut state = AppState::new("s");
        state.apply_update(UiUpdate::Ready, &mut || {});
        assert!(state.ui_ready());
        state.toggle_tasklist();
        assert_eq!(state.mode(), AppMode::Tasklist);
        state.toggle_tasklist();
        assert_eq!(state.mode(), AppMode::Chat);
    }

    #[test]
    fn early_queue_drains_on_ready() {
        let mut state = AppState::new("s");
        state.toggle_tasklist(); // queued before ready
        assert_eq!(state.mode(), AppMode::Chat);
        let mut changed = false;
        state.apply_update(UiUpdate::Ready, &mut || changed = true);
        assert!(changed, "notify called when queued mode applied");
        assert_eq!(
            state.mode(),
            AppMode::Tasklist,
            "queued mode applied on ready"
        );
        assert!(state.loading_hint().is_none(), "hint cleared after ready");
    }

    #[test]
    fn early_queue_last_key_wins() {
        let mut state = AppState::new("s");
        // Mash both toggles: second press back to Chat wins.
        state.toggle_tasklist(); // queue: Tasklist
        state.toggle_tasklist(); // queue: Tasklist (no-op toggle of same key)
        // Actually toggles queue each time since it's always enqueue(Tasklist).
        // Verify the queue holds exactly Tasklist.
        assert_eq!(state.early_queue.queued, Some(AppMode::Tasklist));
    }

    #[test]
    fn stale_session_detail_does_not_replace_the_current_selection() {
        let mut state = AppState::new("s");
        let list_request = state.session_tree_refresh_request();
        let tree = SessionTreeModel::from_list_reply(&serde_json::json!({ "sessions": [
            { "activeSessionId": "one", "sessionName": "one" },
            { "activeSessionId": "two", "sessionName": "two" }
        ] }));
        state.apply_update(
            UiUpdate::Sessions {
                request: list_request,
                tree,
            },
            &mut || {},
        );
        state.session_tree_move_down();
        let current_request = state
            .session_tree_detail_request()
            .expect("second session detail request");
        let stale_request = SessionDetailRequest {
            session_id: "one".to_owned(),
            session_file: None,
            generation: current_request.generation - 1,
        };
        state.apply_update(
            UiUpdate::SessionDetail {
                request: stale_request,
                result: Ok(SessionDetail {
                    session_id: "one".to_owned(),
                    ..SessionDetail::default()
                }),
            },
            &mut || {},
        );
        assert_eq!(
            state.session_detail(),
            &SessionDetail {
                session_id: "two".to_owned(),
                loading: true,
                ..SessionDetail::default()
            }
        );

        state.apply_update(
            UiUpdate::SessionDetail {
                request: current_request,
                result: Ok(SessionDetail {
                    session_id: "two".to_owned(),
                    ..SessionDetail::default()
                }),
            },
            &mut || {},
        );
        assert_eq!(
            state.session_detail(),
            &SessionDetail {
                session_id: "two".to_owned(),
                ..SessionDetail::default()
            }
        );
    }

    #[test]
    fn session_tree_error_clears_rows_and_shows_the_error() {
        let mut state = AppState::new("s");
        let request = state.session_tree_refresh_request();

        state.apply_update(
            UiUpdate::SessionTreeError {
                request,
                error: "daemon offline".to_owned(),
            },
            &mut || {},
        );

        assert!(state.session_tree_rows().is_empty());
        assert_eq!(
            state.session_detail(),
            &SessionDetail {
                error: Some("daemon offline".to_owned()),
                ..SessionDetail::default()
            }
        );
    }

    #[test]
    fn exit_mode_returns_to_chat() {
        let mut state = AppState::new("s");
        state.apply_update(UiUpdate::Ready, &mut || {});
        state.toggle_tasklist();
        assert_eq!(state.mode(), AppMode::Tasklist);
        let changed = state.exit_mode();
        assert!(changed);
        assert_eq!(state.mode(), AppMode::Chat);
        // exit_mode from chat is a no-op
        assert!(!state.exit_mode());
    }
}
