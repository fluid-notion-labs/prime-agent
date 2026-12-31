//! Rolling summaries: the daemon's fire-and-forget background chunk job.
//!
//! At a settled turn the engine runs a cheap start check (a slot mutex and
//! at most one spawn — the turn never awaits it). The spawned job decides
//! the soft watermark, builds the chunk summary on the session model, and
//! persists a durable `summary_chunk` row while the session is idle. The
//! next compaction folds the row when it is still valid; a hung job can
//! never delay a compaction or a turn (the fold reads durable rows only).
//!
//! One job per session at a time. Stop, abort, and session replacement
//! cancel the job ([`AgentSessionEngine::cancel_rolling_summary`]).

use pa_agent::abort::AbortController;
use pa_types::ai::Model;
use pa_types::session::FileEntry;

use crate::agent_engine::AgentSessionEngine;
use pa_core::session_engine::engine::SessionEngine as CoreSessionEngine;
use pa_core::session_engine::rolling_summary;

/// The one in-flight background chunk job.
pub(crate) struct RollingSummaryJob {
    /// Aborts the job's summarizer call (dropping the future retires the
    /// provider task).
    controller: std::sync::Arc<AbortController>,
    handle: tokio::task::JoinHandle<()>,
}

impl AgentSessionEngine {
    /// The fire-and-forget start check at a settled turn: reap a finished
    /// job, then spawn at most one background chunk job. The turn loop
    /// never awaits the job — the whole check is a slot mutex, a settings
    /// read, and a spawn.
    pub(crate) fn maybe_start_rolling_summary(&self) {
        {
            let mut slot = self
                .rolling_summary_job
                .lock()
                .expect("rolling summary job lock");
            if slot.as_ref().is_some_and(|job| job.handle.is_finished()) {
                *slot = None;
            }
            if slot.is_some() {
                return;
            }
        }
        let rolling_enabled = self
            .session
            .blocking_lock()
            .as_deref()
            .is_some_and(|engine| {
                engine
                    .session
                    .rolling_settings()
                    .is_some_and(|rolling| rolling.enabled)
            });
        if !rolling_enabled {
            return;
        }
        let Ok(model) = self.session_model() else {
            return;
        };
        let Some(engine) = self.session.blocking_lock().clone() else {
            return;
        };
        let (model, api_key) = self.resolve_request_target(model);
        let controller = std::sync::Arc::new(AbortController::new());
        let signal = controller.signal();
        let handle = self
            .runtime
            .spawn(run_rolling_summary(engine, model, api_key, signal));
        *self
            .rolling_summary_job
            .lock()
            .expect("rolling summary job lock") = Some(RollingSummaryJob {
            controller: std::sync::Arc::clone(&controller),
            handle,
        });
    }

    /// Cancel the in-flight chunk job (stop, abort, session replacement):
    /// abort the controller so the summarizer call drops, and abort the
    /// task. A finished job's slot clears on the next start check.
    pub(crate) fn cancel_rolling_summary(&self) {
        let job = self
            .rolling_summary_job
            .lock()
            .expect("rolling summary job lock")
            .take();
        if let Some(job) = job {
            job.controller.abort();
            job.handle.abort();
        }
    }
}

/// The background chunk job: decide the soft watermark, summarize the
/// span `[boundary_start..end]` on the session model, and persist the
/// durable chunk row. Every failure is a log line — the job is an
/// optimization; the blocking summarizer stays the guarantee.
async fn run_rolling_summary(
    engine: std::sync::Arc<CoreSessionEngine>,
    model: Model,
    api_key: Option<String>,
    signal: pa_agent::abort::AbortSignal,
) {
    if signal.is_aborted() {
        return;
    }
    if !engine.session.rolling_summary_due(&model).await {
        return;
    }
    let persistence = engine.session.shared_persistence();
    let (entries, session_id) = {
        let session = persistence.lock().await;
        (
            session.retained_entries().to_vec(),
            session.get_session_id().to_string(),
        )
    };
    let boundary_start = rolling_summary::summarizable_start(&entries);
    let settings = engine.session.compaction_settings(&model);
    // The span ends at the cut compaction would pick now, so the chunk
    // folds as a full cover instead of reaching into the kept tail.
    let Some(end) =
        rolling_summary::chunk_end(&entries, boundary_start, settings.keep_recent_tokens)
    else {
        return;
    };
    // The newest chunk already covers the latest row: nothing new to build.
    if let Some(FileEntry::SummaryChunk { payload, .. }) = entries
        .iter()
        .rev()
        .find(|entry| matches!(entry, FileEntry::SummaryChunk { .. }))
    {
        if payload.to_entry_id == entries[end].id().unwrap_or_default() {
            return;
        }
    }
    if end < boundary_start {
        return;
    }
    let messages = rolling_summary::summarizable_messages(&entries, boundary_start, end + 1);
    if messages.is_empty() {
        return;
    }
    // Iterative update mode: a prior compaction's summary updates instead
    // of the chunk re-summarizing it.
    let previous_summary = entries
        .iter()
        .rev()
        .find_map(|entry| match entry {
            FileEntry::Compaction { payload, .. } => Some(payload.summary.clone()),
            _ => None,
        })
        .map(|summary| pa_core::session_engine::compaction_utils::strip_file_list_blocks(&summary))
        .filter(|summary| !summary.is_empty());
    let request = pa_core::session_engine::compaction_exec::build_summarization_request(
        &messages,
        None,
        previous_summary.as_deref(),
        None,
        settings.reserve_tokens,
    );
    if signal.is_aborted() {
        return;
    }
    let slice = match pa_core::session_engine::compaction_exec::complete_summary_call(
        &model,
        &session_id,
        api_key,
        None,
        rolling_summary::chunk_completion_budget(settings.reserve_tokens),
        request,
        None,
        "Rolling summary failed",
    )
    .await
    {
        Ok(slice) => slice,
        Err(error) => {
            eprintln!("pa-daemon: rolling summary chunk failed: {error:#}");
            return;
        }
    };
    // The chunk lands only while it is still valid: an abort during the
    // call drops the row (the next compaction falls back to blocking).
    if signal.is_aborted() {
        return;
    }
    let Some(from_id) = entries[boundary_start].id() else {
        return;
    };
    let Some(to_id) = entries[end].id() else {
        return;
    };
    let payload = rolling_summary::summary_chunk_payload(
        from_id.to_string(),
        to_id.to_string(),
        slice.summary,
        &model,
        slice.usage,
    );
    let mut session = persistence.lock().await;
    if let Err(error) = session.append_summary_chunk(payload) {
        eprintln!("pa-daemon: rolling summary chunk persist failed: {error}");
    }
}
