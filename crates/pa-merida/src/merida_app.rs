//! Root view: switches between the chat layout and the full-screen tasklist.

use gpui::prelude::*;
use gpui::{div, px, rgb, Entity, Focusable, KeyDownEvent, Render, Window};
#[cfg(feature = "bevy-3d")]
use pa_telemetry::{
    MeridaDrivenPanelOpened, MeridaGraph3dDemoOpened, MeridaGraph3dScenePickerUsed,
    MeridaPlantGraphDemoOpened, MeridaRollingSummariesOpened, TelemetryClient,
};

#[cfg(feature = "symbios")]
use pa_telemetry::MeridaSymbiosDemoOpened;

use crate::app_state::{AppMode, AppState, MessageSink};
use crate::composer::Composer;
use crate::demo_bar::{BarEvent, DemoBar};
use crate::demo_screen::{CloseDemo, DemoScreen};
use crate::demos::{DemoId, TreeFile};
use crate::devforge_panel::DevforgePanel;
use crate::driven_panel::{CloseDrivenPanel, DrivenPanel};
use crate::facet_indicator::{strip_visible, FacetIndicator};
use crate::facet_trace;
use crate::help_view::HelpView;
use crate::keymap::{lookup, Action, KeyTier};
use crate::model_chooser_view::ModelChooserView;
use crate::paths;
use crate::rolling_view::RollingSummariesView;
use crate::session_tree::{SessionRowClicked, SessionTreeView};
use crate::settings_menu::SettingsMenu;
use crate::sidebar::SidebarView;
use crate::status_bar::{ModelTitleClicked, StatusBar};
use crate::tasks_panel::TasksPanel;
use crate::transcript_view::TranscriptView;
use crate::tree_view::{experimental_key, ExperimentalAction, TreeLeafSelected};
use crate::view_picker::ViewPicker;

/// Palette: the root surface behind all regions.
const BG: u32 = 0x10_10_14;
const TEXT: u32 = 0xd8_d8_df;
const TEXT_DIM: u32 = 0x9a_9a_a5;
/// Width of the whole left column (devforge panel + project forest),
/// matching `sidebar::SIDEBAR_WIDTH`.
const SIDEBAR_WIDTH: f32 = 240.0;

#[allow(clippy::struct_excessive_bools)] // independent open/pending UI flags, not one state machine
pub struct MeridaApp {
    state: Entity<AppState>,
    devforge: Entity<DevforgePanel>,
    sidebar: Entity<SidebarView>,
    status_bar: Entity<StatusBar>,
    transcript: Entity<TranscriptView>,
    composer: Entity<Composer>,
    settings: Entity<SettingsMenu>,
    tasks_panel: Entity<TasksPanel>,
    view_picker: Entity<ViewPicker>,
    model_chooser: Entity<ModelChooserView>,
    session_tree: Entity<SessionTreeView>,
    rolling: Entity<RollingSummariesView>,
    help: Entity<HelpView>,
    facet_indicator: Entity<FacetIndicator>,
    /// Built on first ctrl-alt-d, or by `--tree <file>`.
    demo: Option<Entity<DemoScreen>>,
    /// Focus rule: while true the demo screen owns focus and the composer is not rendered.
    demo_open: bool,
    demo_bar: Entity<DemoBar>,
    /// Built on first ctrl-alt-j; watches the driven-panel JSON file.
    driven_panel: Option<Entity<DrivenPanel>>,
    /// Focus rule: while true the driven panel owns focus and the composer is not rendered.
    driven_panel_open: bool,
    #[cfg(feature = "bevy-3d")]
    telemetry: Option<TelemetryClient>,
    #[cfg(feature = "bevy-3d")]
    pending_demo_open: Option<DemoId>,
    #[cfg(feature = "bevy-3d")]
    pending_driven_panel_open: bool,
    #[cfg(feature = "bevy-3d")]
    scene_picker_observed: bool,
    #[cfg(feature = "bevy-3d")]
    rolling_open_tracked: bool,
}

