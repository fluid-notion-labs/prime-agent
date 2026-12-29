//! Help overlay (F1): the keymap table drawn as plain rows, generated from
//! [`crate::keymap::BINDINGS`].

use gpui::prelude::*;
use gpui::{div, px, rgb, Context, Render, Role, Window};

use crate::keymap::help_rows;

const BG: u32 = 0x10_10_14;
const HEADER_BG: u32 = 0x16_16_1b;
const TEXT: u32 = 0xd8_d8_df;
const TEXT_DIM: u32 = 0x9a_9a_a5;

const NOTES: &[&str] = &[
    "Ctrl-Shift-<key> is a system command. Ctrl-Alt-<key> is provisional.",
    "The OS swaps left Ctrl and left Alt, so the pressed form differs from what the app sees.",
    "Esc or F1 closes this help and returns to chat.",
];

/// Full-screen help view.
pub struct HelpView;

impl Render for HelpView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let _timed = crate::timing::timed("help_render");
        let mut list = div()
            .id("help-keys")
            .role(Role::List)
            .aria_label("key bindings")
            .flex()
            .flex_col()
            .w_full()
            .child(
                div()
                    .flex()
                    .gap(px(16.0))
                    .px(px(12.0))
                    .py(px(5.0))
                    .text_color(rgb(TEXT_DIM))
                    .child(
                        div()
                            .w(px(180.0))
                            .debug_selector(|| "help-text-size".to_owned())
                            .child("pressed"),
                    )
                    .child(div().w(px(180.0)).child("app sees"))
                    .child(div().child("action")),
            );
        for (idx, row) in help_rows().into_iter().enumerate() {
            let aria = format!(
                "{}: {} (app sees {})",
                row.action, row.pressed, row.app_sees
            );
            list = list.child(
                div()
                    .id(format!("help-row-{idx}"))
                    .role(Role::ListItem)
                    .aria_label(aria)
                    .flex()
                    .gap(px(16.0))
                    .px(px(12.0))
                    .py(px(5.0))
                    .text_color(rgb(TEXT))
                    .child(div().w(px(180.0)).child(row.pressed))
                    .child(div().w(px(180.0)).child(row.app_sees))
                    .child(div().child(row.action)),
            );
        }
        let mut notes = div().flex().flex_col().px(px(12.0)).py(px(8.0));
        for note in NOTES {
            notes = notes.child(div().text_color(rgb(TEXT_DIM)).child(*note));
        }
        div()
            .id("help-view")
            .role(Role::Group)
            .aria_label("help")
            .text_size(crate::text_scale::TRANSCRIPT)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(rgb(HEADER_BG))
                    .text_color(rgb(TEXT))
                    .child("help — key bindings"),
            )
            .child(list)
            .child(notes)
    }
}
