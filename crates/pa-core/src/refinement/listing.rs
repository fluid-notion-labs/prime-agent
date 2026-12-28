//! Hierarchical id listing and scoped search over harness entries: the
//! Rust twin of the kernel's `rlm.harness.ls` and `rlm.harness.search`
//! (`prime-agent-runtime/src/rlm/harness.py`).

use std::collections::BTreeMap;

use super::ranking::{harness_query_term_idf, score_harness_entry_for_query, HarnessQueryTerms};
use super::{kind_name, HarnessEntry, HarnessState, RefinementKind};

/// One level of the id hierarchy under a prefix: the entries whose id
/// has no further `/` after the prefix, plus each child prefix with the
/// count of all entries beneath it (any depth).
#[derive(Debug, Clone, PartialEq)]
pub struct HarnessListing {
    pub entries: Vec<HarnessEntry>,
    pub children: BTreeMap<String, usize>,
}

/// List one level of the id hierarchy under `prefix`, a literal id
/// prefix (a trailing `/` names a subtree level). Entries sort like the
/// kernel twin's `list`: kind name, path, title, id.
#[must_use]
pub fn ls_harness_state(state: &HarnessState, prefix: &str) -> HarnessListing {
    let mut listing = HarnessListing {
        entries: Vec::new(),
        children: BTreeMap::new(),
    };
    for entry in sorted_entries(state, None) {
        let Some(remainder) = entry.id.strip_prefix(prefix) else {
            continue;
        };
        match remainder.split_once('/') {
            Some((segment, _)) => {
                *listing
                    .children
                    .entry(format!("{prefix}{segment}/"))
                    .or_insert(0) += 1;
            }
            None => listing.entries.push(entry),
        }
    }
    listing
}

/// Filters and cap for [`search_harness_state`]. The default searches
/// every kind, unscoped, at the kernel twin's default limit of 10.
#[derive(Debug, Clone, Copy)]
pub struct HarnessSearchOptions<'a> {
    pub kind: Option<RefinementKind>,
    /// Keep only entries whose id starts with this prefix.
    pub under: Option<&'a str>,
    /// Keep only entries carrying this exact `metadata.tags` string.
    pub tag: Option<&'a str>,
    pub limit: usize,
}

impl Default for HarnessSearchOptions<'_> {
    fn default() -> Self {
        Self {
            kind: None,
            under: None,
            tag: None,
            limit: 10,
        }
    }
}

/// Rank entries against query terms within an optional scope. The
/// `under`/`tag` filters apply before the idf fold, so term rarity is
/// measured over the scoped corpus. Ties break by `updated_at` (newest
/// first), then the listing order. Mirrors the kernel twin's `search`.
#[must_use]
pub fn search_harness_state(
    state: &HarnessState,
    terms: &HarnessQueryTerms,
    options: &HarnessSearchOptions<'_>,
) -> Vec<HarnessEntry> {
    let entries: Vec<HarnessEntry> = sorted_entries(state, options.kind)
        .into_iter()
        .filter(|entry| {
            options
                .under
                .is_none_or(|under| entry.id.starts_with(under))
        })
        .filter(|entry| {
            options.tag.is_none_or(|tag| {
                entry
                    .metadata
                    .get("tags")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|tags| tags.iter().any(|value| value.as_str() == Some(tag)))
            })
        })
        .collect();
    let idf = harness_query_term_idf(&entries, terms);
    let mut ranked: Vec<(f64, HarnessEntry)> = entries
        .into_iter()
        .map(|entry| {
            (
                score_harness_entry_for_query(&entry, terms, Some(&idf)),
                entry,
            )
        })
        .filter(|(score, _)| *score > 0.0)
        .collect();
    ranked.sort_by(|(score_a, entry_a), (score_b, entry_b)| {
        score_b
            .total_cmp(score_a)
            .then_with(|| entry_b.updated_at.cmp(&entry_a.updated_at))
    });
    ranked
        .into_iter()
        .take(options.limit)
        .map(|(_, entry)| entry)
        .collect()
}

/// Entries of one kind (or all kinds), ordered like the kernel twin's
/// `list`: kind name, path, title, id.
fn sorted_entries(state: &HarnessState, kind: Option<RefinementKind>) -> Vec<HarnessEntry> {
    let mut entries: Vec<HarnessEntry> = state
        .entries
        .iter()
        .filter(|(entry_kind, _)| kind.is_none_or(|wanted| **entry_kind == wanted))
        .flat_map(|(_, by_id)| by_id.values().cloned())
        .collect();
    entries.sort_by(|a, b| {
        (kind_name(a.kind), &a.path, &a.title, &a.id).cmp(&(
            kind_name(b.kind),
            &b.path,
            &b.title,
            &b.id,
        ))
    });
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::refinement::{empty_harness_state, HarnessScope};

    fn entry(id: &str, title: &str, tags: &[&str]) -> HarnessEntry {
        let mut metadata = serde_json::Map::new();
        if !tags.is_empty() {
            metadata.insert(
                "tags".to_string(),
                serde_json::Value::Array(
                    tags.iter()
                        .map(|tag| serde_json::Value::String((*tag).to_string()))
                        .collect(),
                ),
            );
        }
        HarnessEntry {
            id: id.to_string(),
            kind: RefinementKind::Memory,
            title: title.to_string(),
            content: "needle body".to_string(),
            path: "general".to_string(),
            scope: Some(HarnessScope::Global),
            reference: serde_json::Map::new(),
            arguments: serde_json::Map::new(),
            metadata,
            source: "test".to_string(),
            created_at: String::new(),
            updated_at: String::new(),
            version: 1,
        }
    }

    #[test]
    fn ls_and_scoped_search_stay_within_the_subtree() {
        let alpha = entry("org/repo/ideas/alpha", "Needle alpha", &["idea:x"]);
        let beta = entry("org/repo/ideas/deep/beta", "Beta", &["idea:x"]);
        let gamma = entry("org/repo/ideas/gamma", "Gamma", &[]);
        let delta = entry("org/repo/syn/delta", "Delta", &["idea:x"]);
        let notes = entry("org/repo/notes", "Notes", &[]);
        let mut state = empty_harness_state();
        for item in [&alpha, &beta, &gamma, &delta, &notes] {
            state
                .entries
                .get_mut(&RefinementKind::Memory)
                .unwrap()
                .insert(item.id.clone(), item.clone());
        }

        assert_eq!(
            ls_harness_state(&state, "org/repo/ideas/"),
            HarnessListing {
                entries: vec![gamma, alpha.clone()],
                children: BTreeMap::from([("org/repo/ideas/deep/".to_string(), 1)]),
            }
        );
        assert_eq!(
            ls_harness_state(&state, "org/repo/"),
            HarnessListing {
                entries: vec![notes],
                children: BTreeMap::from([
                    ("org/repo/ideas/".to_string(), 3),
                    ("org/repo/syn/".to_string(), 1),
                ]),
            }
        );

        // delta carries the tag but sits outside the subtree; gamma sits
        // inside but carries no tag. alpha outranks beta on field coverage.
        let terms = HarnessQueryTerms::from([("needle".to_string(), 1.0)]);
        let found = search_harness_state(
            &state,
            &terms,
            &HarnessSearchOptions {
                under: Some("org/repo/ideas/"),
                tag: Some("idea:x"),
                ..Default::default()
            },
        );
        assert_eq!(found, vec![alpha, beta]);
    }
}
