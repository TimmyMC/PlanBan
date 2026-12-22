//! The Rex driver: the only module that talks to the Rex CLI (§5, §7).
//!
//! Panes are always addressed by the full IDs Rex returned, never by label or
//! focus, so a missing pane is an error rather than a different pane.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub session: String,
    /// Absent while a launch is in progress.
    pub block: Option<String>,
}

/// Rex exits with this code when a session, window or block does not exist.
const NOT_FOUND: i32 = 3;

async fn rex(args: &[&str]) -> Result<std::process::Output> {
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
            None => b["label"] == label,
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

/// Run `argv` in a new window without taking focus.
pub async fn launch(session: &str, label: &str, cwd: &Path, argv: &[String]) -> Result<Pane> {
    let cwd = cwd.to_str().context("workspace path is not valid text")?;
    let mut args = vec![
        "run",
        "-s",
        session,
        "--focus=false",
        "--label",
        label,
        "--json",
        "--shell=none",
        "-c",
        cwd,
        "--",
    ];
    args.extend(argv.iter().map(String::as_str));
    let created = query(&args).await?;
    Ok(Pane {
        session: session.to_owned(),
        block: Some(id(&created["block_ids"][0], "block:")?),
    })
}

/// Focus exactly this pane.
pub async fn focus(pane: &Pane) -> Result<()> {
    let block = pane.block.as_deref().context("no pane was recorded")?;
    let out = rex(&["focus", "-s", &pane.session, block]).await?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(NOT_FOUND) => bail!("its pane is no longer open in Rex"),
        _ => bail!("rex focus: {}", String::from_utf8_lossy(&out.stderr).trim()),
    }
}
