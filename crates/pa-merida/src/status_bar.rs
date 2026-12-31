//! Top thin bar: connection state, current session, build name and model.

use gpui::prelude::*;
use gpui::{div, px, relative, rgb, Context, Entity, EventEmitter, Render, Role, Window};

use crate::app_state::{AppState, ConnectionStatus};
use crate::current_model::CurrentModel;

/// Palette: dark surfaces and one accent per connection state.
const BAR_BG: u32 = 0x16_16_1b;
const TEXT: u32 = 0xd8_d8_df;
const TEXT_DIM: u32 = 0x9a_9a_a5;
const GREEN: u32 = 0x3f_bf_6f;
const AMBER: u32 = 0xd9_a2_4a;
const GRAY: u32 = 0x5a_5a_65;
const RED: u32 = 0xbf_3f_3f;

/// Dot + label color for the current connection state.
fn status_color(status: &ConnectionStatus) -> u32 {
    match status {
        ConnectionStatus::Connected { .. } => GREEN,
        ConnectionStatus::Connecting => AMBER,
        ConnectionStatus::Disconnected => GRAY,
    }
}

/// Human label for the current connection state.
fn status_label(status: &ConnectionStatus) -> &'static str {
    match status {
        ConnectionStatus::Connected { .. } => "Connected",
        ConnectionStatus::Connecting => "Connecting",
        ConnectionStatus::Disconnected => "Disconnected",
    }
}

/// Emitted when the model title is clicked; the app routes it to the composer, which owns the model request seam.
pub struct ModelTitleClicked;

/// Thin top bar rendering the connection state and the socket path.
pub struct StatusBar {
    state: Entity<AppState>,
}

impl EventEmitter<ModelTitleClicked> for StatusBar {}

impl StatusBar {
    /// New bar reading the shared state entity.
    #[must_use]
    pub fn new(state: Entity<AppState>) -> Self {
        Self { state }
    }
}

impl Render for StatusBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::timing::timed("status_bar_render");
        let state = self.state.read(cx);
        let status = state.status().clone();
        let send_error = state.send_error().map(str::to_owned);
        let build_label = state.build().label();
        let busy = state.is_busy();
        let builder_down = state.builder_down();
        let model_label = state.model().map(CurrentModel::label);
        let color = status_color(&status);
        let session = match &status {
            ConnectionStatus::Connected { session } => Some(session.clone()),
            ConnectionStatus::Connecting | ConnectionStatus::Disconnected => None,
        };

        let status_text = status_label(&status);
        // Socket path hidden from the bar (S0 facets decision): the a11y label
        // keeps connection state + build (+ current session when connected).
        // Model is a separate label node.
        let bar_label = match &session {
            Some(sid) => {
                let short_id: String = sid.chars().take(8).collect();
                format!("Status: {status_text}, {build_label}, session: {short_id}")
            }
            None => format!("Status: {status_text}, {build_label}"),
        };

        // Build left side children
        let mut left_children: Vec<gpui::AnyElement> = vec![
            // Visual dot + status text
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().size(px(8.0)).rounded_full().bg(rgb(color)))
                .child(status_text)
                .into_any_element(),
            // A11y label for the connection state (accessible to story runner)
            div()
                .id("status-label")
                .role(Role::Label)
                .aria_label(status_text)
                .size(px(0.0))
                .overflow_hidden()
                .child(status_text)
                .into_any_element(),
        ];

        // Add busy/thinking indicator
        if busy {
            left_children.push(
                div()
                    .id("thinking-indicator")
                    .role(Role::Label)
                    .aria_label("Thinking")
                    .text_color(rgb(AMBER))
                    .child("Thinking")
                    .into_any_element(),
            );
        }

        if let Some(model_label) = model_label {
            left_children.push(
                div()
                    .id("model-label")
                    .role(Role::Button)
                    .aria_label(format!("Model: {model_label}"))
                    .text_color(rgb(TEXT))
                    .cursor_pointer()
                    .hover(|style| style.text_color(rgb(TEXT_DIM)))
                    .on_click(cx.listener(|_, _: &gpui::ClickEvent, _, cx| {
                        cx.emit(ModelTitleClicked);
                    }))
                    .child(model_label)
                    .into_any_element(),
            );
        }

        left_children.push(
            div()
                .id("build-label")
                .role(Role::Label)
                .aria_label(build_label.clone())
                .child(build_label)
                .into_any_element(),
        );

        // Current session: short id visible, full id in the a11y label.
        if let Some(session) = session {
            let short_id: String = session.chars().take(8).collect();
            left_children.push(
                div()
                    .id("session-label")
                    .role(Role::Label)
                    .aria_label(session.clone())
                    .child(format!("session: {short_id}"))
                    .into_any_element(),
            );
        }

        if builder_down {
            left_children.push(
                div()
                    .id("builder-down-alert")
                    .role(Role::Alert)
                    .aria_label("mbpro DOWN")
                    .text_color(rgb(RED))
                    .child("mbpro DOWN")
                    .into_any_element(),
            );
        }

        let left_side = div().flex().items_center().gap_2().children(left_children);

        // Build right side: only the send-error alert. The socket path is no
        // longer shown (facets S0 decision); it stays available via
        // AppState::socket_path for details views later.
        let right_side = match send_error {
            Some(err) => div()
                .id("send-error-alert")
                .role(Role::Alert)
                .aria_label(err.clone())
                .flex()
                .items_center()
                .gap_2()
                .text_color(rgb(RED))
                .child(err)
                .child(
                    div()
                        .id("dismiss-button")
                        .role(Role::Button)
                        .aria_label("Dismiss")
                        .px_2()
                        .cursor_pointer()
                        .hover(|style| style.text_color(rgb(TEXT)))
                        .on_click(cx.listener(|this, _: &gpui::ClickEvent, _, cx| {
                            this.state.update(cx, |state, _| state.clear_send_error());
                            cx.notify();
                        }))
                        .child("×"),
                )
                .into_any_element(),
            None => div().into_any_element(),
        };

        div()
            .id("status-bar")
            .h(px(28.0))
            .w(relative(1.0))
            .role(Role::Status)
            .aria_label(bar_label)
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(BAR_BG))
            .text_size(px(12.0))
            .text_color(rgb(TEXT_DIM))
            .child(left_side)
            .child(right_side)
    }
}