impl Render for MeridaApp {
    // One match arm per view mode, each building its own layout tree;
    // splitting would scatter the layout across many small helpers.
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let _trace = facet_trace::phase("app_render");
        crate::frame_stats::root_render();
        let _timed = crate::timing::timed("app_render_timed");
        crate::timing::rendered_after_notify();
        let open = self.demo.as_ref().map(|d| d.read(cx).open());
        let demo_open = self.demo_open;
        self.demo_bar
            .update(cx, |bar, cx| bar.sync(demo_open, open, cx));
        let mode = self.state.read(cx).mode();
        facet_trace::frame_render(mode);
        if facet_trace::rendered(mode) {
            facet_trace::mark("first_render");
            window.on_next_frame(|_, _| facet_trace::finish());
        }
        if facet_trace::frames_enabled() {
            window.on_next_frame(|_, _| facet_trace::frame_end());
        }
        let loading_hint = self.state.read(cx).loading_hint();

        let body = match (self.demo_open, self.demo.clone()) {
            (true, Some(tree)) => div().size_full().child(tree),
            _ if self.driven_panel_open => div()
                .size_full()
                .child(self.driven_panel.clone().expect("panel built before open")),
            _ => match mode {
                AppMode::Chat | AppMode::ViewPicker | AppMode::ModelChooser => {
                    let picker_open = mode == AppMode::ViewPicker;
                    let chooser_open = mode == AppMode::ModelChooser;
                    let mut right_col = div()
                        .relative()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(self.transcript.clone())
                        .child(self.composer.clone());

                    // Loading hint: shown while the daemon attaches.
                    if let Some(hint) = loading_hint {
                        right_col = right_col.child(
                            div()
                                .px(px(12.0))
                                .py(px(4.0))
                                .text_color(rgb(TEXT_DIM))
                                .child(hint),
                        );
                    }

                    // View-picker overlay: floats on top when ctrl-p is active.
                    if picker_open {
                        right_col = right_col.child(self.view_picker.clone());
                    }
                    if chooser_open {
                        right_col = right_col.child(self.model_chooser.clone());
                    }

                    div()
                        .size_full()
                        .flex()
                        .bg(rgb(BG))
                        .text_color(rgb(TEXT))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .w(px(SIDEBAR_WIDTH))
                                .child(self.devforge.clone())
                                .child(div().flex_1().min_h_0().child(self.sidebar.clone())),
                        )
                        .child(right_col)
                }
                AppMode::Tasklist => {
                    // Sync the tasks panel with current tasks on each render.
                    let tasks = self.state.read(cx).tasks().to_vec();
                    self.tasks_panel.update(cx, |panel, _| {
                        panel.update_tasks(tasks);
                    });
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .bg(rgb(BG))
                        .text_color(rgb(TEXT))
                        // Header bar: title + esc hint
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(16.0))
                                .px(px(16.0))
                                .py(px(8.0))
                                .bg(rgb(0x16_16_1b))
                                .child(div().text_color(rgb(TEXT)).child("tasks"))
                                .child(
                                    div()
                                        .text_color(rgb(TEXT_DIM))
                                        .child("esc or ctrl-t to return"),
                                ),
                        )
                        .child(div().flex_1().min_h_0().child(self.tasks_panel.clone()))
                        // The composer owns the key handler (ctrl-t, esc) and focus.
                        // Keep it in the tree, zero-sized, so keys still reach it.
                        .child(
                            div()
                                .size_0()
                                .overflow_hidden()
                                .child(self.composer.clone()),
                        )
                }
                AppMode::SessionTree => {
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .bg(rgb(BG))
                        .text_color(rgb(TEXT))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(16.0))
                                .px(px(16.0))
                                .py(px(8.0))
                                .bg(rgb(0x16_16_1b))
                                .child(div().text_color(rgb(TEXT)).child("session tree"))
                                .child(
                                    div()
                                        .text_color(rgb(TEXT_DIM))
                                        .child("esc or ctrl-shift-S to return"),
                                ),
                        )
                        .child(div().flex_1().min_h_0().child(self.session_tree.clone()))
                        // Composer stays in the tree (zero-sized) so keys reach it.
                        .child(
                            div()
                                .size_0()
                                .overflow_hidden()
                                .child(self.composer.clone()),
                        )
                }
                AppMode::Rolling => {
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .bg(rgb(BG))
                        .text_color(rgb(TEXT))
                        .child(div().flex_1().min_h_0().child(self.rolling.clone()))
                        // Composer stays in the tree (zero-sized) so keys reach it.
                        .child(
                            div()
                                .size_0()
                                .overflow_hidden()
                                .child(self.composer.clone()),
                        )
                }
                AppMode::Help => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(rgb(BG))
                    .text_color(rgb(TEXT))
                    .child(div().flex_1().min_h_0().child(self.help.clone()))
                    .child(
                        div()
                            .size_0()
                            .overflow_hidden()
                            .child(self.composer.clone()),
                    ),
            },
        };
        div()
            .size_full()
            .capture_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let _timed = crate::timing::timed("key_down");
                let m = &ev.keystroke.modifiers;
                let inner = lookup(m.control, m.alt, m.shift, &ev.keystroke.key)
                    .filter(|b| b.tier == KeyTier::InnerCircle);
                if let Some(binding) = inner {
                    if matches!(
                        binding.action,
                        Action::ToggleSessionTree
                            | Action::PrevFacet
                            | Action::NextFacet
                            | Action::ExitMode
                    ) {
                        facet_trace::begin(this.state.read(cx).mode());
                    }
                    this.composer.update(cx, |composer, cx| {
                        composer.run_inner_circle(binding.action, cx);
                    });
                    cx.stop_propagation();
                    return;
                }
                match experimental_key(&ev.keystroke) {
                    Some(ExperimentalAction::ToggleTree) => {
                        this.toggle_demo(window, cx);
                        cx.stop_propagation();
                    }
                    Some(ExperimentalAction::ToggleDrivenPanel) => {
                        this.toggle_driven_panel(window, cx);
                        cx.stop_propagation();
                    }
                    None => {}
                }
            }))
            .flex()
            .flex_col()
            .when(self.demo_open, |d| d.child(self.demo_bar.clone()))
            // Status bar and facet strip span the full width above every mode,
            // so modals and full-screen facets start below them.
            .when(!self.demo_open, |d| {
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .child(self.status_bar.clone())
                        .child(self.settings.clone()),
                )
                .when(strip_visible(mode), |d| {
                    d.child(self.facet_indicator.clone())
                })
            })
            .child(div().flex_1().min_h_0().child(body))
    }
}

