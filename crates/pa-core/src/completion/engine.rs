use super::sources::{AnySource, LOAD_LIMIT};
use pa_complete::{Candidate, Index, Source};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

/// A snapshot older than this is refreshed in the background after the answer is sent.
const STALE_AFTER: Duration = Duration::from_secs(2);

/// What to complete.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Branch,
    Memory,
    Command,
    /// Branches and memory ids together.
    Label,
}

impl Kind {
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "branch" => Some(Self::Branch),
            "memory" => Some(Self::Memory),
            "command" => Some(Self::Command),
            "label" => Some(Self::Label),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Branch => "branch",
            Self::Memory => "memory",
            Self::Command => "command",
            Self::Label => "label",
        }
    }
}

/// What the host supplies: where memories live and the command names to offer.
#[derive(Clone, Debug)]
pub struct Host {
    pub agent_dir: PathBuf,
    pub commands: Vec<Candidate>,
    /// The executable started as `<exe> complete serve` when no loop answers; `None` never starts one.
    pub loop_exe: Option<PathBuf>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Atom {
    Branches(PathBuf),
    Memories,
    Commands,
}

struct Slot {
    index: Arc<Index>,
    refreshed_at: Option<Instant>,
}

/// Answers completion requests from per-source snapshots.
pub struct Engine {
    host: Host,
    slots: Mutex<HashMap<Atom, Slot>>,
}

impl Engine {
    #[must_use]
    pub fn new(host: Host) -> Arc<Self> {
        Arc::new(Self {
            host,
            slots: Mutex::new(HashMap::new()),
        })
    }

    /// A first request waits at most [`LOAD_LIMIT`] per source; later requests read the snapshot and refresh it behind the answer.
    pub async fn complete(
        self: &Arc<Self>,
        kind: Kind,
        prefix: &str,
        cwd: &Path,
    ) -> Vec<Candidate> {
        let atoms = match kind {
            Kind::Branch => vec![Atom::Branches(cwd.to_path_buf())],
            Kind::Memory => vec![Atom::Memories],
            Kind::Command => vec![Atom::Commands],
            Kind::Label => vec![Atom::Branches(cwd.to_path_buf()), Atom::Memories],
        };
        let mut rows = Vec::new();
        for atom in atoms {
            let index = self.refresh_for(atom).await;
            rows.extend(index.complete(prefix));
        }
        rows.sort_by(|left, right| {
            let rank = |row: &Candidate| u8::from(!row.label.starts_with(prefix));
            rank(left)
                .cmp(&rank(right))
                .then_with(|| left.label.cmp(&right.label))
        });
        rows
    }

    async fn refresh_for(self: &Arc<Self>, atom: Atom) -> Arc<Index> {
        let (index, action) = {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = slots.entry(atom.clone()).or_insert_with(|| Slot {
                index: Arc::new(Index::default()),
                refreshed_at: None,
            });
            let action = match slot.refreshed_at {
                None => Refresh::Now,
                Some(at) if at.elapsed() > STALE_AFTER => Refresh::Behind,
                Some(_) => Refresh::No,
            };
            if !matches!(action, Refresh::No) {
                slot.refreshed_at = Some(Instant::now());
            }
            (Arc::clone(&slot.index), action)
        };
        match action {
            Refresh::Now => refresh_within(&index, &self.source(&atom)).await,
            Refresh::Behind => {
                let engine = Arc::clone(self);
                let behind = Arc::clone(&index);
                tokio::spawn(async move { refresh_within(&behind, &engine.source(&atom)).await });
            }
            Refresh::No => {}
        }
        index
    }

    fn source(&self, atom: &Atom) -> AnySource {
        match atom {
            Atom::Branches(cwd) => AnySource::Branches(cwd.clone()),
            Atom::Memories => AnySource::Memories(self.host.agent_dir.clone()),
            Atom::Commands => AnySource::Fixed(self.host.commands.clone()),
        }
    }
}

enum Refresh {
    Now,
    Behind,
    No,
}

/// Publishes `source` into `index`, giving up after [`LOAD_LIMIT`] so a hanging source keeps the old snapshot.
pub(super) async fn refresh_within<S: Source>(index: &Index, source: &S) {
    let _ = tokio::time::timeout(LOAD_LIMIT, index.publish(source)).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Hanging;

    impl Source for Hanging {
        fn load(&self) -> impl std::future::Future<Output = Vec<Candidate>> + Send {
            std::future::pending()
        }
    }

    #[tokio::test]
    async fn a_hanging_source_gives_up_after_the_load_limit() {
        let index = Index::default();
        // Without the timeout this await never resolves and the test runner's own timeout fires.
        refresh_within(&index, &Hanging).await;
        assert_eq!(index.complete(""), Vec::new());
    }
}
