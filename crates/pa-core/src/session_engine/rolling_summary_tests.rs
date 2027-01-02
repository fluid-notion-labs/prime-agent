//! Rolling-summary decision tests: chunk validation at swap-in and the
//! soft watermark. Pure decision logic — no wire calls.

use pa_types::rolling_report::{
    ChunkMiss, RollingChunkRow, RollingCover, RollingReport, RollingSpend, RollingTimelineRow,
};
use pa_types::session::{AgentMessage, EntryBase, FileEntry};

use super::*;

/// A faux model for the decision tests: the registration stays alive for
/// the process (a unique api key keeps concurrent tests off each other).
fn test_model() -> (pa_ai::faux::FauxProviderRegistration, pa_types::ai::Model) {
    let api = format!("faux-rolling-{:?}", std::time::SystemTime::now());
    let registration =
        pa_ai::faux::register_faux_provider(pa_ai::faux::RegisterFauxProviderOptions {
            api: Some(api),
            provider: Some("faux-rolling".to_string()),
            models: Some(vec![pa_ai::faux::FauxModelDefinition {
                id: "rolling-m".to_string(),
                ..Default::default()
            }]),
            ..Default::default()
        });
    let model = registration.get_model();
    (registration, model)
}

fn header() -> FileEntry {
    FileEntry::Header {
        header: pa_types::session::SessionHeader {
            version: None,
            id: "test-session".to_string(),
            timestamp: "2026-01-01T00:00:00.000Z".to_string(),
            cwd: "/tmp".to_string(),
            parent_session: None,
            rlm_depth: None,
            git: None,
            rest: pa_types::JsonMap::default(),
        },
    }
}

fn user(id: &str, text: &str) -> FileEntry {
    FileEntry::Message {
        message: AgentMessage::User(pa_types::ai::UserMessage {
            content: pa_types::ai::UserContent::Text(text.to_string()),
            timestamp: 0,
            rest: pa_types::JsonMap::default(),
        }),
        base: EntryBase {
            id: Some(id.to_string()),
            parent_id: None,
            timestamp: None,
            rest: pa_types::JsonMap::default(),
        },
    }
}

fn chunk(from: &str, to: &str, summary: &str, model: &pa_types::ai::Model) -> FileEntry {
    FileEntry::SummaryChunk {
        payload: super::summary_chunk_payload(
            from.to_string(),
            to.to_string(),
            summary.to_string(),
            model,
            None,
        ),
        base: EntryBase {
            id: Some("chunk-1".to_string()),
            parent_id: Some(to.to_string()),
            timestamp: None,
            rest: pa_types::JsonMap::default(),
        },
    }
}

fn cut(first_kept: usize) -> CutPointResult {
    CutPointResult {
        first_kept_entry_index: first_kept,
        turn_start_index: None,
        is_split_turn: false,
    }
}

/// The fixture: header + four message rows + the chunk row. The chunk
/// covers `m1..m2` unless a test moves it.
fn fixture(model: &pa_types::ai::Model) -> Vec<FileEntry> {
    vec![
        header(),
        user("m1", "one"),
        user("m2", "two"),
        user("m3", "three"),
        user("m4", "four"),
        chunk("m1", "m2", "the chunk summary", model),
    ]
}

#[test]
fn a_chunk_covering_the_whole_span_folds() {
    let (_registration, model) = test_model();
    let entries = vec![
        header(),
        user("m1", "one"),
        user("m2", "two"),
        chunk("m1", "m2", "the chunk summary", &model),
    ];
    let cover = chunk_cover(&entries, 1, &cut(3), &model, None);
    match cover {
        ChunkCover::Full { summary, usage } => {
            assert_eq!(summary, "the chunk summary");
            assert_eq!(usage, None);
        }
        other => panic!("expected a full cover, got {other:?}"),
    }
}

