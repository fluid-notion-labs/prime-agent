use pa_complete::{Candidate, Source};
use std::{path::PathBuf, time::Duration};

/// Upper bound for one source load; a slower source keeps its previous snapshot.
pub(super) const LOAD_LIMIT: Duration = Duration::from_millis(400);

/// The concrete candidate sources the CLI completes from.
pub(super) enum AnySource {
    /// Local and `origin` git branches of the repository at this directory.
    Branches(PathBuf),
    /// Global continual-harness memory ids, titled by their title.
    Memories(PathBuf),
    /// A fixed list supplied by the host (command names).
    Fixed(Vec<Candidate>),
}

impl Source for AnySource {
    async fn load(&self) -> Vec<Candidate> {
        match self {
            Self::Branches(cwd) => load_branches(cwd).await,
            Self::Memories(agent_dir) => load_memories(agent_dir.clone()).await,
            Self::Fixed(rows) => rows.clone(),
        }
    }
}

async fn load_branches(cwd: &PathBuf) -> Vec<Candidate> {
    let output = tokio::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args([
            "for-each-ref",
            "--format=%(refname:short)%09%(committerdate:relative)",
            "refs/heads",
            "refs/remotes/origin",
        ])
        .kill_on_drop(true)
        .output()
        .await;
    let Ok(output) = output else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let (label, detail) = line.split_once('\t')?;
            Some(Candidate {
                label: label.to_string(),
                detail: detail.to_string(),
            })
        })
        .collect()
}

async fn load_memories(agent_dir: PathBuf) -> Vec<Candidate> {
    tokio::task::spawn_blocking(move || {
        let dir = crate::refinement::get_global_harness_state_dir(&agent_dir);
        let state =
            crate::refinement::load_harness_state(&dir, crate::refinement::HarnessScope::Global);
        state
            .entries
            .get(&crate::refinement::RefinementKind::Memory)
            .into_iter()
            .flatten()
            .map(|(id, entry)| Candidate {
                label: id.clone(),
                detail: entry.title.clone(),
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}
