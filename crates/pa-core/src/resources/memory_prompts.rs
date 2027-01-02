//! Memory-backed prompt slots: `system/*` memories stand in for a missing
//! SYSTEM.md, `user/*` memories for a missing `APPEND_SYSTEM.md`. Memories
//! tagged `context` (in `metadata.tags`) load from anywhere. Files win per
//! slot, so nothing changes until the user moves them away.

use crate::refinement::{HarnessEntry, HarnessState, RefinementKind};

const SYSTEM_PREFIX: &str = "system/";
const USER_PREFIX: &str = "user/";
const SEED_ROOT_ID: &str = "system/rlm";
const SEED_API_PREFIX: &str = "system/rlm/api-";
const CONTEXT_TAG: &str = "context";
/// Tag-only extras per slot, and the characters each keeps before it
/// turns into a pointer.
const MAX_CONTEXT_EXTRAS: usize = 5;
const CONTEXT_EXTRA_CHARS: usize = 600;

/// Which source feeds each prompt slot, with sizes; `None` = the file or
/// built-in layers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryPromptSources {
    pub system: Option<MemorySlot>,
    pub append: Option<MemorySlot>,
}

/// One slot rendered from memories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySlot {
    pub entries: usize,
    pub bytes: usize,
}

/// The rendered slots; `system_warning` explains why `system/*` was not used.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct RenderedMemoryPrompts {
    pub system: Option<String>,
    pub append: Option<String>,
    pub system_warning: Option<String>,
    pub system_entries: usize,
    pub append_entries: usize,
}

fn is_context_tagged(entry: &HarnessEntry) -> bool {
    entry
        .metadata
        .get("tags")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some(CONTEXT_TAG)))
}

fn render_entries(prefix: &str, memories: &[&HarnessEntry]) -> Vec<String> {
    let mut parts: Vec<String> = memories
        .iter()
        .filter(|entry| entry.id.starts_with(prefix))
        .map(|entry| entry.content.trim().to_string())
        .filter(|text| !text.is_empty())
        .collect();
    let extras = memories
        .iter()
        .filter(|entry| {
            !entry.id.starts_with(SYSTEM_PREFIX)
                && !entry.id.starts_with(USER_PREFIX)
                && is_context_tagged(entry)
        })
        .filter(|_| prefix == SYSTEM_PREFIX);
    for entry in extras.take(MAX_CONTEXT_EXTRAS) {
        let text = entry.content.trim();
        if text.chars().count() > CONTEXT_EXTRA_CHARS {
            let cut: String = text.chars().take(CONTEXT_EXTRA_CHARS).collect();
            parts.push(format!("{cut}\n(read full: {})", entry.id));
        } else {
            parts.push(text.to_string());
        }
    }
    parts
}

/// Render both slots from the global memories. The `system/*` slot is used
/// only when the seed marker and the seeded API entries are present;
/// otherwise it is skipped with a warning (never a partial static prompt).
pub(crate) fn render_memory_prompts(state: &HarnessState) -> RenderedMemoryPrompts {
    let Some(memories) = state.entries.get(&RefinementKind::Memory) else {
        return RenderedMemoryPrompts::default();
    };
    let memories: Vec<&HarnessEntry> = memories.values().collect();
    let mut rendered = RenderedMemoryPrompts::default();

    let system_parts = render_entries(SYSTEM_PREFIX, &memories);
    if !system_parts.is_empty() {
        let seeded = memories.iter().any(|entry| {
            entry.id == SEED_ROOT_ID
                && entry
                    .metadata
                    .get("seeded")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
        });
        let has_api = memories
            .iter()
            .any(|entry| entry.id.starts_with(SEED_API_PREFIX));
        if seeded && has_api {
            rendered.system_entries = system_parts.len();
            rendered.system = Some(system_parts.join("\n\n"));
        } else {
            rendered.system_warning = Some(
                "system/* memories exist but are not seeded (system/rlm metadata.seeded and system/rlm/api-* entries); using the built-in system prompt"
                    .to_string(),
            );
        }
    }

    let append_parts = render_entries(USER_PREFIX, &memories);
    if !append_parts.is_empty() {
        rendered.append_entries = append_parts.len();
        rendered.append = Some(append_parts.join("\n\n"));
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refinement::empty_harness_state;

    fn memory(id: &str, content: &str, metadata: &serde_json::Value) -> HarnessEntry {
        HarnessEntry {
            id: id.to_string(),
            kind: RefinementKind::Memory,
            title: id.to_string(),
            content: content.to_string(),
            path: "general".to_string(),
            scope: None,
            reference: serde_json::Map::new(),
            arguments: serde_json::Map::new(),
            metadata: metadata.as_object().cloned().unwrap_or_default(),
            source: "agent".to_string(),
            created_at: String::new(),
            updated_at: String::new(),
            version: 1,
        }
    }

    fn state_with(entries: Vec<HarnessEntry>) -> HarnessState {
        let mut state = empty_harness_state();
        let memories = state.entries.get_mut(&RefinementKind::Memory).unwrap();
        for entry in entries {
            memories.insert(entry.id.clone(), entry);
        }
        state
    }

    #[test]
    fn no_reserved_memories_renders_nothing() {
        let state = state_with(vec![memory("other/a", "x", &serde_json::json!({}))]);
        assert_eq!(
            render_memory_prompts(&state),
            RenderedMemoryPrompts::default()
        );
    }

    #[test]
    fn seeded_system_and_user_memories_render_sorted_with_context_extras() {
        let long = "y".repeat(700);
        let state = state_with(vec![
            memory("system/rlm", "seed", &serde_json::json!({"seeded": true})),
            memory("system/rlm/api-a", "api", &serde_json::json!({})),
            memory("system/zeta", "zeta", &serde_json::json!({})),
            memory("user/prefs", "prefs", &serde_json::json!({})),
            memory("infra/x", &long, &serde_json::json!({"tags": ["context"]})),
            memory("infra/untagged", "no", &serde_json::json!({"tags": ["a"]})),
        ]);
        let cut = "y".repeat(600);
        assert_eq!(
            render_memory_prompts(&state),
            RenderedMemoryPrompts {
                system: Some(format!(
                    "seed\n\napi\n\nzeta\n\n{cut}\n(read full: infra/x)"
                )),
                append: Some("prefs".to_string()),
                system_warning: None,
                system_entries: 4,
                append_entries: 1,
            }
        );
    }

    #[test]
    fn unseeded_system_memories_warn_and_are_not_used() {
        let state = state_with(vec![memory("system/store", "s", &serde_json::json!({}))]);
        assert_eq!(
            render_memory_prompts(&state),
            RenderedMemoryPrompts {
                system: None,
                append: None,
                system_entries: 0,
                append_entries: 0,
                system_warning: Some(
                    "system/* memories exist but are not seeded (system/rlm metadata.seeded and system/rlm/api-* entries); using the built-in system prompt"
                        .to_string()
                ),
            }
        );
    }
}
