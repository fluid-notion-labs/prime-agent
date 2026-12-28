//! Read-only session detail: bash and Python tool calls paired with results.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionToolKind {
    Bash,
    Python,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionToolResult {
    pub text: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionToolCall {
    pub id: String,
    pub kind: SessionToolKind,
    pub command: String,
    pub result: Option<SessionToolResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDetailRequest {
    pub session_id: String,
    pub session_file: Option<String>,
    pub generation: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionDetail {
    pub session_id: String,
    pub calls: Vec<SessionToolCall>,
    pub loading: bool,
    pub error: Option<String>,
}

impl SessionDetail {
    #[must_use]
    pub fn from_pages(session_id: &str, pages: &[Vec<Value>]) -> Self {
        let mut detail = Self {
            session_id: session_id.to_owned(),
            ..Self::default()
        };
        let mut call_indexes = HashMap::new();
        for row in pages.iter().flatten() {
            let message = row.get("message").unwrap_or(row);
            if message.get("role").and_then(Value::as_str) != Some("assistant") {
                continue;
            }
            for block in message
                .get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if block.get("type").and_then(Value::as_str) != Some("toolCall") {
                    continue;
                }
                let (kind, argument_name) = match block.get("name").and_then(Value::as_str) {
                    Some("bash") => (SessionToolKind::Bash, "command"),
                    Some("python_repl") => (SessionToolKind::Python, "code"),
                    _ => continue,
                };
                let Some(id) = block.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(command) = block
                    .get("arguments")
                    .and_then(|arguments| arguments.get(argument_name))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                match call_indexes.entry(id.to_owned()) {
                    Entry::Occupied(_) => continue,
                    Entry::Vacant(entry) => {
                        entry.insert(detail.calls.len());
                    }
                }
                detail.calls.push(SessionToolCall {
                    id: id.to_owned(),
                    kind,
                    command: command.to_owned(),
                    result: None,
                });
            }
        }
        for row in pages.iter().flatten() {
            let message = row.get("message").unwrap_or(row);
            if message.get("role").and_then(Value::as_str) != Some("toolResult") {
                continue;
            }
            let Some(id) = message.get("toolCallId").and_then(Value::as_str) else {
                continue;
            };
            let Some(index) = call_indexes.get(id).copied() else {
                continue;
            };
            let text = match message.get("content") {
                Some(Value::String(text)) => text.clone(),
                Some(Value::Array(blocks)) => blocks
                    .iter()
                    .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                    .filter_map(|block| block.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join(""),
                _ => String::new(),
            };
            detail.calls[index].result = Some(SessionToolResult {
                text,
                is_error: message
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            });
        }
        detail
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call_row(id: &str, name: &str, arguments: Value) -> Value {
        json!({
            "index": 0,
            "id": format!("entry-{id}"),
            "message": {
                "role": "assistant",
                "content": [{ "type": "toolCall", "id": id, "name": name, "arguments": arguments }]
            }
        })
    }

    fn result_row(id: &str, text: &str, is_error: bool) -> Value {
        json!({
            "index": 1,
            "id": format!("result-{id}"),
            "message": {
                "role": "toolResult",
                "toolCallId": id,
                "toolName": "bash",
                "content": [{ "type": "text", "text": text }],
                "isError": is_error
            }
        })
    }

    #[test]
    fn parses_real_tool_calls_and_pairs_results_across_pages() {
        let pages = vec![
            vec![
                call_row(
                    "call-bash",
                    "bash",
                    json!({ "command": "cargo test -p pa-merida" }),
                ),
                call_row("call-python", "python_repl", json!({ "code": "print(42)" })),
                call_row("call-edit", "edit", json!({ "path": "ignored" })),
            ],
            vec![
                result_row("call-bash", "test result: ok", false),
                result_row("call-python", "42", true),
            ],
        ];

        let detail = SessionDetail::from_pages("session-1", &pages);

        assert_eq!(
            detail.calls,
            vec![
                SessionToolCall {
                    id: "call-bash".to_owned(),
                    kind: SessionToolKind::Bash,
                    command: "cargo test -p pa-merida".to_owned(),
                    result: Some(SessionToolResult {
                        text: "test result: ok".to_owned(),
                        is_error: false,
                    }),
                },
                SessionToolCall {
                    id: "call-python".to_owned(),
                    kind: SessionToolKind::Python,
                    command: "print(42)".to_owned(),
                    result: Some(SessionToolResult {
                        text: "42".to_owned(),
                        is_error: true,
                    }),
                },
            ]
        );
        assert_eq!(detail.session_id, "session-1");
    }

    #[test]
    fn keeps_calls_without_results_and_ignores_orphan_results() {
        let pages = vec![vec![
            result_row("missing-call", "orphan", false),
            call_row("pending", "bash", json!({ "command": "cargo check" })),
        ]];

        let detail = SessionDetail::from_pages("session-2", &pages);

        assert_eq!(
            detail.calls,
            vec![SessionToolCall {
                id: "pending".to_owned(),
                kind: SessionToolKind::Bash,
                command: "cargo check".to_owned(),
                result: None,
            }]
        );
    }
}
