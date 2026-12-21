//! Manual Rex transport smoke test. No Clabby database, tracker, or agent required.
use anyhow::{bail, ensure, Context, Result};
use serde_json::Value;
use std::io::Write;
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, thread};

fn rex(args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("rex")
        .args(args)
        .output()
        .context("start Rex CLI")?;
    ensure!(
        output.status.success(),
        "rex {}: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
}

fn query(args: &[&str]) -> Result<Value> {
    Ok(serde_json::from_slice(&rex(args)?)?)
}

fn items(value: &Value) -> Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .context("expected a Rex JSON array")
}

fn id<'a>(value: &'a Value, prefix: &str) -> Result<&'a str> {
    value
        .as_str()
        .filter(|s| s.starts_with(prefix) && s.len() > prefix.len())
        .context("missing or malformed Rex ID")
}

fn wait_for(what: &str, seconds: u64, mut check: impl FnMut() -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    loop {
        if check()? {
            return Ok(());
        }
        if start.elapsed() >= Duration::from_secs(seconds) {
            bail!("timed out waiting for {what}");
        }
        thread::sleep(Duration::from_millis(200));
    }
}

fn locate(blocks: &[Value], window: &str, block: &str) -> bool {
    blocks
        .iter()
        .any(|b| b["window_id"] == window && b["block_id"] == block)
}

fn status(session: &str, block: &str) -> Result<Value> {
    query(&[
        "block",
        "call",
        "-s",
        session,
        "-b",
        block,
        "program_status",
    ])
}

fn probe(session: &str, quiet: &str, exe: &str) -> Result<()> {
    rex(&["block", "rename", "-s", session, quiet, "probe"])?;
    let target = query(&[
        "run",
        "-s",
        session,
        "--focus=false",
        "--label",
        "probe",
        "--json",
        "--shell=none",
        "--",
        exe,
        "--signal",
    ])?;
    let block = id(&target["block_ids"][0], "block:")?;
    let window = id(&target["window_id"], "window:")?;
    let list = || query(&["block", "ls", "-s", session, "--json"]);
    let snapshot = list()?;
    let blocks = items(&snapshot["blocks"])?;
    ensure!(
        blocks.len() == 2 && blocks.iter().all(|b| b["label"] == "probe"),
        "expected two identically labeled blocks"
    );
    ensure!(locate(blocks, window, block), "target identity mismatch");
    ensure!(
        items(&status(session, quiet)?["records"])?.is_empty(),
        "unexpected quiet status"
    );
    wait_for("synthetic permission request", 4, || {
        Ok(items(&status(session, block)?["records"])?
            .iter()
            .any(|r| r["app"] == "clabby" && r["kind"] == "permission" && r["state"] == "blocked"))
    })?;
    rex(&["focus", "-s", session, block])?;
    let view = query(&["window", "ls", "-s", session, "--json"])?;
    ensure!(
        view["active_window_id"] == window
            && items(&view["windows"])?
                .iter()
                .any(|w| w["window_id"] == window && w["focused_block_id"] == block),
        "wrong focus"
    );
    println!("Verified quiet status, permission request and exact focus");
    wait_for("target exit", 9, || {
        let snapshot = list()?;
        let blocks = items(&snapshot["blocks"])?;
        ensure!(
            blocks.iter().any(|b| b["block_id"] == quiet),
            "quiet neighbor exited early"
        );
        Ok(!locate(blocks, window, block))
    })?;
    println!("Target absent, same-label neighbor still present");
    Ok(())
}

fn main() -> Result<()> {
    match env::args().nth(1).as_deref() {
        Some("--quiet") => {
            thread::sleep(Duration::from_secs(12));
            return Ok(());
        }
        Some("--signal") => {
            print!("\x1b]7501;state=blocked:kind=permission:app=clabby\x1b\\");
            std::io::stdout().flush()?;
            thread::sleep(Duration::from_secs(6));
            return Ok(());
        }
        None => (),
        _ => bail!("run without arguments"),
    }
    let exe = env::current_exe()?;
    let exe = exe.to_str().context("non-UTF8 executable path")?;
    let created = query(&["new", "--json", "--shell=none", "--", exe, "--quiet"])?;
    let session = id(&created["session_id"], "session:")?;
    println!("Temporary probe session {session}");
    let result = id(&created["initial_windows"][0]["block_ids"][0], "block:")
        .and_then(|quiet| probe(session, quiet, exe));
    // Both child processes exit on their own. Never kill a session with live blocks.
    wait_for("empty probe session", 16, || {
        let snapshot = query(&["block", "ls", "-s", session, "--json"])?;
        Ok(items(&snapshot["blocks"])?.is_empty())
    })
    .with_context(|| format!("preserved session {session}"))?;
    rex(&["kill", session])?;
    println!("Removed empty probe session");
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn focus_requires_both_ids_even_if_labels_match() {
        let blocks = [json!({"block_id":"block:b","window_id":"window:w","label":"probe"})];
        assert!(locate(&blocks, "window:w", "block:b"));
        assert!(!locate(&blocks, "window:w", "block:gone"));
        assert!(!locate(&blocks, "window:old", "block:b"));
    }
}