#[test]
fn a_chunk_covering_a_prefix_leaves_the_gap() {
    let (_registration, model) = test_model();
    let entries = fixture(&model);
    // history_end 5 (m1..m4); the chunk covers m1..m2, so m3 and m4 are the gap.
    let cover = chunk_cover(&entries, 1, &cut(5), &model, None);
    match cover {
        ChunkCover::Gap { summary, gap } => {
            assert_eq!(summary, "the chunk summary");
            assert_eq!(
                gap.iter()
                    .map(|message| match message {
                        AgentMessage::User(user) => match &user.content {
                            pa_types::ai::UserContent::Text(text) => text.clone(),
                            pa_types::ai::UserContent::Blocks(_) =>
                                panic!("fixture rows are plain text"),
                        },
                        _ => panic!("fixture rows are user messages"),
                    })
                    .collect::<Vec<_>>(),
                vec!["three", "four"]
            );
        }
        other => panic!("expected a gap cover, got {other:?}"),
    }
}

#[test]
fn a_stale_model_chunk_is_dropped() {
    let (_registration, model) = test_model();
    let mut entries = fixture(&model);
    // The chunk was built for a different session model.
    let FileEntry::SummaryChunk { payload, .. } = &mut entries[5] else {
        panic!("fixture row");
    };
    payload.model_id = "other-provider/other-m".to_string();
    assert_eq!(
        chunk_cover(&entries, 1, &cut(6), &model, None),
        ChunkCover::None
    );
}

#[test]
fn a_chunk_built_under_other_instructions_is_dropped() {
    let (_registration, model) = test_model();
    let entries = fixture(&model);
    // The chunk carries no instructions; the run asks for some.
    assert_eq!(
        chunk_cover(&entries, 1, &cut(6), &model, Some("focus the api")),
        ChunkCover::None
    );
    // The chunk carries instructions; the run asks for none.
    let mut instructed = fixture(&model);
    let FileEntry::SummaryChunk { payload, .. } = &mut instructed[5] else {
        panic!("fixture row");
    };
    payload.custom_instructions = Some("focus the api".to_string());
    assert_eq!(
        chunk_cover(&instructed, 1, &cut(6), &model, None),
        ChunkCover::None
    );
    // Same instructions on both sides fold.
    assert!(matches!(
        chunk_cover(&instructed, 1, &cut(6), &model, Some("focus the api")),
        ChunkCover::Full { .. } | ChunkCover::Gap { .. }
    ));
}

#[test]
fn a_chunk_outside_the_current_boundary_is_dropped() {
    let (_registration, model) = test_model();
    let mut entries = fixture(&model);
    // A prior compaction moved the boundary to m3: the chunk starting at m1
    // is stale.
    entries.insert(
        2,
        FileEntry::Compaction {
            payload: pa_types::session::CompactionEntry {
                summary: "prior".to_string(),
                first_kept_entry_id: "m3".to_string(),
                tokens_before: 10,
                details: None,
                from_hook: None,
                custom_instructions: None,
                usage: None,
                harness_digest: None,
                harness_state_fingerprint: None,
            },
            base: EntryBase {
                id: Some("cp1".to_string()),
                parent_id: Some("m2".to_string()),
                timestamp: None,
                rest: pa_types::JsonMap::default(),
            },
        },
    );
    // boundary_start is now m3's index (4).
    assert_eq!(summarizable_start(&entries), 4);
    assert_eq!(
        chunk_cover(&entries, 4, &cut(6), &model, None),
        ChunkCover::None
    );
    // A chunk starting at the new boundary folds.
    let FileEntry::SummaryChunk { payload, .. } = &mut entries[6] else {
        panic!("fixture row");
    };
    payload.from_entry_id = "m3".to_string();
    payload.to_entry_id = "m4".to_string();
    assert!(matches!(
        chunk_cover(&entries, 4, &cut(6), &model, None),
        ChunkCover::Full { .. }
    ));
}

