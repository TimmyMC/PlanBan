//! The Rex driver: the only module that talks to the Rex CLI (§5, §7).
//!
//! Panes are always addressed by the full IDs Rex returned, never by label or
//! focus, so a missing pane is an error rather than a different pane.

use std::path::Path;
use std::process::Output;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clabby::{Report, Step};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::log::Expected;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub session: String,
    /// Absent while a launch is in progress.
    pub block: Option<String>,
}

/// Rex exits with this code when a session, window or block does not exist.
const NOT_FOUND: i32 = 3;

fn closed() -> Expected {
    Expected("its pane is no longer open in Rex".to_owned())
}

async fn rex(args: &[&str]) -> Result<Output> {
    // Tests replace the program; it may carry leading arguments.
    let program = std::env::var("CLABBY_REX").unwrap_or_else(|_| "rex".to_owned());
    let mut words = program.split_whitespace();
    let mut command = tokio::process::Command::new(words.next().unwrap_or("rex"));
    command.args(words).args(args).kill_on_drop(true);
    command.stdin(std::process::Stdio::null());
    tokio::time::timeout(Duration::from_secs(15), command.output())
        .await
        .context("Rex did not answer")?
        .context("could not run Rex; is it installed and on PATH?")
}

async fn query(args: &[&str]) -> Result<Value> {
    let out = rex(args).await?;
    parse(args, &out)
}

