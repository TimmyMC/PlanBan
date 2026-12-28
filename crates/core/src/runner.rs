//! Process runner — the one place the engine shells out.
//!
//! Every external action is a rendered command template run here (§5). Two modes:
//! `run_capture` for short synchronous commands (tracker fetch/push, git
//! queries), and `spawn_streaming` for long-lived managed agent sessions whose
//! stdout/stderr we stream line-by-line.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    pub fn as_str(self) -> &'static str {
        match self {
            Stream::Stdout => "stdout",
            Stream::Stderr => "stderr",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogLine {
    pub stream: Stream,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl From<std::process::Output> for CommandOutput {
    fn from(out: std::process::Output) -> Self {
        CommandOutput {
            status: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.status == 0
    }

    /// All it printed, errors first, to explain a failure.
    pub fn detail(&self) -> String {
        let detail = [self.stderr.trim(), self.stdout.trim()].join(" ");
        detail.trim().to_owned()
    }
}

/// Build a `Command` that runs `cmd_line` through the platform shell, so arbitrary
/// command-template strings (with their own args/quoting) work unchanged (§5).
///
/// On Windows we pass the command line to `cmd /C` **verbatim** via `raw_arg`:
/// std's normal argument escaping mangles quoted paths in a way `cmd` rejects, so
/// the template's own quoting must reach `cmd` untouched.
pub fn shell(cmd_line: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Wrap the whole command line in one outer quote pair. `cmd /C "<line>"`
        // strips exactly that outer pair and runs the rest verbatim — the only
        // reliable way to preserve inner quotes (e.g. an arg like "In Review")
        // without cmd's quote-stripping heuristics mangling them.
        let mut std_cmd = std::process::Command::new("cmd");
        std_cmd.raw_arg("/C");
        std_cmd.raw_arg(format!("\"{cmd_line}\""));
        // `cmd` finds no programs at all when PATH is longer than 8,191 characters, and
        // nested shells often repeat its folders. The first of each is the one that counts.
        // ponytail: 8,191 different characters still fail; that needs a shorter PATH.
        if let Some(path) = std::env::var_os("PATH").filter(|path| path.len() > 8191) {
            let mut seen = std::collections::HashSet::new();
            let once = std::env::split_paths(&path).filter(|dir| seen.insert(dir.clone()));
            if let Ok(path) = std::env::join_paths(once) {
                std_cmd.env("PATH", path);
            }
        }
        Command::from(std_cmd)
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new("sh");
        c.arg("-c").arg(cmd_line);
        c
    }
}

/// Run a command to completion, capturing all output.
pub async fn run_capture(cmd_line: &str, cwd: Option<&Path>) -> Result<CommandOutput> {
    Ok(capturing(cmd_line, cwd).output().await?.into())
}

/// Like [`run_capture`], but the command is stopped, with every program it started, if
/// it takes longer than `limit`, which is an error, or if the caller stops waiting.
/// Only for commands that are safe to stop halfway.
pub async fn run_capture_within(
    cmd_line: &str,
    cwd: Option<&Path>,
    limit: Duration,
) -> Result<CommandOutput> {
    let child = capturing(cmd_line, cwd).kill_on_drop(true).spawn()?;
    let pid = child.id();
    let output = std::pin::pin!(child.wait_with_output());
    // Declared after the child, so it is dropped before it.
    let mut tree = KillTree(pid);
    match tokio::time::timeout(limit, output).await {
        Ok(out) => {
            tree.0 = None;
            Ok(out?.into())
        }
        Err(_) => Err(Error::command(format!(
            "no answer within {} seconds",
            limit.as_secs()
        ))),
    }
}

/// Killing the shell leaves the program it started running on Windows, where that
/// program would also keep this process from exiting. Elsewhere the shell replaces
/// itself with a single command.
struct KillTree(Option<u32>);

impl Drop for KillTree {
    fn drop(&mut self) {
        let Some(pid) = self.0.filter(|_| cfg!(windows)) else {
            return;
        };
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .output();
    }
}

fn capturing(cmd_line: &str, cwd: Option<&Path>) -> Command {
    let mut cmd = shell(cmd_line);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    cmd
}

/// A spawned, streaming child process. Caller owns the `child` handle (to await
/// exit / kill) and drains `lines` until the channel closes.
pub struct StreamingChild {
    pub child: Child,
    pub pid: Option<u32>,
    pub lines: mpsc::UnboundedReceiver<LogLine>,
}

/// Spawn a long-lived command, streaming stdout/stderr lines over a channel.
pub fn spawn_streaming(
    cmd_line: &str,
    cwd: Option<&Path>,
    env: &HashMap<String, String>,
) -> Result<StreamingChild> {
    let mut cmd = shell(cmd_line);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());

    let mut child = cmd.spawn()?;
    let pid = child.id();
    let (tx, rx) = mpsc::unbounded_channel();

    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(out).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if tx
                    .send(LogLine {
                        stream: Stream::Stdout,
                        text: line,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        // Move the original sender here so the channel closes once both readers end.
        tokio::spawn(async move {
            let mut reader = BufReader::new(err).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if tx
                    .send(LogLine {
                        stream: Stream::Stderr,
                        text: line,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
    }

    Ok(StreamingChild {
        child,
        pid,
        lines: rx,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_as_str_names_each_stream() {
        // These strings are persisted with each log line, so they're a stable
        // contract, not cosmetic.
        assert_eq!(Stream::Stdout.as_str(), "stdout");
        assert_eq!(Stream::Stderr.as_str(), "stderr");
    }

    #[tokio::test]
    async fn capture_runs_a_command() {
        let out = run_capture("echo hello-clabby", None).await.unwrap();
        assert!(out.success());
        assert!(out.stdout.contains("hello-clabby"));
    }

    #[tokio::test]
    async fn nonzero_exit_is_reported() {
        // `exit 3` works in both cmd and sh.
        let out = run_capture("exit 3", None).await.unwrap();
        assert_eq!(out.status, 3);
        assert!(!out.success());
    }

    #[tokio::test]
    async fn a_slow_command_is_stopped_with_everything_it_started() {
        let tmp = tempfile::tempdir().unwrap();
        // It shows that it is running until it ends by itself, long after the limit.
        let script = "const { appendFileSync } = require('fs');
            setInterval(() => appendFileSync('beats', '.'), 100);
            setTimeout(() => process.exit(), 20000);";
        std::fs::write(tmp.path().join("slow.js"), script).unwrap();
        let slow = |limit| {
            let limit = Duration::from_secs(limit);
            run_capture_within("node slow.js", Some(tmp.path()), limit)
        };
        // One reaches its limit and the other is abandoned.
        let abandoned = tokio::time::timeout(Duration::from_secs(5), slow(60));
        let (late, abandoned) = tokio::join!(slow(5), abandoned);
        assert!(late.unwrap_err().to_string().contains("5 seconds"));
        assert!(abandoned.is_err());
        let beats = || std::fs::metadata(tmp.path().join("beats")).map_or(0, |file| file.len());
        let before = beats();
        assert!(before > 0, "it never started");
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(beats(), before, "it kept running");
    }

    // Regression: a quoted argument containing a space (e.g. a status like
    // "In Review") must reach the program as ONE argument. cmd.exe's quote
    // stripping previously split it. Uses node to echo argv unambiguously.
    #[cfg(windows)]
    #[tokio::test]
    async fn quoted_argument_with_space_is_one_arg() {
        let out = run_capture(
            "node -e \"process.stdout.write(process.argv.slice(1).join('|'))\" \"In Review\" second",
            None,
        )
        .await
        .unwrap();
        assert!(out.success(), "command failed; stderr: {}", out.stderr);
        assert_eq!(out.stdout.trim(), "In Review|second");
    }
}
