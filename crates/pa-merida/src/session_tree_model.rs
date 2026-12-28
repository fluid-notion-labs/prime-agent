//! Owned session-tree model built from daemon `list(all = true)` rows.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionNodeKind {
    Session,
    Subtask,
    Bash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionNodeStatus {
    Running,
    Completed,
    Error,
}

/// The session a row belongs to. This is distinct from the row's node id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    pub active_session_id: String,
    pub session_file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionNode {
    pub id: String,
    pub label: String,
    pub kind: SessionNodeKind,
    pub status: SessionNodeStatus,
    pub parent_id: Option<String>,
    pub session: Option<SessionRef>,
}

#[derive(Debug, Clone, Copy)]
pub struct FlatRow<'a> {
    pub node: &'a SessionNode,
    pub session: Option<&'a SessionRef>,
    pub depth: usize,
}

/// A tree refresh and the detail generation that was current when it began.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionListRequest {
    pub generation: u64,
    pub detail_generation: u64,
}

#[derive(Debug, Clone, Default)]
pub struct SessionTreeModel {
    nodes: Vec<SessionNode>,
    expanded: Vec<String>,
    selected: usize,
}

impl SessionTreeModel {
    /// The original S0 data remains the offline fallback until daemon rows arrive.
    #[must_use]
    pub fn mock() -> Self {
        let session = |id: &str| {
            Some(SessionRef {
                active_session_id: id.to_owned(),
                session_file: None,
            })
        };
        let node = |id: &str,
                    label: &str,
                    kind: SessionNodeKind,
                    status: SessionNodeStatus,
                    parent_id: Option<&str>,
                    owner: Option<&str>| SessionNode {
            id: id.to_owned(),
            label: label.to_owned(),
            kind,
            status,
            parent_id: parent_id.map(str::to_owned),
            session: owner.and_then(session),
        };
        Self {
            nodes: vec![
                node(
                    "sess-main",
                    "main session",
                    SessionNodeKind::Session,
                    SessionNodeStatus::Running,
                    None,
                    Some("sess-main"),
                ),
                node(
                    "task-research",
                    "research worker",
                    SessionNodeKind::Subtask,
                    SessionNodeStatus::Running,
                    Some("sess-main"),
                    Some("task-research"),
                ),
                node(
                    "bash-test",
                    "cargo test",
                    SessionNodeKind::Bash,
                    SessionNodeStatus::Running,
                    Some("task-research"),
                    None,
                ),
                node(
                    "task-build",
                    "build worker",
                    SessionNodeKind::Subtask,
                    SessionNodeStatus::Completed,
                    Some("sess-main"),
                    Some("task-build"),
                ),
                node(
                    "sess-scratch",
                    "scratch session",
                    SessionNodeKind::Session,
                    SessionNodeStatus::Completed,
                    None,
                    Some("sess-scratch"),
                ),
                node(
                    "task-explore",
                    "explorer",
                    SessionNodeKind::Subtask,
                    SessionNodeStatus::Running,
                    Some("sess-scratch"),
                    Some("task-explore"),
                ),
            ],
            expanded: vec!["sess-main".to_owned(), "sess-scratch".to_owned()],
            selected: 0,
        }
    }

    /// Build the tree from the daemon's session summaries. Missing parents are
    /// promoted to roots so one malformed row cannot hide the rest.
    #[must_use]
    pub fn from_list_reply(data: &Value) -> Self {
        let mut nodes = Vec::new();
        let mut parent_paths = Vec::new();
        for row in data
            .get("sessions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(id) = row
                .get("activeSessionId")
                .or_else(|| row.get("sessionId"))
                .or_else(|| row.get("id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let id = id.to_owned();
            let parent_id = row
                .get("parentActiveSessionId")
                .or_else(|| row.get("parentSessionId"))
                .and_then(Value::as_str)
                .filter(|parent| !parent.is_empty() && *parent != id)
                .map(str::to_owned);
            parent_paths.push(
                row.get("parentSessionPath")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
            let label = row
                .get("sessionName")
                .or_else(|| row.get("firstMessage"))
                .or_else(|| row.get("cwd"))
                .and_then(Value::as_str)
                .filter(|label| !label.is_empty())
                .unwrap_or(&id)
                .to_owned();
            let lifecycle = row
                .get("lifecycle")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let activity = row
                .get("activity")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let streaming = row
                .get("isStreaming")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let status = if lifecycle == "crash" || activity == "error" {
                SessionNodeStatus::Error
            } else if streaming || matches!(activity, "running" | "busy") {
                SessionNodeStatus::Running
            } else {
                SessionNodeStatus::Completed
            };
            let kind = if parent_id.is_some()
                || row.get("runtimeKind").and_then(Value::as_str) == Some("subagent")
            {
                SessionNodeKind::Subtask
            } else {
                SessionNodeKind::Session
            };
            nodes.push(SessionNode {
                session: Some(SessionRef {
                    active_session_id: id.clone(),
                    session_file: row
                        .get("sessionFile")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                }),
                id,
                label,
                kind,
                status,
                parent_id,
            });
        }

        let ids: HashSet<String> = nodes.iter().map(|node| node.id.clone()).collect();
        let mut path_to_id = HashMap::new();
        for node in &nodes {
            path_to_id.insert(node.id.clone(), node.id.clone());
            if let Some(path) = node
                .session
                .as_ref()
                .and_then(|session| session.session_file.clone())
            {
                path_to_id.insert(path, node.id.clone());
            }
        }
        for (node, parent_path) in nodes.iter_mut().zip(parent_paths) {
            if node
                .parent_id
                .as_ref()
                .is_some_and(|parent| !ids.contains(parent))
            {
                node.parent_id = None;
            }
            if node.parent_id.is_none() {
                node.parent_id = parent_path.and_then(|path| path_to_id.get(&path).cloned());
            }
            if node.parent_id.as_ref() == Some(&node.id) {
                node.parent_id = None;
            }
            if node.parent_id.is_some() {
                node.kind = SessionNodeKind::Subtask;
            }
        }
        let expanded = nodes
            .iter()
            .filter(|node| node.parent_id.is_none())
            .map(|node| node.id.clone())
            .collect();
        Self {
            nodes,
            expanded,
            selected: 0,
        }
    }

    /// Flatten visible rows in tree order.
    #[must_use]
    pub fn rows(&self) -> Vec<FlatRow<'_>> {
        // Index children and expanded ids once so the walk is O(nodes), not
        // O(nodes x expanded) from rescanning every node for each parent.
        let expanded: HashSet<&str> = self.expanded.iter().map(String::as_str).collect();
        let mut children: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, node) in self.nodes.iter().enumerate() {
            if let Some(parent_id) = node.parent_id.as_deref() {
                children.entry(parent_id).or_default().push(index);
            }
        }
        let mut rows = Vec::new();
        let mut visited = HashSet::new();
        let mut stack: Vec<(usize, usize, Option<&SessionRef>)> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.parent_id.is_none())
            .map(|(index, _)| (index, 0, None))
            .rev()
            .collect();
        while let Some((index, depth, inherited_session)) = stack.pop() {
            let node = &self.nodes[index];
            if !visited.insert(node.id.as_str()) {
                continue;
            }
            let session = node.session.as_ref().or(inherited_session);
            rows.push(FlatRow {
                node,
                session,
                depth,
            });
            if expanded.contains(node.id.as_str()) {
                for &child_index in children.get(node.id.as_str()).into_iter().flatten().rev() {
                    stack.push((child_index, depth + 1, session));
                }
            }
        }
        rows
    }