fn parse(args: &[&str], out: &Output) -> Result<Value> {
    if !out.status.success() {
        bail!(
            "rex {}: {}",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    serde_json::from_slice(&out.stdout)
        .with_context(|| format!("unexpected output from rex {}", args[0]))
}

fn id(value: &Value, prefix: &str) -> Result<String> {
    let id = value.as_str().filter(|s| s.starts_with(prefix));
    Ok(id.context("Rex returned no usable ID")?.to_owned())
}

/// The pane this process runs in, or `None` outside Rex.
pub async fn here() -> Result<Option<Pane>> {
    if std::env::var_os("REX_BLOCK").is_none() {
        return Ok(None);
    }
    let me = query(&["whoami", "--json"]).await?;
    Ok(Some(Pane {
        session: id(&me["session_id"], "session:")?,
        block: Some(id(&me["block_id"], "block:")?),
    }))
}

/// Every block in a session. A session that no longer exists has none.
async fn blocks(session: &str) -> Result<Vec<Value>> {
    let args = ["block", "ls", "-s", session, "--json"];
    let out = rex(&args).await?;
    if out.status.code() == Some(NOT_FOUND) {
        return Ok(Vec::new());
    }
    if !out.status.success() {
        bail!(
            "rex block ls: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let mut list: Value = serde_json::from_slice(&out.stdout)?;
    match list["blocks"].take() {
        Value::Array(blocks) => Ok(blocks),
        _ => bail!("unexpected output from rex block ls"),
    }
}

/// Whether the pane is open. An unfinished launch is looked up by its unique label.
pub async fn find(pane: &Pane, label: &str) -> Result<Option<Pane>> {
    let blocks = blocks(&pane.session).await?;
    let matches: Vec<_> = blocks
        .iter()
        .filter(|b| match &pane.block {
            Some(block) => b["block_id"] == block.as_str(),
            // Its agent may have reported a step already.
            None => b["label"]
                .as_str()
                .is_some_and(|l| Report::split(l).0 == label),
        })
        .collect();
    match matches[..] {
        [] => Ok(None),
        [block] => Ok(Some(Pane {
            session: pane.session.clone(),
            block: Some(id(&block["block_id"], "block:")?),
        })),
        _ => bail!("several Rex panes are labelled {label:?}; close the extra ones"),
    }
}

/// Open panes in a session whose label starts with `prefix`, by the rest of the label.
pub async fn labelled(session: &str, prefix: &str) -> Result<Vec<(String, Pane)>> {
    let mut panes = Vec::new();
    for block in blocks(session).await? {
        let label = block["label"].as_str().and_then(|l| l.strip_prefix(prefix));
        if let Some(rest) = label {
            let pane = Pane {
                session: session.to_owned(),
                block: Some(id(&block["block_id"], "block:")?),
            };
            panes.push((rest.to_owned(), pane));
        }
    }
    Ok(panes)
}

/// Run `argv` in a split pane without taking focus: right of `here`, or below the last
/// of `agents` in the same window, so `here` is only halved once. `env` is a `NAME=VALUE`
/// that everything in the pane can read.
pub async fn launch(
    here: &Pane,
    agents: &[Pane],
    label: &str,
    cwd: &Path,
    argv: &[String],
    env: &str,
) -> Result<Pane> {
    let cwd = cwd.to_str().context("workspace path is not valid text")?;
    let block = here.block.as_deref().context("the pane has no block")?;
    let open = blocks(&here.session).await?;
    let window = |id: &str| open.iter().find(|b| b["block_id"] == id)?["window_id"].as_str();
    let mut others = agents.iter().rev().filter_map(|p| p.block.as_deref());
    let last = others.find(|b| window(b).is_some() && window(b) == window(block));
    let (anchor, split) = match last {
        Some(agent) => (agent, "--split=below"),
        None => (block, "--split=right"),
    };
    let mut args = vec![
        "run",
        "-s",
        &here.session,
        "-b",
        anchor,
        split,
        "--focus=false",
        "--label",
        label,
        "--json",
        "--shell=none",
        "-c",
        cwd,
        "--env",
        env,
        "--",
    ];
    args.extend(argv.iter().map(String::as_str));
    let created = query(&args).await?;
    Ok(Pane {
        session: here.session.clone(),
        block: Some(id(&created["block_ids"][0], "block:")?),
    })
}

/// Width and height in pixels of a cell in the pane, on the device that shows it.
pub async fn cell_size(pane: &Pane) -> Result<(u16, u16)> {
    let block = pane.block.as_deref().context("the pane has no block")?;
    let args = ["block", "call", "-s", &pane.session, "-b", block, "size"];
    let out = rex(&args).await?;
    if out.status.code() == Some(NOT_FOUND) {
        bail!(closed());
    }
    let size = parse(&args, &out)?;
    let pixels = |name: &str| {
        let value = size[name].as_u64().and_then(|n| u16::try_from(n).ok());
        value.with_context(|| format!("Rex returned no {name}"))
    };
    Ok((pixels("cell_width_px")?, pixels("cell_height_px")?))
}

/// Open a web page on the device that shows this pane.
pub async fn open(url: &str) -> Result<()> {
    accepted(&rex(&["open", url]).await?)
}

/// Rex's own message if the device refused. With Remote Control off, it says to turn it on.
fn accepted(out: &Output) -> Result<()> {
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        bail!("{}", error.trim().trim_start_matches("Error: "));
    }
    Ok(())
}

/// What an agent is doing, as its harness reports it to Rex. None of these say
/// whether the work succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Activity {
    // Ordered so that the greatest of several records is the one to show.
    /// Not known, not even whether its pane is open.
    Unchecked,
    /// The pane is open, but nothing in it reports a state.
    Unknown,
    Idle,
    TurnFinished,
    Working,
    NeedsAttention,
    NeedsPermission,
    Disconnected,
}

impl Activity {
    /// Whether the operator has to act, given what the agent itself reported. An end of the turn
    /// that no report explains counts: the agent may have asked something in plain text.
    pub fn needs_operator(self, step: Option<Step>) -> bool {
        match self {
            Activity::NeedsAttention | Activity::NeedsPermission | Activity::Disconnected => true,
            Activity::Unchecked => false,
            _ if step.is_some_and(Step::needs_operator) => true,
            Activity::TurnFinished => !step.is_some_and(Step::waits),
            // The operator has seen that turn end, but the agent was not done.
            Activity::Idle => step.is_some_and(|s| !s.waits() && s != Step::Complete),
            Activity::Working | Activity::Unknown => false,
        }
    }

    /// The report, unless what the agent is doing contradicts it or matters more.
    pub fn current(self, step: Option<Step>) -> Option<Step> {
        let waiting = |s: &Step| s.waits() || s.needs_operator();
        step.filter(|s| match self {
            Activity::Working => *s != Step::Complete,
            Activity::TurnFinished | Activity::Idle | Activity::Unknown => waiting(s),
            _ => false,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Activity::Unchecked | Activity::Unknown => "unknown",
            Activity::Idle => "idle",
            Activity::TurnFinished => "turn finished",
            Activity::Working => "working",
            Activity::NeedsAttention => "needs attention",
            Activity::NeedsPermission => "needs permission",
            Activity::Disconnected => "disconnected",
        }
    }

    /// Rex keeps the latest report for each part of a program, such as a subtask,
    /// so all records are current and a waiting part outranks a working one.
    /// Only the state and kind are read, never the program's own text.
    fn from_records(status: &Value) -> Self {
        let records = status["records"].as_array().into_iter().flatten();
        let states = records.map(|r| match (r["state"].as_str(), r["kind"].as_str()) {
            (Some("blocked"), Some("permission")) => Activity::NeedsPermission,
            // An error means the program stopped, so it also waits for the operator.
            (Some("blocked" | "error"), _) => Activity::NeedsAttention,
            (Some("working"), _) => Activity::Working,
            (Some("done"), _) => Activity::TurnFinished,
            (Some("idle"), _) => Activity::Idle,
            _ => Activity::Unknown,
        });
        states.max().unwrap_or(Activity::Unknown)
    }
}

/// Read what the program in this pane reports. Never starts a Rex server.
pub async fn activity(pane: &Pane) -> Result<Activity> {
    let Some(block) = pane.block.as_deref() else {
        return Ok(Activity::Unchecked); // the launch has not been confirmed
    };
    let session = pane.session.as_str();
    let mut args = vec!["block", "call", "-s", session, "-b", block];
    args.extend(["program_status", "--autostart=false"]);
    // Short, so one stuck call does not hold back the other agents.
    let out = tokio::time::timeout(Duration::from_secs(2), rex(&args)).await;
    let out = out.context("Rex did not answer")??;
    match out.status.code() {
        Some(0) => {
            let status = serde_json::from_slice(&out.stdout);
            let status = status.context("unexpected program status from Rex")?;
            Ok(Activity::from_records(&status))
        }
        Some(NOT_FOUND) => Ok(Activity::Disconnected),
        _ => bail!(
            "rex program_status: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

/// Close exactly this pane, which ends the program in it. Succeeds if it is already gone.
pub async fn close(pane: &Pane) -> Result<()> {
    let block = pane.block.as_deref().context("no pane was recorded")?;
    let out = rex(&["block", "close", "-s", &pane.session, block]).await?;
    match out.status.code() {
        Some(0 | NOT_FOUND) => Ok(()),
        _ => bail!(
            "rex block close: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
}

/// Change the label of exactly this pane.
pub async fn rename(pane: &Pane, label: &str) -> Result<()> {
    let block = pane.block.as_deref().context("no pane was recorded")?;
    accepted(&rex(&["block", "rename", "-s", &pane.session, block, label]).await?)
}

/// Focus exactly this pane.
pub async fn focus(pane: &Pane) -> Result<()> {
    let block = pane.block.as_deref().context("no pane was recorded")?;
    let out = rex(&["focus", "-s", &pane.session, block]).await?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(NOT_FOUND) => bail!(closed()),
        _ => bail!("rex focus: {}", String::from_utf8_lossy(&out.stderr).trim()),
    }
}

/// The full ID of the client last used in the pane this process runs in. Read it at every
/// tap, because the operator can switch devices.
pub async fn device() -> Result<String> {
    let here = here().await?;
    let here = here.with_context(|| Expected("open the board in Rex to do this".to_owned()))?;
    let open = blocks(&here.session).await?;
    let board = open
        .iter()
        .find(|b| b["block_id"].as_str() == here.block.as_deref());
    let board =
        board.with_context(|| Expected("the board's pane is not open in Rex".to_owned()))?;
    let owner = id(&board["owner"], "client:").ok();
    owner.context("Rex does not say which device you are using; swipe to the pane")
}

/// Focus exactly this pane and show it on `device`. Only call this when the operator asks:
/// it is the one thing Clabby may do on their device.
pub async fn show(pane: &Pane, device: &str) -> Result<()> {
    let block = pane.block.as_deref().context("no pane was recorded")?;
    let open = blocks(&pane.session).await?;
    let target = open.iter().find(|b| b["block_id"] == block);
    let target = target.with_context(closed)?;
    let window = id(&target["window_id"], "window:").context("its pane is in no Rex window")?;

    let list = query(&["client", "ls", "--json"]).await?;
    let mut clients = list["clients"].as_array().into_iter().flatten();
    let connected = clients.any(|c| {
        let mut sessions = c["session_ids"].as_array().into_iter().flatten();
        c["client_id"] == device
            && c["info"]["kind"] == "app"
            && c["connection_state"] == "connected"
            && sessions.any(|s| s == pane.session.as_str())
    });
    if !connected {
        let away = "the device you are using is not connected to its Rex session";
        bail!(Expected(away.to_owned()));
    }

    focus(pane).await?;
    let session = format!("session_id={}", pane.session);
    let window = format!("window_id={window}");
    let args = ["-C", device, "do", "session.select", &session, &window];
    let Ok(out) = tokio::time::timeout(Duration::from_secs(3), rex(&args)).await else {
        bail!("your device did not answer; swipe to the pane");
    };
    accepted(&out?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn records_map_to_the_state_that_most_needs_the_operator() {
        use Activity::*;
        let of = |records: Value| Activity::from_records(&json!({ "records": records }));
        let one = |state: &str, kind: Value| of(json!([{"state": state, "kind": kind}]));
        assert_eq!(one("blocked", json!("permission")), NeedsPermission);
        for kind in [Value::Null, json!("question"), json!("auth"), json!("new")] {
            assert_eq!(one("blocked", kind), NeedsAttention);
        }
        assert_eq!(one("error", Value::Null), NeedsAttention);
        assert_eq!(one("working", json!("permission")), Working);
        assert_eq!(one("done", Value::Null), TurnFinished);
        assert_eq!(one("idle", Value::Null), Idle);
        assert_eq!(one("new", Value::Null), Unknown);
        for nothing in [json!([]), json!([{}]), json!("text"), Value::Null] {
            assert_eq!(of(nothing), Unknown);
        }
        // A waiting subtask is not hidden by its parent or by an unknown record.
        let waiting = json!({"id": "sub", "state": "blocked", "kind": "permission",
            "updated_at": "2026-01-01T00:00:00Z"});
        let parent = json!({"state": "working", "updated_at": "2026-01-02T00:00:00Z"});
        assert_eq!(
            of(json!([waiting, parent, {"state": "new"}])),
            NeedsPermission
        );
    }

    #[test]
    fn no_state_reads_as_success() {
        use Activity::*;
        for state in [TurnFinished, Idle, Disconnected] {
            for word in ["success", "succeeded", "complete", "done"] {
                assert!(!state.as_str().contains(word));
            }
        }
    }
}
