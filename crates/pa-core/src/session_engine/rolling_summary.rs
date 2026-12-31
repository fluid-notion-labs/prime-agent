//! Rolling summaries: pre-built background compaction chunks.
//!
//! A rolling chunk is a durable `summary_chunk` row the daemon's background
//! job builds while the session is idle (before the hard threshold): it
//! summarizes the history span `[from_entry_id..to_entry_id]` on the session
//! model. The next compaction folds the chunk when it is still valid —
//! validated at swap-in by entry ids, the session model, and the
//! instructions, never by events — and otherwise falls back to the blocking
//! summarizer.
//!
//! The fold path reads durable chunks only: it never awaits the background
//! job, so a hung job can never delay a compaction or a turn.

use pa_types::rolling_report::{
    ChunkMiss, RollingChunkRow, RollingCover, RollingReport, RollingSpend, RollingTimelineRow,
};
use pa_types::session::{AgentMessage, FileEntry, SummaryChunkEntry};
use serde::{Deserialize, Serialize};

use super::compaction::{self, CutPointResult};

/// The default fraction of the hard threshold at which a background rolling
/// summary may start.
pub const DEFAULT_ROLLING_SOFT_PERCENT: f64 = 60.0;

/// The smallest context window a rolling summary runs against: below this
/// the blocking fallback is cheap enough that the background chunk never
/// pays for itself (and a tiny window's estimates swing past the soft mark
/// between turns).
pub const ROLLING_MIN_CONTEXT_WINDOW: u64 = 65_536;

/// The `compaction.rolling` settings: a pre-built background chunk folds
/// into the next compaction when the context crosses the soft watermark.
/// Disabled by default.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollingSettings {
    #[serde(default)]
    pub enabled: bool,
    /// Fraction of the hard threshold past which the background job may
    /// start; invalid values behave as the default.
    #[serde(default = "default_rolling_soft_percent")]
    pub soft_percent: f64,
}

fn default_rolling_soft_percent() -> f64 {
    DEFAULT_ROLLING_SOFT_PERCENT
}

impl Default for RollingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            soft_percent: DEFAULT_ROLLING_SOFT_PERCENT,
        }
    }
}

/// What a durable rolling chunk covers at swap-in.
#[derive(Debug, Clone, PartialEq)]
pub enum ChunkCover {
    /// The chunk covers the whole history span: the compaction folds its
    /// summary and makes no history wire call.
    Full {
        summary: String,
        usage: Option<pa_types::ai::Usage>,
    },
    /// The chunk covers a prefix of the span: these messages still need a
    /// summarizer call, updating the chunk's summary.
    Gap {
        summary: String,
        gap: Vec<AgentMessage>,
    },
    /// No usable chunk (missing, stale model/instructions/span, or a split
    /// turn): the blocking fallback summarizes the full history.
    None,
}

/// The index the summarizable history starts at: the prior compaction's
/// first kept entry (or the entry after it when the boundary is gone), or
/// the header start. Mirrors [`super::compact_session::prepare_compaction`]'s
/// boundary rule so a chunk's `from_entry_id` can be validated against it.
#[must_use]
pub fn summarizable_start(entries: &[FileEntry]) -> usize {
    let start = usize::from(matches!(entries.first(), Some(FileEntry::Header { .. })));
    match entries
        .iter()
        .rposition(|entry| matches!(entry, FileEntry::Compaction { .. }))
    {
        Some(index) => {
            let FileEntry::Compaction { payload, .. } = &entries[index] else {
                unreachable!("rposition matched a compaction entry")
            };
            entries
                .iter()
                .position(|entry| entry.id() == Some(payload.first_kept_entry_id.as_str()))
                .unwrap_or(index + 1)
        }
        None => start,
    }
}

/// The soft watermark: the token count past which a background rolling
/// summary may start. `None` when rolling is disabled, the context window
/// is below [`ROLLING_MIN_CONTEXT_WINDOW`], or the effective threshold
/// leaves no soft headroom.
#[must_use]
pub fn rolling_soft_threshold(
    context_window: u64,
    max_output_tokens: u64,
    settings: &compaction::CompactionSettings,
) -> Option<u64> {
    let rolling = settings.rolling?;
    if !rolling.enabled || context_window < ROLLING_MIN_CONTEXT_WINDOW {
        return None;
    }
    let percent = if pa_types::compaction::is_valid_threshold_percent(rolling.soft_percent) {
        rolling.soft_percent
    } else {
        DEFAULT_ROLLING_SOFT_PERCENT
    };
    let hard = compaction::compaction_threshold(context_window, max_output_tokens, settings);
    let soft = (hard as f64 * (percent / 100.0)) as u64;
    (soft > 0).then_some(soft)
}