impl MeridaApp {
    /// `--tree <file>`: open the demo screen with `value` shown in place of the sample data.
    pub fn load_tree(
        &mut self,
        title: &str,
        value: serde_json::Value,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.demo = Some(self.new_demo(Some((title.to_owned(), value)), window, cx));
        self.set_demo_open(true, window, cx);
    }

    pub fn demo(&self) -> Option<&Entity<DemoScreen>> {
        self.demo.as_ref()
    }

    pub fn demo_open(&self) -> bool {
        self.demo_open
    }

    /// Install the background-built client and release one open that arrived first.
    #[cfg(feature = "bevy-3d")]
    pub fn set_telemetry(&mut self, client: TelemetryClient, cx: &gpui::App) {
        self.telemetry = Some(client);
        if let Some(pending) = self.pending_demo_open.take() {
            let still_open = self.demo_open
                && self
                    .demo
                    .as_ref()
                    .is_some_and(|demo| demo.read(cx).open() == pending);
            if still_open {
                self.track_demo_opened(pending, cx);
            }
        }
        if self.pending_driven_panel_open {
            self.pending_driven_panel_open = false;
            if self.driven_panel_open {
                self.track_driven_panel_opened(cx);
            }
        }
    }

    #[cfg(feature = "bevy-3d")]
    fn track_demo_opened(&mut self, id: DemoId, cx: &gpui::App) {
        if !id.is_graph_3d_scene() {
            return;
        }
        let Some(client) = self.telemetry.clone() else {
            self.pending_demo_open = Some(id);
            return;
        };
        let Some(node_count) = self
            .demo
            .as_ref()
            .and_then(|demo| demo.read(cx).graph_3d_node_count(cx))
        else {
            return;
        };
        let Ok(node_count) = u64::try_from(node_count) else {
            return;
        };
        #[cfg(feature = "symbios")]
        if id == DemoId::Symbios {
            MeridaSymbiosDemoOpened { node_count }.track(&client);
            return;
        }
        if id == DemoId::PlantGraph {
            MeridaPlantGraphDemoOpened { node_count }.track(&client);
        } else {
            MeridaGraph3dDemoOpened { node_count }.track(&client);
        }
    }

