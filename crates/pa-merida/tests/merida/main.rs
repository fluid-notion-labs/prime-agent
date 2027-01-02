//! All pa-merida integration tests in one binary: one link of the lib instead of one per file.
//! Debug-only modules carry their own `#![cfg(debug_assertions)]`. Run one with `cargo test -p pa-merida --test merida <module>::`.

mod a11y_headless;
mod demo_load_timing;
mod driven_panel;
mod facet_frame_timing;
mod facet_real_draw;
mod facet_switch_trace;
mod graph_3d_wgpu;
mod md_screenshot;
mod md_view;
mod run_capture;
mod session_tree;
mod session_view_timing;
mod startup_timing;
mod stories;
mod timing;
mod transcript_anchor;