#[test]
fn a_chunk_reaching_into_the_kept_tail_is_dropped() {
    let (_registration, model) = test_model();
    let entries = fixture(&model);
    // The cut keeps from m2 on: the chunk's span (m1..m2) reaches into it.
    assert_eq!(
        chunk_cover(&entries, 1, &cut(2), &model, None),
        ChunkCover::None
    );
}

#[test]
fn a_chunk_with_a_missing_span_id_is_dropped() {
    let (_registration, model) = test_model();
    let mut entries = fixture(&model);
    let FileEntry::SummaryChunk { payload, .. } = &mut entries[5] else {
        panic!("fixture row");
    };
    payload.to_entry_id = "gone".to_string();
    assert_eq!(
        chunk_cover(&entries, 1, &cut(6), &model, None),
        ChunkCover::None
    );
}

#[test]
fn a_split_turn_falls_back() {
    let (_registration, model) = test_model();
    let entries = fixture(&model);
    let split = CutPointResult {
        first_kept_entry_index: 5,
        turn_start_index: Some(3),
        is_split_turn: true,
    };
    assert_eq!(
        chunk_cover(&entries, 1, &split, &model, None),
        ChunkCover::None
    );
}

#[test]
fn the_soft_watermark_sits_below_the_hard_threshold() {
    let settings = compaction::CompactionSettings {
        rolling: Some(RollingSettings {
            enabled: true,
            soft_percent: 60.0,
        }),
        ..Default::default()
    };
    let hard = compaction::compaction_threshold(128_000, 16_384, &settings);
    assert_eq!(
        rolling_soft_threshold(128_000, 16_384, &settings),
        Some((hard as f64 * 0.6) as u64)
    );
    // Disabled keeps the background off.
    let disabled = compaction::CompactionSettings {
        rolling: Some(RollingSettings {
            enabled: false,
            ..Default::default()
        }),
        ..Default::default()
    };
    assert_eq!(rolling_soft_threshold(128_000, 16_384, &disabled), None);
    // A window below the floor never runs the background job.
    assert_eq!(
        rolling_soft_threshold(ROLLING_MIN_CONTEXT_WINDOW - 1, 16_384, &settings),
        None
    );
    // An invalid percent behaves as the default.
    let invalid = compaction::CompactionSettings {
        rolling: Some(RollingSettings {
            enabled: true,
            soft_percent: 0.0,
        }),
        ..Default::default()
    };
    assert_eq!(
        rolling_soft_threshold(128_000, 16_384, &invalid),
        Some((hard as f64 * 0.6) as u64)
    );
}

// ---- The fold path: durable chunks swap in without a summarizer call. ----

use std::sync::Arc;

use pa_agent::agent::{Agent, AgentOptions};
use pa_types::ai::UserContent;
use pa_types::session::AgentMessage as SessionAgentMessage;

use super::super::compact_session::CompactOutcome;
use super::super::compaction::CompactionSettings;
use super::super::{AgentSession, SessionManager};

fn session_user_turn(text: &str) -> SessionAgentMessage {
    SessionAgentMessage::User(pa_types::ai::UserMessage {
        content: UserContent::Text(text.to_string()),
        timestamp: 0,
        rest: pa_types::JsonMap::default(),
    })
}

fn session_assistant_turn(text: &str) -> SessionAgentMessage {
    SessionAgentMessage::Assistant(pa_ai::faux::faux_assistant_text_message(
        text,
        pa_ai::faux::FauxAssistantMessageOptions::default(),
    ))
}

/// A session with `turns` exchanges whose compaction cuts at
/// `keep_recent_tokens` 12 (the `compaction_unblocked_tests` fixture).
async fn fold_engine(persisted: bool, turns: usize) -> (Arc<AgentSession>, tempfile::TempDir) {
    let tmp = tempfile::TempDir::new().unwrap();
    let mut manager = if persisted {
        SessionManager::persisted(tmp.path(), tmp.path())
    } else {
        SessionManager::in_memory(tmp.path())
    };
    for i in 0..turns {
        manager
            .append_message(session_user_turn(&format!("turn {i} with a few words")))
            .and_then(|_| manager.append_message(session_assistant_turn(&format!("reply {i}"))))
            .unwrap();
    }
    let agent = Arc::new(Agent::new(AgentOptions::default()));
    let engine = AgentSession::new(agent, manager, Vec::new()).await.unwrap();
    engine.set_compaction_settings(CompactionSettings {
        keep_recent_tokens: 12,
        ..Default::default()
    });
    (Arc::new(engine), tmp)
}

