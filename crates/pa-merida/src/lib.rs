//! pa-merida: the pa-merida desktop client's daemon-facing core.
//!
//! The window layer (`main.rs`) composes the regions from these modules;
//! everything testable lives here.

// Pixel, layout and colour math converts between integer and float coordinates; the values are
// bounded by window and texture sizes, so the checked conversions would only add noise.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
// View render and layout bodies are flat sequences of element builders; splitting them adds
// indirection without changing the flow.
#![allow(clippy::too_many_lines)]
// The crate is an application, not a library API: its fallible helpers and panics are
// documented at the call sites that handle them.
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// gpui view and renderer trait methods fix these signatures (`self`, by-value handles, `Result`).
#![allow(
    clippy::needless_pass_by_value,
    clippy::unused_self,
    clippy::unnecessary_wraps,
    clippy::trivially_copy_pass_by_ref
)]
// Geometry code names coordinate pairs after their axes (`dx`/`dy`, `x0`/`x1`) and tuple
// shapes mirror the layout data.
#![allow(
    clippy::similar_names,
    clippy::many_single_char_names,
    clippy::type_complexity
)]
// `TaskItem::from_str` returns an `Option`, so it is not the `FromStr` trait method.
#![allow(clippy::should_implement_trait)]
// The two string builders format a handful of short rows once per frame at most.
#![allow(clippy::format_collect)]

pub mod app_state;
#[cfg(feature = "bevy-3d")]
mod bevy_3d;
pub mod build_info;
pub mod chart_view;
pub mod composer;
pub mod current_model;
pub mod daemon_client;
pub mod demo_bar;
pub mod demo_screen;
pub mod demos;
#[cfg(any(debug_assertions, feature = "dev-relay"))]
pub mod dev_relay;
pub mod devforge;
pub mod devforge_panel;
#[allow(dead_code)]
mod diagram;
pub mod driven_panel;
pub mod editing;
pub mod facet_indicator;
pub mod facet_trace;
pub mod frame_stats;
pub mod graph_3d;
#[cfg(feature = "bevy-3d")]
pub mod graph_3d_view;
pub mod help_view;
pub mod keymap;
pub mod logging;
pub mod md_view;
pub mod merida_app;
pub mod model_chooser;
pub mod model_chooser_view;
#[cfg(feature = "bevy-3d")]
mod molecule_3d;
pub mod paths;
pub mod project_tree;
pub mod session_tree;
pub mod session_tree_model;
pub mod settings_menu;
pub mod sidebar;
pub mod spring_graph;
pub mod spring_layout;
pub mod spring_layout_3d;
pub mod spring_view;
pub mod stall_watch;
pub mod status_bar;
pub mod synopsis_view;
pub mod task_item;
pub mod tasks_panel;
mod text_scale;
pub mod theme;
pub mod timing;
pub mod transcript;
pub mod transcript_view;
pub mod tree_model;
pub mod tree_view;
pub mod treemap;
pub mod treemap_view;
pub mod view_picker;
// Seam for the diagram and 3D views; consumers land in later branches.
#[allow(dead_code)]
mod view_surface;
pub mod wiring;

pub use daemon_client::{DaemonClient, DaemonEvent};