/// Validate the newest durable `summary_chunk` row against the compaction
/// about to run, and report what it covers. Validity is entry ids, the
/// session model (`provider/model-id`), and the custom instructions —
/// never events: a branch move, a model switch, new instructions, or a
/// prior compaction after the chunk invalidates it (the row drops out of
/// the retained chain or the span no longer aligns). A split-turn cut
/// never folds in phase 1: the turn prefix would strand the chunk's span.
#[must_use]
pub fn chunk_cover(
    entries: &[FileEntry],
    boundary_start: usize,
    cut: &CutPointResult,
    model: &pa_types::ai::Model,
    instructions: Option<&str>,
) -> ChunkCover {
    let model_id = format!("{}/{}", model.provider, model.id);
    cover_or_miss(entries, boundary_start, cut, &model_id, instructions).unwrap_or(ChunkCover::None)
}

/// [`chunk_cover`] with the reason a chunk cannot fold, for the report.
fn cover_or_miss(
    entries: &[FileEntry],
    boundary_start: usize,
    cut: &CutPointResult,
    session_model_id: &str,
    instructions: Option<&str>,
) -> Result<ChunkCover, ChunkMiss> {
    if cut.is_split_turn {
        return Err(ChunkMiss::SplitTurn);
    }
    let Some(chunk_index) = entries
        .iter()
        .rposition(|entry| matches!(entry, FileEntry::SummaryChunk { .. }))
    else {
        return Err(ChunkMiss::NoChunk);
    };
    let FileEntry::SummaryChunk { payload, .. } = &entries[chunk_index] else {
        unreachable!("rposition matched a summary chunk entry")
    };
    if payload.model_id != session_model_id {
        return Err(ChunkMiss::Model);
    }
    if payload.custom_instructions.as_deref() != instructions {
        return Err(ChunkMiss::Instructions);
    }
    let Some(from_index) = entries
        .iter()
        .position(|entry| entry.id() == Some(payload.from_entry_id.as_str()))
    else {
        return Err(ChunkMiss::MissingEntry);
    };
    let Some(to_index) = entries
        .iter()
        .position(|entry| entry.id() == Some(payload.to_entry_id.as_str()))
    else {
        return Err(ChunkMiss::MissingEntry);
    };
    // The chunk must start exactly at the summarizable boundary: anything
    // before it was summarized without the chunk, and a prior compaction
    // after the chunk moves the boundary past it.
    if from_index != boundary_start || from_index > to_index {
        return Err(ChunkMiss::Boundary);
    }
    let history_end = cut.first_kept_entry_index;
    // The chunk reaches into the kept tail: its summary would duplicate
    // retained context.
    if to_index + 1 > history_end {
        return Err(ChunkMiss::KeptTail);
    }
    let gap: Vec<AgentMessage> = entries[to_index + 1..history_end]
        .iter()
        .filter_map(super::compact_session::message_from_entry)
        .collect();
    Ok(if gap.is_empty() {
        ChunkCover::Full {
            summary: payload.summary.clone(),
            usage: payload.usage,
        }
    } else {
        ChunkCover::Gap {
            summary: payload.summary.clone(),
            gap,
        }
    })
}

/// The index the background chunk ends at: the newest non-chunk row at or
/// before the cut compaction would pick now. Ending at the cut lets
/// [`chunk_cover`] fold the chunk as `Full`; a chunk reaching into the kept
/// tail never folds. `None` when no row lies in `[boundary_start..cut)`.
#[must_use]
pub fn chunk_end(
    entries: &[FileEntry],
    boundary_start: usize,
    keep_recent_tokens: u64,
) -> Option<usize> {
    let cut =
        compaction::find_cut_point(entries, boundary_start, entries.len(), keep_recent_tokens);
    let history_end = if cut.is_split_turn {
        cut.turn_start_index.unwrap_or(cut.first_kept_entry_index)
    } else {
        cut.first_kept_entry_index
    };
    entries[..history_end]
        .iter()
        .rposition(|entry| !matches!(entry, FileEntry::SummaryChunk { .. }))
        .filter(|end| *end >= boundary_start)
}