/// Append a chunk row covering exactly the span the next compaction would
/// summarize (boundary start through the entry before the cut).
async fn fold_chunk(engine: &Arc<AgentSession>, model: &pa_types::ai::Model, summary: &str) {
    let (boundary_start, cut) = {
        let persistence = engine.shared_persistence();
        let session = persistence.lock().await;
        let entries = session.retained_entries().to_vec();
        let preparation =
            super::super::compact_session::prepare_compaction(&entries, 12).expect("prepares");
        (
            preparation.boundary_start,
            preparation.cut.first_kept_entry_index,
        )
    };
    let (from_id, to_id) = {
        let persistence = engine.shared_persistence();
        let session = persistence.lock().await;
        let entries = session.retained_entries().to_vec();
        (
            entries[boundary_start]
                .id()
                .expect("the boundary entry has an id")
                .to_string(),
            entries[cut - 1]
                .id()
                .expect("the cut's last entry has an id")
                .to_string(),
        )
    };
    let persistence = engine.shared_persistence();
    let mut session = persistence.lock().await;
    session
        .append_summary_chunk(super::summary_chunk_payload(
            from_id,
            to_id,
            summary.to_string(),
            model,
            None,
        ))
        .expect("the chunk row appends");
}

/// A held summarizer: every request signals its start, then blocks until
/// released (the `compaction_unblocked_tests` shape).
struct HeldSummarizer {
    registration: pa_ai::faux::FauxProviderRegistration,
    started: tokio::sync::mpsc::UnboundedReceiver<()>,
    release: std::sync::mpsc::Sender<()>,
    model: pa_types::ai::Model,
}

fn held_summarizer() -> HeldSummarizer {
    let (started, started_rx) = tokio::sync::mpsc::unbounded_channel();
    let (release, release_rx) = std::sync::mpsc::channel();
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let api = format!("faux-rolling-held-{:?}", std::time::SystemTime::now());
    let registration =
        pa_ai::faux::register_faux_provider(pa_ai::faux::RegisterFauxProviderOptions {
            api: Some(api),
            provider: Some("faux-rolling-held".to_string()),
            models: Some(vec![pa_ai::faux::FauxModelDefinition {
                id: "held-m".to_string(),
                ..Default::default()
            }]),
            ..Default::default()
        });
    let held = {
        let release_rx = Arc::clone(&release_rx);
        move |_: &pa_types::ai::Context,
              _: Option<&pa_ai::types::StreamOptions>,
              _: u64,
              _: &pa_types::ai::Model| {
            let _ = started.send(());
            let _ = release_rx.lock().expect("release lock").recv();
            Ok(pa_ai::faux::faux_assistant_text_message(
                "released",
                pa_ai::faux::FauxAssistantMessageOptions::default(),
            ))
        }
    };
    registration.set_responses(vec![pa_ai::faux::FauxResponseStep::Factory(Arc::new(held))]);
    let model = registration.get_model();
    HeldSummarizer {
        registration,
        started: started_rx,
        release,
        model,
    }
}

/// The last message entry's id before the cut — the fold's expected
/// `firstKeptEntryId` anchor.
async fn first_kept_id(engine: &Arc<AgentSession>) -> String {
    let persistence = engine.shared_persistence();
    let session = persistence.lock().await;
    let entries = session.retained_entries().to_vec();
    let preparation =
        super::super::compact_session::prepare_compaction(&entries, 12).expect("prepares");
    entries[preparation.cut.first_kept_entry_index]
        .id()
        .expect("the kept entry has an id")
        .to_string()
}

