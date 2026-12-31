//! Wire shape of the rolling-summaries report: what the background chunks
//! cover and cost for one session. Primitives only; no session content.

use serde::{Deserialize, Serialize};

/// Why no rolling chunk can fold at the next compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChunkMiss {
    /// The session has no `summary_chunk` row.
    NoChunk,
    /// The cut splits a turn, which never folds a chunk.
    SplitTurn,
    /// The chunk was built by a different model than the session model.
    Model,
    /// The chunk was built with different custom instructions.
    Instructions,
    /// The chunk's `from` or `to` entry is not on the branch.
    MissingEntry,
    /// The chunk does not start at the summarizable boundary.
    Boundary,
    /// The chunk reaches into the kept tail.
    KeptTail,
}

/// What the newest chunk covers against the cut compaction would pick now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RollingCover {
    /// The chunk ends at the cut: no history wire call.
    Full,
    /// The chunk covers a prefix; `messages` still need a summarizer call.
    Gap { messages: usize },
    /// No usable chunk.
    None { reason: ChunkMiss },
}

/// One session row from the summarizable boundary on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollingTimelineRow {
    pub index: usize,
    pub id: Option<String>,
    /// The row's `type` tag.
    pub kind: String,
}

/// One durable `summary_chunk` row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollingChunkRow {
    pub index: usize,
    pub from_entry_id: String,
    pub to_entry_id: String,
    pub model_id: String,
    pub prior_chunk_id: Option<String>,
    pub total_tokens: u64,
    pub cost: f64,
}

/// Summarizer spend: background chunks against compactions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollingSpend {
    pub chunks: usize,
    pub chunk_tokens: u64,
    pub chunk_cost: f64,
    pub compactions: usize,
    pub compaction_tokens: u64,
    pub compaction_cost: f64,
}

/// The `get_rolling_report` response data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollingReport {
    /// Index of the first summarizable row (the compaction boundary).
    pub boundary_index: usize,
    /// Index of the first kept row at the cut compaction would pick now.
    pub cut_index: usize,
    pub timeline: Vec<RollingTimelineRow>,
    pub chunks: Vec<RollingChunkRow>,
    pub cover: RollingCover,
    pub spend: RollingSpend,
}
