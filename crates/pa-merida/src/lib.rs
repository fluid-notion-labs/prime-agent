//! pa-merida: the pa-merida desktop client's daemon-facing core.
//!
//! The window layer (`main.rs`) composes the regions from these modules;
//! everything testable lives here.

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
#[cfg(feature = "bevy-3d")]
mod load_trace;
pub mod logging;
pub mod md_view;
pub mod merida_app;
pub mod model_chooser;
pub mod model_chooser_view;
#[cfg(feature = "bevy-3d")]
mod molecule_3d;
pub mod paths;
pub mod plant_forces;
#[cfg(feature = "bevy-3d")]
mod plant_graph;
pub mod project_tree;
pub mod rolling_model;
pub mod rolling_view;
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
#[cfg(feature = "symbios")]
pub mod symbios_branches;
#[cfg(feature = "symbios")]
mod symbios_demo;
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
