use super::{Candidate, Engine, Host, Kind};
use std::{
    fmt::Write as _,
    io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    time::timeout,
};

const CONNECT_LIMIT: Duration = Duration::from_millis(50);
/// Covers the first request, which waits for source loads (400 ms each, two for `label`).
const ANSWER_LIMIT: Duration = Duration::from_millis(1200);
const REQUEST_LIMIT: Duration = Duration::from_secs(1);

/// The loop's socket inside the agent directory.
#[must_use]
pub fn socket_path(agent_dir: &Path) -> PathBuf {
    agent_dir.join("complete.sock")
}

/// Asks the resident loop; `None` when it is absent, slow, or answers badly.
/// Wire: request line `kind<TAB>prefix<TAB>cwd`; reply lines `label<TAB>detail`, then close.
pub(super) async fn ask(
    agent_dir: &Path,
    kind: Kind,
    prefix: &str,
    cwd: &Path,
) -> Option<Vec<Candidate>> {
    let mut stream = timeout(CONNECT_LIMIT, UnixStream::connect(socket_path(agent_dir)))
        .await
        .ok()?
        .ok()?;
    let request = format!("{}\t{prefix}\t{}\n", kind.as_str(), cwd.display());
    timeout(ANSWER_LIMIT, async {
        stream.write_all(request.as_bytes()).await?;
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await?;
        Ok::<_, io::Error>(reply)
    })
    .await
    .ok()?
    .ok()
    .map(|reply| reply.lines().map(parse_row).collect())
}

fn parse_row(line: &str) -> Candidate {
    let (label, detail) = line.split_once('\t').unwrap_or((line, ""));
    Candidate {
        label: label.to_string(),
        detail: detail.to_string(),
    }
}

/// Starts `prime-agent complete serve` in its own process group and does not wait for it.
pub(super) fn start_detached(host: &Host) {
    let Some(exe) = &host.loop_exe else {
        return;
    };
    let _ = std::process::Command::new(exe)
        .args(["complete", "serve"])
        .env(crate::completion::AGENT_DIR_ENV, &host.agent_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
}

/// Runs the resident loop until `idle` passes with no request. Returns at once when another loop already owns the socket.
///
/// # Errors
/// Fails when the socket cannot be bound or an accept fails.
pub async fn serve(engine: Arc<Engine>, agent_dir: &Path, idle: Duration) -> io::Result<()> {
    let path = socket_path(agent_dir);
    if UnixStream::connect(&path).await.is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) if error.kind() == io::ErrorKind::AddrInUse => return Ok(()),
        Err(error) => return Err(error),
    };
    while let Ok(accepted) = timeout(idle, listener.accept()).await {
        let (stream, _) = accepted?;
        let engine = Arc::clone(&engine);
        tokio::spawn(async move {
            let _ = timeout(REQUEST_LIMIT + ANSWER_LIMIT, answer(&engine, stream)).await;
        });
    }
    let _ = std::fs::remove_file(&path);
    Ok(())
}

async fn answer(engine: &Arc<Engine>, stream: UnixStream) -> io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    timeout(
        REQUEST_LIMIT,
        BufReader::new(read).take(8192).read_line(&mut line),
    )
    .await??;
    let mut fields = line.trim_end_matches('\n').splitn(3, '\t');
    let (Some(kind), Some(prefix), Some(cwd)) = (fields.next(), fields.next(), fields.next())
    else {
        return Ok(());
    };
    let Some(kind) = Kind::parse(kind) else {
        return Ok(());
    };
    let mut reply = String::new();
    for row in engine.complete(kind, prefix, Path::new(cwd)).await {
        let _ = writeln!(reply, "{}\t{}", row.label, row.detail);
    }
    write.write_all(reply.as_bytes()).await?;
    write.shutdown().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::completion::{HotLoop, complete};

    fn host(agent_dir: &Path, label: &str) -> Host {
        Host {
            agent_dir: agent_dir.to_path_buf(),
            commands: vec![Candidate {
                label: label.to_string(),
                detail: String::new(),
            }],
            loop_exe: None,
        }
    }

    #[tokio::test]
    async fn off_and_a_dead_loop_take_the_in_process_path() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let resident = tokio::spawn({
            let engine = Engine::new(host(dir.path(), "from-loop"));
            let agent_dir = dir.path().to_path_buf();
            async move { serve(engine, &agent_dir, Duration::from_secs(30)).await }
        });
        while !socket_path(dir.path()).exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let client = host(dir.path(), "in-process");
        let row = |label: &str| {
            vec![Candidate {
                label: label.to_string(),
                detail: String::new(),
            }]
        };
        let on = complete(&client, HotLoop::On, Kind::Command, "", cwd).await;
        let off = complete(&client, HotLoop::Off, Kind::Command, "", cwd).await;
        resident.abort();
        let _ = resident.await;
        // The aborted loop leaves its socket file behind: connecting is refused.
        let dead = complete(&client, HotLoop::On, Kind::Command, "", cwd).await;
        assert_eq!(
            (on, off, dead),
            (row("from-loop"), row("in-process"), row("in-process"))
        );
    }
}
