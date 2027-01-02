//! The one registry of demos. The demo bar lists these, the demo screen builds them.
//! To add a demo: add a `DemoId`, a `DEMOS` row and a `build_*` fn; nothing else changes.

use gpui::{App, AppContext, Entity};
use serde_json::{json, Value};

use crate::chart_view::{demo_token_usage, ChartView};
#[cfg(feature = "bevy-3d")]
use crate::graph_3d_view::{demo_graph, Graph3dView};
use crate::spring_view::SpringView;
use crate::tree_view::TreeView;
use crate::treemap_view::{demo_dir_sizes, TreemapView};

/// A JSON value from `--tree <file>` (title, value), shown in place of the sample data.
pub type TreeFile = Option<(String, Value)>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DemoId {
    Text,
    Tree,
    Spring,
    Treemap,
    Chart,
    #[cfg(feature = "bevy-3d")]
    Graph3d,
    #[cfg(feature = "bevy-3d")]
    PlantGraph,
    #[cfg(feature = "symbios")]
    Symbios,
    Others,
}

/// Which bar button a demo lives under. Without `bevy-3d`, `3D` has no demos
/// and the bar shows it disabled.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text,
    TwoD,
    ThreeD,
}

pub struct DemoDef {
    pub id: DemoId,
    pub label: &'static str,
    pub kind: Kind,
    build: fn(&TreeFile, &mut App) -> DemoView,
}

pub const DEMOS: &[DemoDef] = &[
    DemoDef {
        id: DemoId::Text,
        label: "Text",
        kind: Kind::Text,
        build: build_text,
    },
    DemoDef {
        id: DemoId::Tree,
        label: "tree",
        kind: Kind::TwoD,
        build: build_tree,
    },
    DemoDef {
        id: DemoId::Spring,
        label: "spring graph",
        kind: Kind::TwoD,
        build: build_spring,
    },
    DemoDef {
        id: DemoId::Treemap,
        label: "treemap",
        kind: Kind::TwoD,
        build: build_treemap,
    },
    DemoDef {
        id: DemoId::Chart,
        label: "chart",
        kind: Kind::TwoD,
        build: build_chart,
    },
    #[cfg(feature = "bevy-3d")]
    DemoDef {
        id: DemoId::Graph3d,
        label: "graph 3d",
        kind: Kind::ThreeD,
        build: build_graph_3d,
    },
    #[cfg(feature = "bevy-3d")]
    DemoDef {
        id: DemoId::PlantGraph,
        label: "plant graph",
        kind: Kind::ThreeD,
        build: build_plant_graph,
    },
    #[cfg(feature = "symbios")]
    DemoDef {
        id: DemoId::Symbios,
        label: "symbios",
        kind: Kind::ThreeD,
        build: build_symbios,
    },
    DemoDef {
        id: DemoId::Others,
        label: "others",
        kind: Kind::TwoD,
        build: build_others,
    },
];

impl DemoId {
    #[must_use]
    pub fn def(self) -> &'static DemoDef {
        DEMOS
            .iter()
            .find(|d| d.id == self)
            .expect("every DemoId is in DEMOS")
    }

    pub fn build(self, file: &TreeFile, cx: &mut App) -> DemoView {
        (self.def().build)(file, cx)
    }

    /// Whether the demo is a `Graph3dView` with its scene picker.
    #[cfg(feature = "bevy-3d")]
    #[must_use]
    pub fn is_graph_3d_scene(self) -> bool {
        match self {
            Self::Graph3d | Self::PlantGraph => true,
            #[cfg(feature = "symbios")]
            Self::Symbios => true,
            Self::Text | Self::Tree | Self::Spring | Self::Treemap | Self::Chart | Self::Others => {
                false
            }
        }
    }
}

/// The 2D demos, in bar order.
pub fn two_d() -> impl Iterator<Item = &'static DemoDef> {
    DEMOS.iter().filter(|d| d.kind == Kind::TwoD)
}

/// The 3D demos, in bar order. Empty unless the `bevy-3d` feature is enabled.
pub fn three_d() -> impl Iterator<Item = &'static DemoDef> {
    DEMOS.iter().filter(|d| d.kind == Kind::ThreeD)
}

/// A built demo. Every demo has a text tree, the keyboard surface.
#[derive(Clone)]
pub enum DemoView {
    Tree(Entity<TreeView>),
    /// A drawn graph wrapping its text tree.
    Spring(Entity<SpringView>),
    /// A drawn treemap wrapping its text tree.
    Treemap(Entity<TreemapView>),
    /// A kit line chart wrapping its text list of points.
    Chart(Entity<ChartView>),
    /// A bevy scene with a pop-out text scene picker.
    #[cfg(feature = "bevy-3d")]
    Graph3d(Entity<Graph3dView>),
    /// The same view opened on a fixed scene: the plant graph or the symbios tree.
    #[cfg(feature = "bevy-3d")]
    PlantGraph(Entity<Graph3dView>),
}

