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

// Never print terminal contents, permission details or arbitrary record fields.
fn signals(records: &[Value]) -> Vec<Value> {
    records
        .iter()
        .map(|r| {
            serde_json::json!({
                "app": r["app"].as_str(),
                "state": r["state"].as_str().unwrap_or("unknown"),
                "kind": r["kind"].as_str(),
            })
        })
        .collect()
}

fn observe(session: &str, window: &str, block: &str) -> Result<Value> {
    for (value, prefix) in [
        (session, "session:"),
        (window, "window:"),
        (block, "block:"),
    ] {
        let uuid = value.strip_prefix(prefix).context("wrong Rex ID type")?;
        ensure!(
            uuid.len() == 36
                && uuid.bytes().enumerate().all(|(i, c)| {
                    if matches!(i, 8 | 13 | 18 | 23) {
                        c == b'-'
                    } else {
                        c.is_ascii_hexdigit()
                    }
                }),
            "expected full Rex ID"
        );
    }
    let snapshot = query(&["block", "ls", "-s", session, "--json"])?;
    let present = locate(items(&snapshot["blocks"])?, window, block);
    let records = if present {
        signals(items(&status(session, block)?["records"])?)
    } else {
        Vec::new()
    };
    Ok(serde_json::json!({"present": present, "records": records}))
}

fn restart_observer(exe: &str, session: &str, window: &str, block: &str) -> Result<Value> {
    let output = Command::new(exe)
        .args(["--observe", session, window, block])
        .output()?;
    ensure!(
        output.status.success(),
        "observer failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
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
        Ok(
            items(&restart_observer(exe, session, window, block)?["records"])?
                .iter()
                .any(|r| {
                    r["app"] == "clabby" && r["kind"] == "permission" && r["state"] == "blocked"
                }),
        )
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
    ensure!(
        restart_observer(exe, session, window, block)?["present"] == false,
        "observer resolved a stale target"
    );
    println!("Fresh observer found no target, same-label neighbor still present");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    match args.as_slice() {
        [_, mode, session, window, block] if mode == "--observe" => {
            println!("{}", observe(session, window, block)?);
            return Ok(());
        }
        [_, mode] if mode == "--quiet" => {
            thread::sleep(Duration::from_secs(12));
            return Ok(());
        }
        [_, mode] if mode == "--signal" => {
            print!("\x1b]7501;state=blocked:kind=permission:app=clabby\x1b\\");
            std::io::stdout().flush()?;
            thread::sleep(Duration::from_secs(6));
            return Ok(());
        }
        [_] => (),
        _ => bail!("usage: rex_probe [--observe SESSION WINDOW BLOCK]"),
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
    fn observation_excludes_prompt_details_and_never_infers_success() {
        assert!(signals(&[]).is_empty());
        assert_eq!(
            signals(&[json!({"app":"test","message":"secret"})]),
            [json!({"app":"test","state":"unknown","kind":null})]
        );
    }

    #[test]
    fn rejects_abbreviated_ids_before_contacting_rex() {
        assert!(observe("session:1", "window:2", "block:3").is_err());
    }

    #[test]
    fn focus_requires_both_ids_even_if_labels_match() {
        let blocks = [json!({"block_id":"block:b","window_id":"window:w","label":"probe"})];
        assert!(locate(&blocks, "window:w", "block:b"));
        assert!(!locate(&blocks, "window:w", "block:gone"));
        assert!(!locate(&blocks, "window:old", "block:b"));
    }
}
