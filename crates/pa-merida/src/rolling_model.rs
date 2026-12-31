//! Owned model of the rolling-summaries report: what the background chunks
//! cover and cost for the open session. Built off the paint path from the
//! daemon's `get_rolling_report` data; the view only reads it.

use pa_types::rolling_report::{ChunkMiss, RollingCover, RollingReport};
use serde_json::Value;

/// Where a timeline row sits against the compaction boundary and cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineMark {
    /// A row between the boundary and the cut: compaction would summarize it.
    Summarized,
    /// The first summarizable row.
    Boundary,
    /// The first kept row at the cut compaction would pick now.
    Cut,
    /// The boundary and the cut are the same row.
    BoundaryAndCut,
    /// A row at or after the cut: kept verbatim.
    Kept,
}

/// One session row on the timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineLine {
    pub index: usize,
    pub kind: String,
    pub id: String,
    pub mark: TimelineMark,
}

/// One durable summary chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkLine {
    pub index: usize,
    pub from: String,
    pub to: String,
    pub model: String,
    pub usage: String,
}

/// The loaded report, as display rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollingView {
    /// `Full`, `Gap: N messages`, or `None: <reason>`.
    pub verdict: String,
    pub timeline: Vec<TimelineLine>,
    pub chunks: Vec<ChunkLine>,
    pub chunk_spend: String,
    pub compaction_spend: String,
}

/// The facet's data: nothing yet, a report, or why it could not load.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RollingModel {
    #[default]
    NotLoaded,
    Loaded(RollingView),
    Failed(String),
}

fn miss_text(miss: ChunkMiss) -> &'static str {
    match miss {
        ChunkMiss::NoChunk => "no chunk",
        ChunkMiss::SplitTurn => "cut splits a turn",
        ChunkMiss::Model => "built by another model",
        ChunkMiss::Instructions => "other custom instructions",
        ChunkMiss::MissingEntry => "chunk entry not on the branch",
        ChunkMiss::Boundary => "chunk starts off the boundary",
        ChunkMiss::KeptTail => "chunk reaches into the kept tail",
    }
}

fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

fn spend_text(count: usize, label: &str, tokens: u64, cost: f64) -> String {
    format!("{count} {label}: {tokens} tokens, ${cost:.4}")
}

impl RollingView {
    /// Display rows for `report`.
    #[must_use]
    pub fn from_report(report: &RollingReport) -> Self {
        let timeline = report
            .timeline
            .iter()
            .map(|row| {
                let boundary = row.index == report.boundary_index;
                let cut = row.index == report.cut_index;
                let mark = match (boundary, cut) {
                    (true, true) => TimelineMark::BoundaryAndCut,
                    (true, false) => TimelineMark::Boundary,
                    (false, true) => TimelineMark::Cut,
                    (false, false) if row.index < report.cut_index => TimelineMark::Summarized,
                    (false, false) => TimelineMark::Kept,
                };
                TimelineLine {
                    index: row.index,
                    kind: row.kind.clone(),
                    id: row.id.as_deref().map_or_default(short_id),
                    mark,
                }
            })
            .collect();
        let chunks = report
            .chunks
            .iter()
            .map(|chunk| ChunkLine {
                index: chunk.index,
                from: short_id(&chunk.from_entry_id),
                to: short_id(&chunk.to_entry_id),
                model: chunk.model_id.clone(),
                usage: format!("{} tokens, ${:.4}", chunk.total_tokens, chunk.cost),
            })
            .collect();
        let verdict = match report.cover {
            RollingCover::Full => "Full".to_owned(),
            RollingCover::Gap { messages } => format!("Gap: {messages} messages"),
            RollingCover::None { reason } => format!("None: {}", miss_text(reason)),
        };
        let spend = &report.spend;
        Self {
            verdict,
            timeline,
            chunks,
            chunk_spend: spend_text(spend.chunks, "chunks", spend.chunk_tokens, spend.chunk_cost),
            compaction_spend: spend_text(
                spend.compactions,
                "compactions",
                spend.compaction_tokens,
                spend.compaction_cost,
            ),
        }
    }
}

impl RollingModel {
    /// Parse the `get_rolling_report` reply data.
    #[must_use]
    pub fn from_reply(data: &Value) -> Self {
        match serde_json::from_value::<RollingReport>(data.clone()) {
            Ok(report) => Self::Loaded(RollingView::from_report(&report)),
            Err(error) => Self::Failed(format!("Could not read the rolling report: {error}")),
        }
    }

    /// Chunk and timeline row counts, once loaded.
    #[must_use]
    pub fn counts(&self) -> Option<(u64, u64)> {
        match self {
            Self::Loaded(view) => Some((view.chunks.len() as u64, view.timeline.len() as u64)),
            Self::NotLoaded | Self::Failed(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pa_types::rolling_report::{RollingChunkRow, RollingSpend, RollingTimelineRow};

    fn row(index: usize, kind: &str) -> RollingTimelineRow {
        RollingTimelineRow {
            index,
            id: Some(format!("row{index}")),
            kind: kind.to_owned(),
        }
    }

    #[test]
    fn report_becomes_marked_rows_chunks_verdict_and_spend() {
        let report = RollingReport {
            boundary_index: 1,
            cut_index: 3,
            timeline: vec![
                row(1, "message"),
                row(2, "message"),
                row(3, "message"),
                row(4, "message"),
            ],
            chunks: vec![RollingChunkRow {
                index: 2,
                from_entry_id: "row1".to_owned(),
                to_entry_id: "row2".to_owned(),
                model_id: "prime/m1".to_owned(),
                prior_chunk_id: None,
                total_tokens: 1200,
                cost: 0.0123,
            }],
            cover: RollingCover::None {
                reason: ChunkMiss::Model,
            },
            spend: RollingSpend {
                chunks: 1,
                chunk_tokens: 1200,
                chunk_cost: 0.0123,
                compactions: 0,
                compaction_tokens: 0,
                compaction_cost: 0.0,
            },
        };
        let line = |index, mark| TimelineLine {
            index,
            kind: "message".to_owned(),
            id: format!("row{index}"),
            mark,
        };

        assert_eq!(
            RollingView::from_report(&report),
            RollingView {
                verdict: "None: built by another model".to_owned(),
                timeline: vec![
                    line(1, TimelineMark::Boundary),
                    line(2, TimelineMark::Summarized),
                    line(3, TimelineMark::Cut),
                    line(4, TimelineMark::Kept),
                ],
                chunks: vec![ChunkLine {
                    index: 2,
                    from: "row1".to_owned(),
                    to: "row2".to_owned(),
                    model: "prime/m1".to_owned(),
                    usage: "1200 tokens, $0.0123".to_owned(),
                }],
                chunk_spend: "1 chunks: 1200 tokens, $0.0123".to_owned(),
                compaction_spend: "0 compactions: 0 tokens, $0.0000".to_owned(),
            }
        );
    }
}
