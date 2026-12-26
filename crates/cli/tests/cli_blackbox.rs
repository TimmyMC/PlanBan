//! Black-box functional tests (Constitution §7, §9).
//!
//! Each test spawns the compiled binary and inspects only the public contract —
//! exit code, stdout, stderr. No knowledge of the internals; the engine could be
//! rewritten and these would still hold. `assert_fs` gives every test an isolated
//! temp directory so they run in parallel without clobbering each other, and the
//! committed fixtures are never mutated.
//!
//! Requires `node` and `git` on PATH (the offline fake tracker is a node script).

use std::path::Path;

use assert_cmd::Command;
use assert_fs::prelude::*;
use predicates::prelude::*;

fn clabby() -> Command {
    Command::cargo_bin("clabby").unwrap()
}

/// A sandbox seeded with the offline tracker fixtures (clabby.toml, tracker.mjs,
/// issues.json). The originals under tests/fixtures/ are copied, never touched.
fn project() -> assert_fs::TempDir {
    let tmp = assert_fs::TempDir::new().unwrap();
    tmp.copy_from("tests/fixtures", &["*"]).unwrap();
    tmp
}

// ---- error / edge cases -----------------------------------------------------

#[test]
fn missing_config_is_a_helpful_error() {
    let tmp = assert_fs::TempDir::new().unwrap();
    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .failure()
        .stderr(predicate::str::contains("clabby.toml"));
}

#[test]
fn unknown_subcommand_exits_with_usage_error() {
    // clap uses exit code 2 for argument/usage errors.
    clabby().arg("frobnicate").assert().failure().code(2);
}

#[test]
fn set_status_without_push_is_rejected() {
    let tmp = project();
    tmp.child("clabby.toml").write_str(CONFIG_NO_PUSH).unwrap();
    clabby()
        .current_dir(tmp.path())
        .args(["issue", "set-status", "PROJ-12", "Done"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("tracker.push"));
}

#[test]
fn unknown_agent_is_rejected() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .args(["session", "spawn", "PROJ-12", "--agent", "does-not-exist"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("does-not-exist"));
}

#[test]
fn board_without_a_terminal_is_a_helpful_error() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("board")
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("interactive terminal")
                .and(predicate::str::contains("clabby status")),
        );
}

// ---- happy-path behaviors ---------------------------------------------------

#[test]
fn sync_then_status_succeeds() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("Synced 3 issue(s); 0 diverged"));
    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(
            predicate::str::contains("PROJ-12")
                .and(predicate::str::contains("PROJ-44"))
                .and(predicate::str::contains("0 diverged")),
        );
}

#[test]
fn our_push_reconciles_but_external_change_diverges() {
    let tmp = project();
    let issues = tmp.path().join("issues.json");

    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    // Our own transition, via Clabby (pushes back to the tracker).
    clabby()
        .current_dir(tmp.path())
        .args(["issue", "set-status", "PROJ-12", "In Review"])
        .assert()
        .success();

    // Someone else edits the tracker directly (external change to PROJ-44).
    let mut data: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&issues).unwrap()).unwrap();
    data[2]["fields"]["status"]["name"] = serde_json::json!("Done");
    std::fs::write(&issues, serde_json::to_string_pretty(&data).unwrap()).unwrap();

    // Re-sync: only the external change is flagged (Constitution §4).
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success()
        .stdout(predicate::str::contains("1 diverged").and(predicate::str::contains("PROJ-44")));

    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(
            // PROJ-44 flagged; exactly one issue diverged (PROJ-12 reconciled).
            predicate::str::contains("diverged(->Done)")
                .and(predicate::str::contains("1 diverged")),
        );
}

#[test]
fn managed_session_runs_and_is_recorded() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    clabby()
        .current_dir(tmp.path())
        .args(["session", "spawn", "PROJ-12", "--agent", "echo"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("ran agent for PROJ-12")
                .and(predicate::str::contains("exited (exit 0)")),
        );

    clabby()
        .current_dir(tmp.path())
        .args(["session", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("managed").and(predicate::str::contains("exited")));
}

#[test]
fn cron_run_once_executes_actions() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .args(["cron", "run", "--once"])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Running 'sync' once")
                .and(predicate::str::contains("cron run(s) recorded")),
        );
}