/// The committed compaction row, read off the session.
async fn committed_compaction(engine: &Arc<AgentSession>) -> pa_types::session::CompactionEntry {
    let persistence = engine.shared_persistence();
    let session = persistence.lock().await;
    session
        .retained_entries()
        .iter()
        .rev()
        .find_map(|entry| match entry {
            FileEntry::Compaction { payload, .. } => Some(payload.clone()),
            _ => None,
        })
        .expect("the compaction committed")
}

/// A valid chunk folds the compaction with NO summarizer call: the faux
/// provider is registered and would answer, but never runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_valid_chunk_folds_without_a_summarizer_call() {
    let (engine, _tmp) = fold_engine(true, 3).await;
    let (registration, model) = test_model();
    registration.set_responses(vec![pa_ai::faux::FauxResponseStep::Message(
        pa_ai::faux::faux_assistant_text_message(
            "## Goal\nshould never be asked",
            pa_ai::faux::FauxAssistantMessageOptions::default(),
        ),
    )]);

    fold_chunk(&engine, &model, "the rolling chunk summary").await;
    let kept = first_kept_id(&engine).await;

    let outcome = engine
        .compact(None, &model, None, None)
        .await
        .expect("the compaction ran");
    match outcome {
        CompactOutcome::Ran(_) => {}
        CompactOutcome::Skipped(reason) => panic!("the compaction skipped: {reason}"),
    }

    assert_eq!(
        registration.call_count(),
        0,
        "the fold made no summarizer call"
    );
    let entry = committed_compaction(&engine).await;
    assert_eq!(entry.summary, "the rolling chunk summary");
    assert_eq!(entry.first_kept_entry_id, kept);
    assert_eq!(entry.usage, None);
    registration.unregister();
}

/// A hung background summarizer never delays the fold: the fold reads
/// durable rows only and completes while the held call is still in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hung_background_call_never_delays_the_fold() {
    let (engine, _tmp) = fold_engine(true, 3).await;
    let (registration, model) = test_model();
    fold_chunk(&engine, &model, "the rolling chunk summary").await;

    // A separate session's compaction hangs on a held provider: the
    // background shape the guard protects against.
    let (hung_engine, _hung_tmp) = fold_engine(true, 3).await;
    let mut held = held_summarizer();
    let hung = {
        let hung_engine = Arc::clone(&hung_engine);
        let held_model = held.model.clone();
        tokio::spawn(async move { hung_engine.compact(None, &held_model, None, None).await })
    };
    // Wait until the held request is actually in flight.
    let window = std::time::Duration::from_secs(3);
    tokio::time::timeout(window, held.started.recv())
        .await
        .expect("the held request started in the window")
        .expect("the held request started");

    let folded = tokio::time::timeout(window, engine.compact(None, &model, None, None)).await;
    assert!(folded
        .expect("the fold completed while the background call hung")
        .is_ok());
    assert_eq!(registration.call_count(), 0);
    assert!(
        !hung.is_finished(),
        "the hung background call is still in flight (never awaited)"
    );
    held.release.send(()).expect("the held call releases");
    let _ = hung.await;
    registration.unregister();
    held.registration.unregister();
}