    #[must_use]
    pub fn selected(&self) -> usize {
        self.selected
    }

    #[must_use]
    pub fn selected_id(&self) -> Option<&str> {
        self.rows()
            .get(self.selected)
            .map(|row| row.node.id.as_str())
    }

    #[must_use]
    pub fn selected_session(&self) -> Option<&SessionRef> {
        self.rows().get(self.selected).and_then(|row| row.session)
    }

    #[must_use]
    pub fn first_session(&self) -> Option<SessionRef> {
        self.nodes
            .iter()
            .find(|node| node.parent_id.is_none())
            .and_then(|node| node.session.clone())
    }

    pub fn move_down(&mut self) {
        let len = self.rows().len();
        if len > 0 {
            self.selected = (self.selected + 1).min(len - 1);
        }
    }

    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn expand(&mut self) {
        let Some(id) = self.selected_id().map(str::to_owned) else {
            return;
        };
        let has_children = self
            .nodes
            .iter()
            .any(|node| node.parent_id.as_deref() == Some(id.as_str()));
        if has_children && !self.expanded.iter().any(|expanded| expanded == &id) {
            self.expanded.push(id);
        }
    }

    pub fn collapse(&mut self) {
        let Some(id) = self.selected_id().map(str::to_owned) else {
            return;
        };
        if let Some(position) = self.expanded.iter().position(|expanded| expanded == &id) {
            self.expanded.remove(position);
        }
    }

    pub fn restore_selection(&mut self, id: Option<&str>) {
        self.selected = id
            .and_then(|id| {
                self.rows().iter().position(|row| {
                    row.node.id == id
                        || row
                            .session
                            .is_some_and(|session| session.active_session_id == id)
                })
            })
            .unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mock_navigation_keeps_the_original_tree_shape() {
        let mut model = SessionTreeModel::mock();
        assert_eq!(model.rows().len(), 5);
        model.move_down();
        assert_eq!(model.selected_id(), Some("task-research"));
        model.expand();
        assert_eq!(model.rows().len(), 6);
        model.collapse();
        assert_eq!(model.rows().len(), 5);
    }

    #[test]
    fn tool_rows_keep_their_owning_session_separate_from_the_node_id() {
        let mut model = SessionTreeModel::mock();
        model.move_down();
        model.expand();
        model.move_down();
        let rows = model.rows();
        let row = rows.get(model.selected()).expect("bash row");
        assert_eq!(row.node.id, "bash-test");
        assert_eq!(
            row.session
                .map(|session| session.active_session_id.as_str()),
            Some("task-research")
        );
    }

    #[test]
    fn daemon_rows_build_an_owned_hierarchy_with_session_files() {
        let data = json!({ "sessions": [
            {
                "activeSessionId": "parent",
                "sessionName": "parent session",
                "sessionFile": "/sessions/parent.jsonl",
                "activity": "running"
            },
            {
                "activeSessionId": "child",
                "sessionName": "child worker",
                "sessionFile": "/sessions/child.jsonl",
                "parentActiveSessionId": "parent",
                "runtimeKind": "subagent"
            },
            {
                "activeSessionId": "orphan",
                "sessionName": "saved session",
                "parentActiveSessionId": "missing"
            }
        ] });

        let model = SessionTreeModel::from_list_reply(&data);
        let rows = model.rows();

        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].node.id, "parent");
        assert_eq!(rows[0].node.status, SessionNodeStatus::Running);
        assert_eq!(rows[1].node.id, "child");
        assert_eq!(rows[1].depth, 1);
        assert_eq!(rows[1].node.kind, SessionNodeKind::Subtask);
        assert_eq!(
            rows[1]
                .session
                .and_then(|session| session.session_file.as_deref()),
            Some("/sessions/child.jsonl")
        );
        assert_eq!(rows[2].node.id, "orphan");
        assert_eq!(rows[2].depth, 0);
    }
}