#[test]
fn worktree_add_then_list() {
    let tmp = project();
    init_git(tmp.path());
    clabby()
        .current_dir(tmp.path())
        .args([
            "worktree",
            "add",
            "PROJ-12", //
            "--branch",
            "feature/PROJ-12", //
            "--base",
            "HEAD", //
            "--path",
            "wt-custom",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("feature/PROJ-12"));
    clabby()
        .current_dir(tmp.path())
        .args(["worktree", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("PROJ-12"));
}

// ---- observe / inspect use cases (attach, logs tail, status --watch) --------

#[test]
fn external_session_attaches_and_lists() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    clabby()
        .current_dir(tmp.path())
        .args([
            "session",
            "attach",
            "PROJ-12", //
            "--worktree",
            "wt/PROJ-12", //
            "--branch",
            "feature/PROJ-12", //
            "--log",
            "session.log",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Attached external session")
                .and(predicate::str::contains("PROJ-12")),
        );
    clabby()
        .current_dir(tmp.path())
        .args(["session", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains("external").and(predicate::str::contains("PROJ-12")));
}

#[test]
fn logs_tail_shows_a_managed_sessions_output() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    clabby()
        .current_dir(tmp.path())
        .args(["session", "spawn", "PROJ-12", "--agent", "echo"])
        .assert()
        .success();
    // The first session in a fresh db has id 1; the echo agent logged a line.
    clabby()
        .current_dir(tmp.path())
        .args(["logs", "tail", "1", "--lines", "10"])
        .assert()
        .success()
        .stdout(predicate::str::contains("ran agent for PROJ-12"));
}

#[test]
fn status_watch_starts_and_keeps_running() {
    use std::process::{Command as PCommand, Stdio};
    use std::time::Duration;

    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    // `--watch` loops until interrupted, so drive it directly: it must still be
    // running after a moment (proves the watch loop started and didn't crash).
    let mut child = PCommand::new(assert_cmd::cargo::cargo_bin("clabby"))
        .current_dir(tmp.path())
        .args(["status", "--watch"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let still_running = child.try_wait().unwrap().is_none();
    let _ = child.kill();
    let _ = child.wait();
    assert!(
        still_running,
        "status --watch should keep running until interrupted"
    );
}

// ---- M2: transitions (gate-with-override) -----------------------------------

#[test]
fn transition_with_passing_steps_completes() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    clabby()
        .current_dir(tmp.path())
        .args(["move", "PROJ-12", "In Review"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Moved PROJ-12"));
}

#[test]
fn illegal_transition_is_rejected() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();
    // No "In Progress" -> "Done" transition is configured.
    clabby()
        .current_dir(tmp.path())
        .args(["move", "PROJ-12", "Done"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no transition"));
}

#[test]
fn required_step_gates_then_override_resumes() {
    let tmp = project();
    clabby()
        .current_dir(tmp.path())
        .arg("sync")
        .assert()
        .success();

    // PROJ-31 starts "In Review"; the In Review -> Done transition has a failing
    // required step, so the move is gated (exit 1) and the issue stays put.
    clabby()
        .current_dir(tmp.path())
        .args(["move", "PROJ-31", "Done"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("BLOCKED").and(predicate::str::contains("gate")));

    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("PROJ-31").and(predicate::str::contains("In Review")));

    // Overriding with a reason records the audit entry and resumes to completion.
    clabby()
        .current_dir(tmp.path())
        .args([
            "override",
            "PROJ-31",
            "--reason",
            "tracker CLI offline; verified the move by hand",
        ])
        .assert()
        .success()
        .stdout(
            predicate::str::contains("Override recorded")
                .and(predicate::str::contains("Moved PROJ-31")),
        );

    clabby()
        .current_dir(tmp.path())
        .arg("status")
        .assert()
        .success()
        .stdout(predicate::str::contains("Done"));
}

// ---- helpers ----------------------------------------------------------------

fn init_git(dir: &Path) {
    let run = |args: &[&str]| {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?} failed");
    };
    run(&["init", "-b", "main"]);
    run(&["config", "user.email", "t@example.com"]);
    run(&["config", "user.name", "clabby-test"]);
    std::fs::write(dir.join("seed.txt"), "seed\n").unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-m", "seed"]);
}

const CONFIG_NO_PUSH: &str = r#"
[project]
name = "t"
db_path = ".clabby/clabby.db"

[tracker]
fetch = "node tracker.mjs issues.json fetch"
jql = ""

[tracker.map]
items = "$"
key = "key"
summary = "fields.summary"
status = "fields.status.name"
"#;

/// Managed starts: `start`, `focus` and `release`.
///
/// Real Git repositories with a real (local) remote, the offline tracker and a fake
/// Rex, so an interruption can be placed at each step without a terminal.
mod managed_starts {
    use std::path::PathBuf;

    use assert_cmd::assert::Assert;
    use assert_cmd::Command;
    use assert_fs::prelude::*;
    use predicates::prelude::*;
    use predicates::str::contains;
    use serde_json::{json, Value};

    const CONFIG: &str = r#"
[project]
name = "Test"
db_path = ".clabby/clabby.db"
worktrees_dir = "../wt"

[tracker]
fetch = "node ../tracker.mjs ../issues.json fetch"
push  = "node ../tracker.mjs ../issues.json transition {{ key }} \"{{ status }}\""

[tracker.map]
items   = "$"
key     = "key"
summary = "fields.summary"
status  = "fields.status.name"

[start]
from = "Ready"
claim = "In Progress"
check = "node ../check.mjs {{ key }}"
refresh = "git fetch origin main"
base = "origin/main"
branch = "work/{{ key }}"
agent = "one"
delivered = "node ../delivered.mjs {{ head }}"
disposable = ["target/"]

[start.launch]
one = ["agent-one", "Do {{ key }} on {{ branch }}, \"quoted\" & safe"]
two = ["agent-two"]
"#;

    struct Project {
        tmp: assert_fs::TempDir,
    }

    impl Project {
        /// `repo/` (with clabby.toml) cloned from `origin.git`; PROJ-1 and PROJ-2 are ready.
        fn new() -> Self {
            let tmp = assert_fs::TempDir::new().unwrap();
            tmp.copy_from("tests/fixtures", &["tracker.mjs", "fake-rex.mjs"])
                .unwrap();
            let p = Project { tmp };
            let issue = |key: &str| json!({"key": key, "fields": {"summary": "$(evil) \"title\"", "status": {"name": "Ready"}}});
            p.write(
                "issues.json",
                &json!([issue("PROJ-1"), issue("PROJ-2")]).to_string(),
            );
            p.write("check.mjs", "");
            p.write("delivered.mjs", "process.exit(1)");
            p.rex(json!({"blocks": []}));
            p.git(".", &["init", "-q", "--bare", "-b", "main", "origin.git"]);
            p.git(".", &["init", "-q", "-b", "main", "repo"]);
            p.write("repo/.gitignore", ".clabby/\ntarget/\nsecret.env\n");
            p.write("repo/clabby.toml", CONFIG);
            p.commit("repo", "seed");
            p.git(
                "repo",
                &[
                    "remote",
                    "add",
                    "origin",
                    p.path("origin.git").to_str().unwrap(),
                ],
            );
            p.git("repo", &["push", "-q", "-u", "origin", "main"]);
            p
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.tmp.path().join(rel)
        }

        fn write(&self, rel: &str, text: &str) {
            self.tmp.child(rel).write_str(text).unwrap();
        }

        fn git(&self, dir: &str, args: &[&str]) -> String {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
                .args(args)
                .current_dir(self.path(dir))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        }

        fn commit(&self, dir: &str, message: &str) {
            self.git(dir, &["add", "-A"]);
            self.git(dir, &["commit", "-q", "--allow-empty", "-m", message]);
        }

        fn json(&self, rel: &str) -> Value {
            serde_json::from_str(&std::fs::read_to_string(self.path(rel)).unwrap()).unwrap()
        }

        fn rex(&self, state: Value) {
            self.write("rex.json", &state.to_string());
        }

        /// Change one field of the fake Rex's state.
        fn set_rex(&self, field: &str, value: Value) {
            let mut state = self.json("rex.json");
            state[field] = value;
            self.rex(state);
        }

        /// Client actions act on the operator's device, which only a tap on the board may do.
        fn assert_no_device_command(&self) {
            let calls = std::fs::read_to_string(self.path("rex-calls.log")).unwrap();
            assert!(!calls.lines().any(|call| call.starts_with("-C")), "{calls}");
        }

        fn panes(&self) -> Vec<Value> {
            self.json("rex.json")["blocks"].as_array().unwrap().clone()
        }

        fn set_status(&self, index: usize, status: &str) {
            let mut issues = self.json("issues.json");
            issues[index]["fields"]["status"]["name"] = json!(status);
            self.write("issues.json", &issues.to_string());
        }

        fn status(&self, index: usize) -> String {
            let issues = self.json("issues.json");
            issues[index]["fields"]["status"]["name"]
                .as_str()
                .unwrap()
                .to_owned()
        }

        fn edit_config(&self, from: &str, to: &str) {
            let config = std::fs::read_to_string(self.path("repo/clabby.toml")).unwrap();
            assert!(config.contains(from));
            self.write("repo/clabby.toml", &config.replace(from, to));
        }

        fn command(&self, args: &[&str]) -> Command {
            let mut cmd = Command::cargo_bin("clabby").unwrap();
            cmd.current_dir(self.path("repo"))
                .env("CLABBY_REX", "node ../fake-rex.mjs")
                .env("REX_BLOCK", "block:board")
                .args(args);
            cmd
        }

        fn run(&self, args: &[&str]) -> Assert {
            self.command(args).assert()
        }

        fn worktree_exists(&self) -> bool {
            self.path("wt/PROJ-1").exists()
        }

        /// Nothing was claimed, created or launched.
        fn assert_untouched(&self, status: &str) {
            assert_eq!(self.status(0), status);
            assert!(!self.worktree_exists());
            assert!(self.panes().is_empty());
        }
    }

    // ---- start ------------------------------------------------------------------

    #[test]
    fn start_claims_creates_a_worktree_and_launches_the_agent() {
        let p = Project::new();
        // The base is fetched first, so a commit pushed by someone else is included.
        p.git(".", &["clone", "-q", "origin.git", "other"]);
        p.commit("other", "newer");
        p.git("other", &["push", "-q"]);

        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("Started one on PROJ-1"));

        assert_eq!(p.status(0), "In Progress");
        assert_eq!(
            p.git("wt/PROJ-1", &["branch", "--show-current"]),
            "work/PROJ-1"
        );
        assert_eq!(p.git("wt/PROJ-1", &["log", "-1", "--pretty=%s"]), "newer");
        let panes = p.panes();
        assert_eq!(panes.len(), 1);
        assert_eq!(
            panes[0]["argv"],
            json!(["agent-one", "Do PROJ-1 on work/PROJ-1, \"quoted\" & safe"])
        );
        let cwd = PathBuf::from(panes[0]["cwd"].as_str().unwrap());
        assert!(cwd.is_absolute());
        assert_eq!(
            cwd.canonicalize().unwrap(),
            p.path("wt/PROJ-1").canonicalize().unwrap()
        );
        p.run(&["status"])
            .success()
            .stdout(contains("running (mgd)"));
    }

    #[test]
    fn agents_open_beside_the_board_and_then_below_each_other() {
        let placed = |p: &Project, n: usize| {
            let pane = &p.panes()[n];
            [&pane["split"], &pane["beside"]].map(|v| v.as_str().unwrap().to_owned())
        };
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(placed(&p, 0), ["right", "block:board"]);
        p.run(&["start", "PROJ-2"]).success();
        assert_eq!(placed(&p, 1), ["below", "block:100"]);

        // An agent in another window is out of sight of the board.
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let mut panes = p.panes();
        panes[0]["window_id"] = json!("window:2");
        p.set_rex("blocks", json!(panes));
        p.run(&["start", "PROJ-2"]).success();
        assert_eq!(placed(&p, 1), ["right", "block:board"]);
    }

    #[test]
    fn refine_opens_one_conversation_and_returns_to_it() {
        let p = Project::new();
        p.run(&["sync"]).success();
        p.run(&["refine", "PROJ-1"])
            .failure()
            .stderr(contains("[refine] is not configured"));
        let config = std::fs::read_to_string(p.path("repo/clabby.toml")).unwrap();
        let refine = r#"
[refine]
from = ["Idea"]
cwd = ".."
launch = ["agent-one", "/refine {{ key }}"]
"#;
        p.write("repo/clabby.toml", &(config + refine));
        p.run(&["refine", "PROJ-1"])
            .failure()
            .stderr(contains("PROJ-1 is 'Ready'; only 'Idea' issues"));
        p.assert_untouched("Ready");

        for index in [0, 1] {
            p.set_status(index, "Idea");
        }
        p.run(&["sync"]).success();
        p.command(&["refine", "PROJ-1"])
            .env_remove("REX_BLOCK")
            .assert()
            .failure()
            .stderr(contains("inside a Rex session"));
        p.run(&["refine", "PROJ-1"]).success();
        p.set_rex("focused", json!("elsewhere"));
        p.run(&["refine", "PROJ-1"]).success();
        let panes = p.panes();
        assert_eq!(panes.len(), 1, "the second call returns to the first pane");
        assert_eq!(p.json("rex.json")["focused"], panes[0]["block_id"]);
        assert_eq!(panes[0]["argv"], json!(["agent-one", "/refine PROJ-1"]));
        assert_eq!(panes[0]["split"], "right");
        let cwd = PathBuf::from(panes[0]["cwd"].as_str().unwrap());
        assert_eq!(
            cwd.canonicalize().unwrap(),
            p.path("").canonicalize().unwrap()
        );

        p.run(&["refine", "PROJ-2"]).success();
        assert_eq!(p.panes()[1]["split"], "below");
        // Refining claims nothing and leaves no workspace.
        assert_eq!([p.status(0), p.status(1)], ["Idea", "Idea"]);
        assert!(!p.worktree_exists());
        p.assert_no_device_command();
    }

    #[test]
    fn start_can_use_another_agent() {
        let p = Project::new();
        p.run(&["start", "PROJ-1", "--agent", "nope"])
            .failure()
            .stderr(contains("nope"));
        p.assert_untouched("Ready");
        p.run(&["start", "PROJ-1", "--agent", "two"]).success();
        assert_eq!(p.panes()[0]["argv"], json!(["agent-two"]));
    }

    #[test]
    fn ineligible_issues_are_refused_before_any_effect() {
        let p = Project::new();
        p.write(
            "check.mjs",
            "console.error('blocked by #7'); process.exit(1)",
        );
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("blocked by #7"));
        p.assert_untouched("Ready");

        p.write("check.mjs", "");
        p.set_status(0, "Refined");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("only 'Ready' issues"));
        p.assert_untouched("Refined");

        for key in ["PROJ-9", "..\\PROJ-1", "PROJ-1&calc"] {
            p.run(&["start", key]).failure();
        }
        p.assert_untouched("Refined");
    }

    #[test]
    fn a_tracker_outage_or_missing_rex_stops_the_start() {
        let p = Project::new();
        p.run(&["sync"]).success(); // PROJ-1 is cached as Ready
        let issues = std::fs::read_to_string(p.path("issues.json")).unwrap();
        p.write("issues.json", "offline");
        p.run(&["start", "PROJ-1"]).failure();
        p.write("issues.json", &issues);
        p.assert_untouched("Ready");

        p.command(&["start", "PROJ-1"])
            .env_remove("REX_BLOCK")
            .assert()
            .failure()
            .stderr(contains("inside a Rex session"));
        p.set_rex("fail", json!("all"));
        p.run(&["start", "PROJ-1"]).failure();
        p.assert_untouched("Ready");
    }

    #[test]
    fn repeated_and_concurrent_starts_launch_one_agent() {
        let p = Project::new();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| p.command(&["start", "PROJ-1"]).output().unwrap());
            }
        });
        assert_eq!(p.panes().len(), 1);
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("already running"));
        p.set_rex("blocks", json!([]));
        p.run(&["release"]).success();
        assert!(p.panes().is_empty(), "nothing reopens by itself");
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("Reopened one on PROJ-1"));
        assert_eq!(p.panes().len(), 1);
    }

    #[test]
    fn a_closed_agent_is_reopened_in_its_workspace() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let first = p.panes()[0].clone();
        p.commit("wt/PROJ-1", "half done");
        p.write("wt/PROJ-1/notes.txt", "draft");
        let head = p.git("wt/PROJ-1", &["rev-parse", "HEAD"]);
        // A pane of another program, so the new pane gets another ID.
        p.set_rex("blocks", json!([{"block_id": "block:7", "label": "other"}]));
        // Neither the eligibility check nor the base is needed again.
        p.write("check.mjs", "process.exit(1)");
        p.edit_config("git fetch origin main", "git fetch origin missing");

        p.run(&["start", "PROJ-1", "--agent", "two"])
            .success()
            .stdout(contains("Reopened one on PROJ-1"));
        let pane = p.panes()[1].clone();
        assert_eq!(
            [&pane["argv"], &pane["cwd"]],
            [&first["argv"], &first["cwd"]]
        );
        p.run(&["focus", "PROJ-1"]).success();
        assert_eq!(p.json("rex.json")["focused"], pane["block_id"]);
        assert_eq!(p.git("wt/PROJ-1", &["rev-parse", "HEAD"]), head);
        assert!(p.path("wt/PROJ-1/notes.txt").exists());
        assert_eq!(p.status(0), "In Progress");
        p.run(&["session", "list"]).success().stdout(
            contains("exited")
                .count(1)
                .and(contains("running").count(1)),
        );
    }

    #[test]
    fn an_interrupted_reopen_is_continued_with_one_agent() {
        for (fail, opened) in [("before-run", 0), ("after-run", 1)] {
            let p = Project::new();
            p.run(&["start", "PROJ-1"]).success();
            p.rex(json!({"blocks": [], "fail": fail}));
            p.run(&["start", "PROJ-1"]).failure();
            assert_eq!(p.panes().len(), opened);
            p.set_rex("fail", Value::Null);
            std::thread::scope(|scope| {
                for _ in 0..3 {
                    scope.spawn(|| p.command(&["start", "PROJ-1"]).output().unwrap());
                }
            });
            assert_eq!(p.panes().len(), 1, "{fail}");
            p.run(&["focus", "PROJ-1"]).success();
        }
    }

    #[test]
    fn an_agent_is_not_reopened_without_its_workspace_or_claim() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        let refused = |reason: &str| {
            p.run(&["start", "PROJ-1"])
                .failure()
                .stderr(contains(reason));
            assert!(p.panes().is_empty());
        };
        p.set_status(0, "Done");
        refused("moved to 'Done'");
        p.set_status(0, "In Progress");
        let issues = std::fs::read_to_string(p.path("issues.json")).unwrap();
        p.write("issues.json", "offline");
        refused("");
        p.write("issues.json", &issues);

        std::fs::rename(p.path("wt/PROJ-1"), p.path("moved")).unwrap();
        refused("PROJ-1 is missing");
        p.write("wt/PROJ-1/file", "not a worktree");
        refused("PROJ-1 is not a worktree of this repository");
        std::fs::remove_dir_all(p.path("wt/PROJ-1")).unwrap();
        std::fs::rename(p.path("moved"), p.path("wt/PROJ-1")).unwrap();
        p.run(&["start", "PROJ-1"]).success();
    }

    #[test]
    fn an_interrupted_launch_is_continued_without_a_second_agent() {
        let p = Project::new();
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("launch refused"));
        assert!(p.worktree_exists() && p.panes().is_empty());

        // The pane opens, but Clabby never hears back.
        p.set_rex("fail", json!("after-run"));
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("connection lost"));
        assert_eq!(p.panes().len(), 1);

        p.set_rex("fail", Value::Null);
        p.run(&["start", "PROJ-1"])
            .success()
            .stdout(contains("Started"));
        assert_eq!(p.panes().len(), 1, "the unrecorded pane is adopted");
        p.run(&["focus", "PROJ-1"]).success();
    }

    #[test]
    fn an_interrupted_workspace_is_continued() {
        let p = Project::new();
        p.edit_config("git fetch origin main", "git fetch origin missing");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("updating the base failed"));
        assert_eq!(p.status(0), "In Progress");
        p.edit_config("git fetch origin missing", "git fetch origin main");
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(p.panes().len(), 1);
    }

    #[test]
    fn an_unconfirmed_claim_is_never_assumed_to_be_ours() {
        let p = Project::new();
        let push = "{{ key }} \\\"{{ status }}\\\"";
        // The tracker changes, but the command reports failure.
        p.edit_config(push, &format!("{push} && node -e process.exit(1)"));
        p.run(&["start", "PROJ-1"]).failure();
        assert_eq!(p.status(0), "In Progress");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("never confirmed"));
        assert!(!p.worktree_exists() && p.panes().is_empty());

        // Discarding it lets a person make the issue ready again.
        p.run(&["release", "PROJ-1"]).success();
        p.edit_config(&format!("{push} && node -e process.exit(1)"), push);
        p.set_status(0, "Ready");
        p.run(&["start", "PROJ-1"]).success();
    }

    #[test]
    fn a_claimed_issue_that_moved_in_the_tracker_stops_the_start() {
        let p = Project::new();
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"]).failure();
        p.set_rex("fail", Value::Null);
        p.set_status(0, "Done");
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("moved to 'Done'"));
        assert!(p.panes().is_empty());
    }

    // ---- focus ------------------------------------------------------------------

    #[test]
    fn focus_targets_the_exact_pane_or_reports_it_missing() {
        let p = Project::new();
        p.run(&["focus", "PROJ-1"])
            .failure()
            .stderr(contains("not been started"));
        p.run(&["focus"])
            .failure()
            .stderr(contains("not been opened"));
        p.run(&["start", "PROJ-1"]).success();
        p.run(&["focus", "PROJ-1"]).success();
        assert_eq!(p.json("rex.json")["focused"], "block:100");

        // A namesake must not receive focus in place of the missing pane.
        let label = p.panes()[0]["label"].clone();
        p.set_rex("blocks", json!([{"block_id": "block:7", "label": label}]));
        p.set_rex("focused", json!("elsewhere"));
        p.run(&["focus", "PROJ-1"])
            .failure()
            .stderr(contains("no longer open"));
        assert_eq!(p.json("rex.json")["focused"], "elsewhere");

        let saved = r#"{"selected":null,"pane":{"session":"session:1","block":"block:board"}}"#;
        p.write("repo/.clabby/clabby.board.json", saved);
        p.run(&["focus"]).success();
        assert_eq!(p.json("rex.json")["focused"], "block:board");
        p.assert_no_device_command();
    }

    // ---- release ----------------------------------------------------------------

    #[test]
    fn release_keeps_anything_that_could_be_lost() {
        let p = Project::new();
        p.run(&["release", "PROJ-1"])
            .failure()
            .stderr(contains("no workspace"));
        p.run(&["start", "PROJ-1"]).success();
        let refused = |reason: &str| {
            p.run(&["release", "PROJ-1"])
                .failure()
                .stderr(contains(reason));
            assert!(p.worktree_exists());
        };
        refused("still open");
        p.set_rex("fail", json!("all"));
        refused("server unavailable");
        p.rex(json!({"blocks": []}));

        p.write("wt/PROJ-1/notes.txt", "draft");
        refused("notes.txt");
        p.commit("wt/PROJ-1", "work");
        refused("not on the remote");
        p.write("wt/PROJ-1/secret.env", "ignored, but not disposable");
        p.git("wt/PROJ-1", &["push", "-q", "origin", "work/PROJ-1"]);
        refused("secret.env");
        std::fs::remove_file(p.path("wt/PROJ-1/secret.env")).unwrap();

        p.write("wt/PROJ-1/target/debug/app", "build output");
        p.run(&["release", "PROJ-1"])
            .success()
            .stdout(contains("work/PROJ-1 is kept"));
        assert!(!p.worktree_exists());
        assert_eq!(
            p.git("repo", &["log", "-1", "--pretty=%s", "work/PROJ-1"]),
            "work"
        );
        p.run(&["worktree", "list"])
            .success()
            .stdout(contains("no worktrees"));
        p.run(&["status"])
            .success()
            .stdout(contains("exited (mgd)"));
    }

    #[test]
    fn delivered_work_is_released_but_later_commits_are_kept() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.run(&["start", "PROJ-2"]).success();
        p.rex(json!({"blocks": []}));
        p.commit("wt/PROJ-1", "delivered");
        p.commit("wt/PROJ-2", "delivered too");
        let delivered = |dir: &str| p.git(dir, &["rev-parse", "HEAD"]);
        let heads = json!([delivered("wt/PROJ-1"), delivered("wt/PROJ-2")]);
        p.write(
            "delivered.mjs",
            &format!("process.exit({heads}.includes(process.argv[2]) ? 0 : 1)"),
        );
        // PROJ-2 gained a commit after its merge, which a squash merge would not contain.
        p.commit("wt/PROJ-2", "after the merge");

        p.run(&["release"])
            .success()
            .stdout(contains("Released PROJ-1"));
        assert!(!p.worktree_exists());
        assert!(p.path("wt/PROJ-2").exists());
        p.run(&["release"]).success().stdout("");

        // A profile without [start] can share the database and leaves runs alone.
        let config = std::fs::read_to_string(p.path("repo/clabby.toml")).unwrap();
        p.write("repo/clabby.toml", config.split("[start]").next().unwrap());
        p.run(&["release"]).success().stdout("");
    }

    /// A started issue whose agent pane is closed and whose work can be released.
    fn finished() -> Project {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        p.rex(json!({"blocks": []}));
        p
    }

    #[test]
    fn a_released_issue_can_be_started_again_on_a_fresh_branch() {
        let p = Project::new();
        let restart = || {
            p.rex(json!({"blocks": []}));
            p.run(&["release", "PROJ-1"]).success();
            p.set_status(0, "Ready");
        };
        p.run(&["start", "PROJ-1"]).success();
        p.commit("wt/PROJ-1", "first attempt");
        p.git("wt/PROJ-1", &["push", "-q", "origin", "work/PROJ-1"]);
        restart();

        // The new name is saved, so an interrupted start keeps it.
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"]).failure();
        p.set_rex("fail", Value::Null);
        p.run(&["start", "PROJ-1"]).success();
        let current = || p.git("wt/PROJ-1", &["branch", "--show-current"]);
        assert_eq!(current(), "work/PROJ-1-2");
        let prompt = p.panes()[0]["argv"][1].clone();
        assert!(prompt.as_str().unwrap().contains("on work/PROJ-1-2,"));
        let subject = |rev: &str| p.git("repo", &["log", "-1", "--pretty=%s", rev]);
        assert_eq!(subject("work/PROJ-1-2"), "seed");
        assert_eq!(subject("work/PROJ-1"), "first attempt");

        restart();
        p.run(&["start", "PROJ-1"]).success();
        assert_eq!(current(), "work/PROJ-1-3");
    }

    const ASIDE: &str = "wt/PROJ-1~releasing";

    impl Project {
        fn worktrees(&self) -> String {
            self.git("repo", &["worktree", "list", "--porcelain"])
        }

        fn releases(&self) -> i64 {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let file = self.path("repo/.clabby/clabby.db");
                let db = clabby_core::db::Db::connect(file).await.unwrap();
                db.count_audit("release").await.unwrap()
            })
        }

        fn assert_released(&self) {
            assert!(!self.worktree_exists() && !self.path(ASIDE).exists());
            assert!(!self.worktrees().contains("PROJ-1"));
            assert_eq!(self.releases(), 1);
            self.run(&["release", "PROJ-1"])
                .failure()
                .stderr(contains("no workspace"));
        }

        fn refuse(&self, reason: &str) {
            self.run(&["release", "PROJ-1"])
                .failure()
                .stderr(contains(reason));
            assert_eq!(self.releases(), 0);
        }
    }

    #[test]
    fn release_never_follows_a_link_out_of_the_workspace() {
        let p = finished();
        p.write("outside/keep.txt", "precious");
        p.write("wt/PROJ-1/target/app", "build output");
        let link = p.path("wt").join("PROJ-1").join("target").join("link");
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(p.path("outside"))
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(p.path("outside"), &link).unwrap();
        assert!(link.join("keep.txt").exists());

        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
        assert!(p.path("outside/keep.txt").exists());
    }

    #[cfg(windows)]
    #[test]
    fn a_workspace_in_use_is_kept_whole_and_released_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = finished();
        p.write("wt/PROJ-1/target/a", "a");
        p.write("wt/PROJ-1/target/log", "log");
        let mut options = std::fs::OpenOptions::new();
        let open = options.read(true).share_mode(3); // others may read and write
        let open = open.open(p.path("wt/PROJ-1/target/log")).unwrap();
        p.refuse("a program may be using its folder");
        for file in [".git", ".gitignore", "target/a", "target/log"] {
            assert!(p.path("wt/PROJ-1").join(file).exists(), "{file} is gone");
        }
        assert!(p.worktrees().contains("wt/PROJ-1\n"));
        drop(open);
        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
    }

    #[test]
    fn an_interrupted_release_is_finished() {
        let rename = |p: &Project| std::fs::rename(p.path("wt/PROJ-1"), p.path(ASIDE)).unwrap();
        let set_aside = |p: &Project| {
            let (from, to) = (p.path("wt/PROJ-1"), p.path(ASIDE));
            let paths = [from.to_str().unwrap(), to.to_str().unwrap()];
            p.git("repo", &["worktree", "move", paths[0], paths[1]]);
        };
        let delete = |p: &Project| std::fs::remove_dir_all(p.path(ASIDE)).unwrap();
        type Interrupt<'a> = &'a (dyn Fn(&Project) + Sync);
        let states: [(&str, Interrupt); 5] = [
            ("moved, but listed under the old path", &rename),
            ("moved", &set_aside),
            ("partly deleted", &|p| {
                set_aside(p);
                std::fs::remove_file(p.path(ASIDE).join(".git")).unwrap();
            }),
            ("deleted, but listed", &|p| {
                set_aside(p);
                delete(p);
            }),
            ("deleted", &|p| {
                set_aside(p);
                delete(p);
                p.git("repo", &["worktree", "prune"]);
            }),
        ];
        std::thread::scope(|scope| {
            for (state, interrupt) in states {
                scope.spawn(move || {
                    for args in [&["release"][..], &["release", "PROJ-1"]] {
                        let p = finished();
                        interrupt(&p);
                        let released = p.run(args).success();
                        released.stdout(contains("Released PROJ-1"));
                        println!("{state}: released with {args:?}");
                        p.assert_released();
                    }
                });
            }
        });
    }

    #[test]
    fn a_folder_someone_else_removed_is_not_taken_for_released_work() {
        let p = finished();
        std::fs::remove_dir_all(p.path("wt/PROJ-1")).unwrap();
        p.run(&["release"])
            .success()
            .stdout(contains("PROJ-1 was not released: its folder is missing"));
        assert_eq!(p.releases(), 0);
        // The same if the whole drive is gone.
        std::fs::rename(p.path("wt"), p.path("elsewhere")).unwrap();
        p.run(&["release"])
            .success()
            .stdout(contains("folder is missing"));
        p.run(&["release", "PROJ-1"]).success();
        assert_eq!(p.releases(), 1);
        assert!(p.worktrees().contains("PROJ-1"), "left for the operator");
    }

    #[test]
    fn a_workspace_that_was_never_created_can_be_released() {
        let p = Project::new();
        p.edit_config("git fetch origin main", "git fetch origin missing");
        p.run(&["start", "PROJ-1"]).failure();
        p.run(&["release", "PROJ-1"]).success();
        p.assert_released();
    }

    #[test]
    fn release_keeps_what_it_cannot_identify_or_git_protects() {
        let p = finished();
        p.write("wt/PROJ-1~releasing/file", "unknown");
        p.refuse("PROJ-1~releasing exist");
        assert!(p.worktree_exists() && p.path(ASIDE).join("file").exists());
        std::fs::remove_dir_all(p.path(ASIDE)).unwrap();

        let path = p.path("wt/PROJ-1");
        let path = path.to_str().unwrap();
        p.git("repo", &["worktree", "lock", path]);
        p.refuse("locked");
        p.git("repo", &["worktree", "unlock", path]);

        p.git(".", &["clone", "-q", "origin.git", "module"]);
        let add = ["-c", "protocol.file.allow=always", "submodule", "add", "-q"];
        let module = p.path("module");
        let add = [&add[..], &[module.to_str().unwrap(), "module"]].concat();
        p.git("wt/PROJ-1", &add);
        p.commit("wt/PROJ-1", "submodule");
        p.git("wt/PROJ-1", &["push", "-q", "origin", "work/PROJ-1"]);
        p.refuse("submodules");
        assert!(p.worktree_exists());
    }

    #[test]
    fn an_interrupted_launch_without_its_folder_is_not_continued() {
        let p = Project::new();
        p.set_rex("fail", json!("before-run"));
        p.run(&["start", "PROJ-1"]).failure();
        p.set_rex("fail", Value::Null);
        std::fs::remove_dir_all(p.path("wt/PROJ-1")).unwrap();
        p.run(&["start", "PROJ-1"])
            .failure()
            .stderr(contains("clabby release PROJ-1"));
        assert!(p.panes().is_empty());
    }

    #[test]
    fn only_delivered_work_is_reported_as_blocked() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let blocked = "PROJ-1 was not released";
        p.set_rex("fail", json!("all"));
        let out = p.run(&["release"]).success();
        let out = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        assert!(!out.contains(blocked), "{out}");

        p.set_rex("fail", Value::Null);
        p.write("delivered.mjs", "");
        p.run(&["release"])
            .success()
            .stdout(contains(blocked).and(contains("pane is still open")));
        assert!(p.worktree_exists());
    }

    #[test]
    fn delivered_work_closes_the_pane_of_a_finished_agent_only() {
        let p = Project::new();
        p.run(&["start", "PROJ-1"]).success();
        let report = |records: Value| {
            let mut panes = p.panes();
            panes[0]["records"] = records;
            p.set_rex("blocks", json!(panes));
        };
        let kept = |reason: &str| {
            p.run(&["release"]).success().stdout(contains(reason));
            assert_eq!(p.panes().len(), 1, "{reason}");
            assert!(p.worktree_exists());
        };
        let done = json!([{"state": "done"}]);
        report(done.clone());
        p.run(&["release"]).success();
        assert_eq!(p.panes().len(), 1, "not delivered yet");

        p.write("delivered.mjs", "");
        for records in [
            json!([]),
            json!([{"state": "idle"}]),
            json!([{"state": "blocked", "kind": "question"}]),
            json!([{"state": "done"}, {"id": "sub", "state": "working"}]),
        ] {
            report(records);
            kept("pane is still open");
        }
        report(done);
        p.write("wt/PROJ-1/notes.txt", "unsaved");
        kept("notes.txt");
        // Naming an issue may abandon work, so its pane stays the operator's to close.
        p.refuse("pane is still open");

        std::fs::remove_file(p.path("wt/PROJ-1/notes.txt")).unwrap();
        p.run(&["release"])
            .success()
            .stdout(contains("Released PROJ-1"));
        assert!(p.panes().is_empty());
        p.assert_released();
    }
}
