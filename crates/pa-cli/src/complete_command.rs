//! `prime-agent complete`: shell completion through the resident loop.

use crate::command_registry::COMMAND_SPECS;
use pa_core::completion::{self, Candidate, Host, HotLoop, Kind};
use pa_core::settings::SettingsManager;
use std::{fmt::Write as _, io::Write as _, time::Duration};

const USAGE: &str = "usage: prime-agent complete <branch|memory|command|label> <prefix>\n       prime-agent complete init <bash|zsh>";
/// The loop exits after this long without a request.
const IDLE_EXIT: Duration = Duration::from_mins(15);

pub fn run(args: &[String]) -> Result<i32, String> {
    crate::config::require_agent_dir()?;
    let agent_dir = crate::config::get_agent_dir();
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let settings = SettingsManager::create(&cwd, &agent_dir);
    let hot = if settings.get_completion_cli_hot() {
        HotLoop::On
    } else {
        HotLoop::Off
    };
    let completion_host = Host {
        agent_dir: agent_dir.clone(),
        commands: command_candidates(),
        loop_exe: std::env::current_exe().ok(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["serve"] => {
            // The loop outlives this call, so its telemetry worker can deliver off the keypress path.
            let _entered = runtime.enter();
            let client = pa_core::session_engine::telemetry::build_client(&settings, &agent_dir);
            client.track("completion loop started", pa_telemetry::Properties::new());
            runtime
                .block_on(completion::serve(
                    completion::Engine::new(completion_host),
                    &agent_dir,
                    IDLE_EXIT,
                ))
                .map(|()| 0)
                .map_err(|error| error.to_string())
        }
        ["init", shell] => {
            let glue = match *shell {
                "bash" => completion::BASH_GLUE,
                "zsh" => completion::ZSH_GLUE,
                other => return Err(format!("unknown shell `{other}`\n{USAGE}")),
            };
            if matches!(hot, HotLoop::On) {
                print!("{glue}");
            }
            Ok(0)
        }
        [kind, prefix] => {
            let kind = Kind::parse(kind).ok_or_else(|| USAGE.to_string())?;
            let rows = runtime.block_on(completion::complete(
                &completion_host,
                hot,
                kind,
                prefix,
                &cwd,
            ));
            let text: String = rows.iter().fold(String::new(), |mut out, row| {
                let _ = writeln!(out, "{}\t{}", row.label, row.detail);
                out
            });
            // A closed pipe (the shell stopped reading) is not an error.
            let _ = std::io::stdout().write_all(text.as_bytes());
            Ok(0)
        }
        _ => Err(USAGE.to_string()),
    }
}

fn command_candidates() -> Vec<Candidate> {
    let mut rows: Vec<Candidate> = COMMAND_SPECS
        .iter()
        .filter_map(|spec| {
            Some(Candidate {
                label: (*spec.path.first()?).to_string(),
                detail: spec.summary.to_string(),
            })
        })
        .collect();
    rows.dedup_by(|left, right| left.label == right.label);
    rows
}