/// The read-only rolling-summaries report for one session: the rows from
/// the summarizable boundary, the cut compaction would pick now, the chunk
/// table, what the newest chunk covers against that cut, and the summarizer
/// spend. `session_model_id` is `provider/model-id`.
#[must_use]
pub fn rolling_report(
    entries: &[FileEntry],
    session_model_id: &str,
    keep_recent_tokens: u64,
) -> RollingReport {
    let boundary_start = summarizable_start(entries);
    let cut =
        compaction::find_cut_point(entries, boundary_start, entries.len(), keep_recent_tokens);
    let cover = match cover_or_miss(entries, boundary_start, &cut, session_model_id, None) {
        Ok(ChunkCover::Full { .. }) => RollingCover::Full,
        Ok(ChunkCover::Gap { gap, .. }) => RollingCover::Gap {
            messages: gap.len(),
        },
        Ok(ChunkCover::None) => RollingCover::None {
            reason: ChunkMiss::NoChunk,
        },
        Err(reason) => RollingCover::None { reason },
    };
    let timeline = entries
        .iter()
        .enumerate()
        .skip(boundary_start)
        .map(|(index, entry)| RollingTimelineRow {
            index,
            id: entry.id().map(str::to_string),
            kind: crate::session::manager_ext::entry_type(entry).to_string(),
        })
        .collect();
    let mut chunks = Vec::new();
    let mut spend = RollingSpend::default();
    for (index, entry) in entries.iter().enumerate() {
        match entry {
            FileEntry::SummaryChunk { payload, .. } => {
                let (total_tokens, cost) = payload
                    .usage
                    .map_or((0, 0.0), |usage| (usage.total_tokens, usage.cost.total.0));
                spend.chunks += 1;
                spend.chunk_tokens += total_tokens;
                spend.chunk_cost += cost;
                chunks.push(RollingChunkRow {
                    index,
                    from_entry_id: payload.from_entry_id.clone(),
                    to_entry_id: payload.to_entry_id.clone(),
                    model_id: payload.model_id.clone(),
                    prior_chunk_id: payload.prior_chunk_id.clone(),
                    total_tokens,
                    cost,
                });
            }
            FileEntry::Compaction { payload, .. } => {
                spend.compactions += 1;
                if let Some(usage) = payload.usage {
                    spend.compaction_tokens += usage.total_tokens;
                    spend.compaction_cost += usage.cost.total.0;
                }
            }
            FileEntry::Header { .. }
            | FileEntry::Message { .. }
            | FileEntry::ToolStarted { .. }
            | FileEntry::ToolProgress { .. }
            | FileEntry::ThinkingLevelChange { .. }
            | FileEntry::ServiceTierChange { .. }
            | FileEntry::ModelChange { .. }
            | FileEntry::BranchSummary { .. }
            | FileEntry::Custom { .. }
            | FileEntry::ChildUsageAttributed { .. }
            | FileEntry::CustomMessage { .. }
            | FileEntry::Label { .. }
            | FileEntry::SessionInfo { .. }
            | FileEntry::SessionState { .. }
            | FileEntry::GitState { .. }
            | FileEntry::Unknown { .. } => {}
        }
    }
    RollingReport {
        boundary_index: boundary_start,
        cut_index: cut.first_kept_entry_index,
        timeline,
        chunks,
        cover,
        spend,
    }
}

/// The model-visible messages of the summarizable span `[start..end]` —
/// the background job's input, filtered by the same row rule the blocking
/// summarizer uses.
#[must_use]
pub fn summarizable_messages(entries: &[FileEntry], start: usize, end: usize) -> Vec<AgentMessage> {
    entries[start..end]
        .iter()
        .filter_map(super::compact_session::message_from_entry)
        .collect()
}

/// The completion budget for the background chunk's summarizer call: the
/// same budget the blocking history summary gets.
#[must_use]
pub fn chunk_completion_budget(reserve_tokens: u64) -> u64 {
    super::compact_session::summarization::history_summary_completion_budget(reserve_tokens)
}

/// The durable row for a chunk spanning `[from..to]`, built by the
/// background job.
#[must_use]
pub fn summary_chunk_payload(
    from_entry_id: String,
    to_entry_id: String,
    summary: String,
    model: &pa_types::ai::Model,
    usage: Option<pa_types::ai::Usage>,
) -> SummaryChunkEntry {
    SummaryChunkEntry {
        from_entry_id,
        to_entry_id,
        summary,
        model_id: format!("{}/{}", model.provider, model.id),
        usage,
        prior_chunk_id: None,
        custom_instructions: None,
    }
}

#[cfg(test)]
#[path = "rolling_summary_tests.rs"]
mod rolling_summary_tests;