    fn new_demo(
        &mut self,
        file: TreeFile,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Entity<DemoScreen> {
        #[cfg(feature = "bevy-3d")]
        {
            self.scene_picker_observed = false;
        }
        let demo = cx.new(|cx| DemoScreen::new(file, cx));
        cx.subscribe_in(&demo, window, |this, _, _: &CloseDemo, window, cx| {
            this.set_demo_open(false, window, cx);
        })
        .detach();
        demo
    }

    /// Show `id` in the demo screen, creating the demo entity when needed.
    ///
    /// # Panics
    /// Panics if the demo entity is absent right after the creation branch
    /// above ran; the `expect` documents that invariant.
    pub fn show_demo(&mut self, id: DemoId, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.demo.is_none() {
            self.demo = Some(self.new_demo(None, window, cx));
        }
        if let Some(demo) = &self.demo {
            demo.update(cx, |d, cx| d.show(id, cx));
        }
        self.set_demo_open(true, window, cx);
        #[cfg(feature = "bevy-3d")]
        if id.is_graph_3d_scene() && !self.scene_picker_observed {
            let picker = self
                .demo
                .as_ref()
                .expect("demo created above")
                .read(cx)
                .active_tree(cx);
            cx.subscribe(&picker, |this, _, event: &TreeLeafSelected, _| {
                let scene_kind = if event.path == "/graph/graph 3d" {
                    "graph"
                } else {
                    "molecule"
                };
                if let Some(client) = &this.telemetry {
                    MeridaGraph3dScenePickerUsed { scene_kind }.track(client);
                }
            })
            .detach();
            self.scene_picker_observed = true;
        }
        #[cfg(feature = "bevy-3d")]
        self.track_demo_opened(id, cx);
    }

    fn toggle_demo(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.demo.is_none() {
            self.demo = Some(self.new_demo(None, window, cx));
        }
        let open = !self.demo_open;
        self.set_demo_open(open, window, cx);
        #[cfg(feature = "bevy-3d")]
        if open && self.demo.is_some() {
            let id = self
                .demo
                .as_ref()
                .expect("demo checked above")
                .read(cx)
                .open();
            self.track_demo_opened(id, cx);
        }
    }

    /// The only place focus moves for the demo screen: mode decides the owner.
    fn set_demo_open(&mut self, open: bool, window: &mut Window, cx: &mut gpui::Context<Self>) {
        self.demo_open = open && self.demo.is_some();
        if self.demo_open {
            self.driven_panel_open = false;
        }
        let target = match (&self.demo, self.demo_open) {
            (Some(demo), true) => demo.focus_handle(cx),
            _ => self.composer.focus_handle(cx),
        };
        window.focus(&target, cx);
        cx.notify();
    }

    /// ctrl-alt-j: build the driven panel on first use, then toggle it.
    fn toggle_driven_panel(&mut self, window: &mut Window, cx: &mut gpui::Context<Self>) {
        if self.driven_panel.is_none() {
            let dir = match paths::merida_state_dir() {
                Ok(dir) => dir,
                Err(err) => {
                    tracing::warn!("driven panel: {err:#}");
                    return;
                }
            };
            let panel = cx.new(|cx| DrivenPanel::new(dir.join(crate::driven_panel::FILE_NAME), cx));
            cx.subscribe_in(
                &panel,
                window,
                |this, _, _: &CloseDrivenPanel, window, cx| {
                    this.set_driven_panel_open(false, window, cx);
                },
            )
            .detach();
            self.driven_panel = Some(panel);
        }
        let open = !self.driven_panel_open;
        self.set_driven_panel_open(open, window, cx);
    }

    /// The only place focus moves for the driven panel: open owns focus,
    /// close returns it to the composer. The demo screen and the panel are
    /// one overlay slot, so opening the panel closes the demo.
    fn set_driven_panel_open(
        &mut self,
        open: bool,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) {
        self.driven_panel_open = open && self.driven_panel.is_some();
        if self.driven_panel_open {
            self.demo_open = false;
            #[cfg(feature = "bevy-3d")]
            self.track_driven_panel_opened(cx);
        }
        let target = match (&self.driven_panel, self.driven_panel_open) {
            (Some(panel), true) => panel.focus_handle(cx),
            _ => self.composer.focus_handle(cx),
        };
        window.focus(&target, cx);
        cx.notify();
    }

    /// Count the facet as adopted once its first report is on screen.
    #[cfg(feature = "bevy-3d")]
    fn track_rolling_opened(&mut self, cx: &gpui::App) {
        let state = self.state.read(cx);
        if state.mode() != AppMode::Rolling {
            self.rolling_open_tracked = false;
            return;
        }
        let Some((chunk_count, row_count)) = state.rolling().counts() else {
            return;
        };
        let Some(client) = self.telemetry.clone() else {
            return;
        };
        if !self.rolling_open_tracked {
            self.rolling_open_tracked = true;
            MeridaRollingSummariesOpened {
                chunk_count,
                row_count,
            }
            .track(&client);
        }
    }

    #[cfg(feature = "bevy-3d")]
    fn track_driven_panel_opened(&mut self, cx: &gpui::App) {
        let Some(client) = self.telemetry.clone() else {
            self.pending_driven_panel_open = true;
            return;
        };
        let row_count = self
            .driven_panel
            .as_ref()
            .map_or(0, |panel| panel.read(cx).row_count(cx));
        MeridaDrivenPanelOpened { row_count }.track(&client);
    }

    /// Build the regions around the shared `state`, sending composer input
    /// through `sink`, and focus the composer.
    pub fn new(
        state: Entity<AppState>,
        devforge: Entity<DevforgePanel>,
        sidebar: Entity<SidebarView>,
        sink: Box<dyn MessageSink>,
        window: &mut Window,
        cx: &mut gpui::Context<Self>,
    ) -> Self {
        let status_bar = cx.new(|_| StatusBar::new(state.clone()));
        let transcript = cx.new(|_| TranscriptView::new(state.clone()));
        let settings = cx.new(SettingsMenu::new);
        let composer = cx.new(|cx| Composer::new(state.clone(), sink, settings.clone(), cx));
        // Wire return focus after both entities exist.
        let composer_focus = composer.focus_handle(cx);
        settings.update(cx, |s, _| s.set_return_focus(composer_focus));
        let tasks_panel = cx.new(|_| TasksPanel::new());
        let view_picker = cx.new(|_| ViewPicker::new(state.clone()));
        cx.subscribe(&status_bar, |this, _, _: &ModelTitleClicked, cx| {
            this.composer.update(cx, Composer::toggle_model_chooser);
        })
        .detach();
        let model_chooser = cx.new(|_| ModelChooserView::new(state.clone()));
        let session_tree = cx.new(|_| SessionTreeView::new(state.clone()));
        cx.subscribe(&session_tree, |this, _, event: &SessionRowClicked, cx| {
            this.composer
                .update(cx, |composer, _| composer.open_session(&event.session_id));
        })
        .detach();
        let rolling = cx.new(|_| RollingSummariesView::new(state.clone()));
        #[cfg(feature = "bevy-3d")]
        cx.observe(&state, |this, _, cx| this.track_rolling_opened(cx))
            .detach();
        let help = cx.new(|_| HelpView);
        let facet_indicator = cx.new(|_| FacetIndicator::new(state.clone()));
        window.focus(&composer.focus_handle(cx), cx);
        let demo_bar = cx.new(DemoBar::new);
        cx.subscribe_in(
            &demo_bar,
            window,
            |this, _, event: &BarEvent, window, cx| match event {
                BarEvent::Show(id) => this.show_demo(*id, window, cx),
                BarEvent::Hide => this.set_demo_open(false, window, cx),
                BarEvent::Leave => {
                    let open = this.demo_open;
                    this.set_demo_open(open, window, cx);
                }
            },
        )
        .detach();
        // gpui hides the mouse pointer on typing and does not always bring it back.
        cx.set_cursor_hide_mode(gpui::CursorHideMode::Never);
        Self {
            state,
            devforge,
            sidebar,
            status_bar,
            transcript,
            composer,
            settings,
            tasks_panel,
            view_picker,
            model_chooser,
            session_tree,
            rolling,
            help,
            facet_indicator,
            demo: None,
            demo_open: false,
            demo_bar,
            driven_panel: None,
            driven_panel_open: false,
            #[cfg(feature = "bevy-3d")]
            telemetry: None,
            #[cfg(feature = "bevy-3d")]
            pending_demo_open: None,
            #[cfg(feature = "bevy-3d")]
            pending_driven_panel_open: false,
            #[cfg(feature = "bevy-3d")]
            scene_picker_observed: false,
            #[cfg(feature = "bevy-3d")]
            rolling_open_tracked: false,
        }
    }
}
