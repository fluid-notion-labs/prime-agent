//! Agent-driven panel: a JSON file on disk feeds the tree view.
//!
//! The agent writes plain JSON to `<merida_state_dir>/driven-panel.json`;
//! merida shows it in the landed [`TreeView`] and reloads when the file
//! changes. A background task polls the file's modification time and size,
//! so no read ever blocks a frame. ctrl-alt-j toggles the panel (provisional
//! experimental key area); esc returns to chat.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Render, SharedString,
    Window, div, px, rgb,
};
use serde_json::Value;

use crate::theme;
use crate::tree_view::TreeView;

/// The file watched inside the merida state directory.
pub const FILE_NAME: &str = "driven-panel.json";

/// How often the watched file is checked for changes.
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Emitted on esc; the app closes the panel.
pub struct CloseDrivenPanel;

/// Identity of one file version: modification time and size.
type Stamp = (SystemTime, u64);

/// What one background read of the watched file found.
enum FileRead {
    Missing,
    Failed(String),
    Contents { stamp: Stamp, text: String },
}

fn waiting_notice(path: &Path) -> SharedString {
    format!("waiting for {}", path.display()).into()
}

pub struct DrivenPanel {
    path: PathBuf,
    tree: Option<Entity<TreeView>>,
    /// Shown in place of the tree while the file is missing or unreadable.
    notice: SharedString,
    stamp: Option<Stamp>,
    focus: FocusHandle,
}

impl EventEmitter<CloseDrivenPanel> for DrivenPanel {}

impl DrivenPanel {
    /// Watch `path`, loading it now and on every change.
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let panel = Self {
            notice: waiting_notice(&path),
            path: path.clone(),
            tree: None,
            stamp: None,
            focus: cx.focus_handle(),
        };
        cx.spawn(async move |this, cx| {
            loop {
                let read_path = path.clone();
                let read = cx
                    .background_executor()
                    .spawn(async move {
                        match std::fs::metadata(&read_path) {
                            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                                FileRead::Missing
                            }
                            Err(err) => FileRead::Failed(format!("{}: {err}", read_path.display())),
                            Ok(meta) => {
                                let stamp = (
                                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                                    meta.len(),
                                );
                                match std::fs::read_to_string(&read_path) {
                                    Ok(text) => FileRead::Contents { stamp, text },
                                    Err(err) => {
                                        FileRead::Failed(format!("{}: {err}", read_path.display()))
                                    }
                                }
                            }
                        }
                    })
                    .await;
                if this.update(cx, |panel, cx| panel.apply(read, cx)).is_err() {
                    break;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        })
        .detach();
        panel
    }

    /// Tree rows currently shown (0 while the file is missing or invalid).
    pub fn row_count(&self, cx: &gpui::App) -> u64 {
        self.tree.as_ref().map_or(0, |tree| {
            u64::try_from(tree.read(cx).model().row_count()).unwrap_or(0)
        })
    }

    /// Fold one background read into the panel state.
    fn apply(&mut self, read: FileRead, cx: &mut Context<Self>) {
        match read {
            FileRead::Missing => {
                if self.stamp.is_some() || self.tree.is_some() {
                    self.tree = None;
                    self.stamp = None;
                    self.notice = waiting_notice(&self.path);
                    cx.notify();
                }
            }
            FileRead::Failed(message) => {
                self.stamp = None;
                if self.tree.is_some() || self.notice.as_ref() != message {
                    self.tree = None;
                    self.notice = message.into();
                    cx.notify();
                }
            }
            FileRead::Contents { stamp, text } => {
                if self.stamp == Some(stamp) {
                    return;
                }
                self.stamp = Some(stamp);
                match serde_json::from_str::<Value>(&text) {
                    Ok(value) => {
                        let title = self.path.file_stem().map_or_else(
                            || "driven panel".to_owned(),
                            |stem| stem.to_string_lossy().into_owned(),
                        );
                        match &self.tree {
                            Some(tree) => tree.update(cx, |tree, cx| tree.set_value(value, cx)),
                            None => self.tree = Some(cx.new(|cx| TreeView::new(&title, value, cx))),
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        self.tree = None;
                        self.notice = format!("{}: {err}", self.path.display()).into();
                        cx.notify();
                    }
                }
            }
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.modifiers.modified() {
            return;
        }
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            cx.emit(CloseDrivenPanel);
        } else if let Some(tree) = &self.tree {
            tree.update(cx, |tree, cx| {
                tree.press(key, cx);
            });
        }
        cx.stop_propagation();
    }
}

impl Focusable for DrivenPanel {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for DrivenPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .h(px(30.0))
            .px(px(12.0))
            .bg(rgb(theme::BAR))
            .border_b_1()
            .border_color(rgb(theme::BORDER))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(theme::TEXT))
                    .child("driven panel"),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme::DIM))
                    .child(self.path.display().to_string()),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(theme::DIM))
                    .child("esc to return"),
            );
        let content: gpui::AnyElement = match &self.tree {
            Some(tree) => tree.clone().into_any_element(),
            None => div()
                .id("driven-panel-notice")
                .role(Role::Status)
                .aria_label(self.notice.clone())
                .flex_1()
                .px(px(12.0))
                .py(px(8.0))
                .text_color(rgb(theme::DIM))
                .child(self.notice.clone())
                .into_any_element(),
        };
        div()
            .id("driven-panel")
            .role(Role::Group)
            .aria_label("driven panel")
            .key_context("DrivenPanel")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::BG))
            .text_color(rgb(theme::TEXT))
            .text_size(px(13.0))
            .child(header)
            .child(div().flex_1().min_h_0().child(content))
    }
}