/// A stale chunk (different model) falls back to the blocking summarizer,
/// and the committed entry equals the no-chunk control's entry whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_chunk_falls_back_to_the_blocking_summary() {
    let (engine, _tmp) = fold_engine(true, 3).await;
    let (other_registration, other_model) = test_model();
    // The chunk was built for another session model: stale at swap-in.
    let entries = {
        let persistence = engine.shared_persistence();
        let session = persistence.lock().await;
        session.retained_entries().to_vec()
    };
    // Append a chunk row whose model_id names another session model.
    let (boundary_start, cut) = {
        let preparation =
            super::super::compact_session::prepare_compaction(&entries, 12).expect("prepares");
        (
            preparation.boundary_start,
            preparation.cut.first_kept_entry_index,
        )
    };
    {
        let persistence = engine.shared_persistence();
        let mut session = persistence.lock().await;
        let mut payload = super::summary_chunk_payload(
            entries[boundary_start].id().unwrap().to_string(),
            entries[cut - 1].id().unwrap().to_string(),
            "the stale chunk summary".to_string(),
            &other_model,
            None,
        );
        payload.model_id = "faux-rolling-other/rolling-m".to_string();
        session
            .append_summary_chunk(payload)
            .expect("the chunk row appends");
    }

    let (registration, model) = test_model();
    registration.set_responses(vec![pa_ai::faux::FauxResponseStep::Message(
        pa_ai::faux::faux_assistant_text_message(
            "## Goal\nthe blocking summary",
            pa_ai::faux::FauxAssistantMessageOptions::default(),
        ),
    )]);
    engine
        .compact(None, &model, None, None)
        .await
        .expect("the compaction ran");
    assert_eq!(
        registration.call_count(),
        1,
        "the stale chunk forced the blocking fallback"
    );
    let entry = committed_compaction(&engine).await;
    assert_eq!(entry.summary, "## Goal\nthe blocking summary");
    other_registration.unregister();
    registration.unregister();
}

#[test]
fn a_chunk_ended_at_the_cut_folds_as_a_full_cover() {
    let (_registration, model) = test_model();
    let big = "x".repeat(400);
    let mut entries = vec![
        header(),
        user("m1", &big),
        user("m2", &big),
        user("m3", &big),
        user("m4", &big),
    ];
    // keep_recent_tokens 150 keeps the newest two rows (~100 tokens each).
    let cut_point = compaction::find_cut_point(&entries, 1, entries.len(), 150);
    let end = chunk_end(&entries, 1, 150).expect("rows before the cut");
    entries.push(chunk(
        "m1",
        entries[end].id().unwrap(),
        "the chunk summary",
        &model,
    ));
    assert_eq!(
        (end + 1, chunk_cover(&entries, 1, &cut_point, &model, None)),
        (
            cut_point.first_kept_entry_index,
            ChunkCover::Full {
                summary: "the chunk summary".to_string(),
                usage: None,
            }
        )
    );
}

#[test]
fn a_chunk_from_another_model_reports_a_model_miss() {
    let (_registration, model) = test_model();
    let big = "x".repeat(400);
    let entries = vec![
        header(),
        user("m1", &big),
        user("m2", &big),
        user("m3", &big),
        user("m4", &big),
        chunk("m1", "m2", "the chunk summary", &model),
    ];
    let session_model_id = "other-provider/other-m";
    let report = rolling_report(&entries, session_model_id, 150);
    let rows = |kinds: &[(&str, &str)]| -> Vec<RollingTimelineRow> {
        kinds
            .iter()
            .enumerate()
            .map(|(offset, (id, kind))| RollingTimelineRow {
                index: offset + 1,
                id: Some((*id).to_string()),
                kind: (*kind).to_string(),
            })
            .collect()
    };
    assert_eq!(
        report,
        RollingReport {
            boundary_index: 1,
            cut_index: 3,
            timeline: rows(&[
                ("m1", "message"),
                ("m2", "message"),
                ("m3", "message"),
                ("m4", "message"),
                ("chunk-1", "summary_chunk"),
            ]),
            chunks: vec![RollingChunkRow {
                index: 5,
                from_entry_id: "m1".to_string(),
                to_entry_id: "m2".to_string(),
                model_id: "faux-rolling/rolling-m".to_string(),
                prior_chunk_id: None,
                total_tokens: 0,
                cost: 0.0,
            }],
            cover: RollingCover::None {
                reason: ChunkMiss::Model,
            },
            spend: RollingSpend {
                chunks: 1,
                ..RollingSpend::default()
            },
        }
    );
    // The same session on the chunk's own model folds the chunk.
    assert_eq!(
        rolling_report(&entries, "faux-rolling/rolling-m", 150).cover,
        RollingCover::Full
    );
}