impl DemoView {
    pub fn tree(&self, cx: &App) -> Entity<TreeView> {
        match self {
            Self::Tree(tree) => tree.clone(),
            Self::Spring(spring) => spring.read(cx).tree().clone(),
            Self::Treemap(treemap) => treemap.read(cx).tree().clone(),
            Self::Chart(chart) => chart.read(cx).tree().clone(),
            #[cfg(feature = "bevy-3d")]
            Self::Graph3d(graph) | Self::PlantGraph(graph) => graph.read(cx).tree().clone(),
        }
    }
}

fn file_or(file: &TreeFile, title: &str, sample: fn() -> Value) -> (String, Value) {
    file.clone().unwrap_or_else(|| (title.to_owned(), sample()))
}

fn build_text(file: &TreeFile, cx: &mut App) -> DemoView {
    let (title, value) = file_or(file, "Text", demo_2d);
    DemoView::Tree(cx.new(|cx| TreeView::new(&title, value, cx)))
}

fn build_tree(file: &TreeFile, cx: &mut App) -> DemoView {
    let (title, value) = file_or(file, "tree", demo_2d);
    DemoView::Tree(cx.new(|cx| TreeView::new(&title, value, cx)))
}

fn build_spring(file: &TreeFile, cx: &mut App) -> DemoView {
    let (_, value) = file_or(file, "spring graph", demo_sample);
    DemoView::Spring(cx.new(|cx| SpringView::new("spring graph", value, cx)))
}

fn build_treemap(_file: &TreeFile, cx: &mut App) -> DemoView {
    DemoView::Treemap(
        cx.new(|cx| TreemapView::new("treemap: working dir sizes", demo_dir_sizes(), cx)),
    )
}

fn build_chart(_file: &TreeFile, cx: &mut App) -> DemoView {
    DemoView::Chart(cx.new(|cx| ChartView::new("token usage per turn", demo_token_usage(), cx)))
}

#[cfg(feature = "bevy-3d")]
fn build_graph_3d(_file: &TreeFile, cx: &mut App) -> DemoView {
    DemoView::Graph3d(cx.new(|cx| Graph3dView::new(demo_graph(), cx)))
}

#[cfg(feature = "bevy-3d")]
fn build_plant_graph(_file: &TreeFile, cx: &mut App) -> DemoView {
    DemoView::PlantGraph(cx.new(Graph3dView::plant))
}

#[cfg(feature = "symbios")]
fn build_symbios(_file: &TreeFile, cx: &mut App) -> DemoView {
    DemoView::PlantGraph(cx.new(Graph3dView::symbios))
}

fn build_others(_file: &TreeFile, cx: &mut App) -> DemoView {
    DemoView::Tree(cx.new(|cx| TreeView::new("others", demo_others(), cx)))
}

/// Text and tree demos: the sample document at the root, plus the big array as
/// one more child. The sample's links are pointers from the sample's own root,
/// so the sample must sit at the tree root for them to resolve.
#[must_use]
pub fn demo_2d() -> Value {
    let mut root = demo_sample();
    if let Value::Object(m) = &mut root {
        m.insert("big-array".into(), demo_big_array());
    }
    root
}

/// Others demo: further demos (git branches/worktrees, if in a repo).
#[must_use]
pub fn demo_others() -> Value {
    let mut root = serde_json::Map::new();
    match demo_git() {
        Some(git) => root.insert("git".into(), git),
        None => root.insert("git".into(), json!("not in a git repo")),
    };
    Value::Object(root)
}
#[must_use]
pub fn demo_sample() -> Value {
    serde_json::from_str(include_str!("../fixtures/tree/sample.json")).unwrap_or(Value::Null)
}

fn demo_big_array() -> Value {
    json!({
        "10k": (0..10_000).collect::<Vec<u32>>(),
        "1M": (0..1_000_000).collect::<Vec<u32>>(),
    })
}

fn git_lines(args: &[&str]) -> Option<Vec<String>> {
    let out = std::process::Command::new("git").args(args).output().ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_owned)
            .collect()
    })
}

fn demo_git() -> Option<Value> {
    let branches = git_lines(&["branch", "--format=%(refname:short)"])?;
    let worktrees: Vec<String> = git_lines(&["worktree", "list"])?;
    Some(json!({ "branches": branches, "worktrees": worktrees }))
}
