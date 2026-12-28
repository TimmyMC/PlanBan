//! Random start and release sessions against the compiled program (`docs/testing.md`).
//!
//! Two issues, real Git repositories, the offline tracker and a fake Rex. Each session
//! mixes what the operator, an agent and Clabby do, and checks the four rules below after every step.
//! The file is also the `git` and `node` that Clabby runs, so that a session can kill
//! Clabby, or make a command fail, right before or after any of them. Files and folders can
//! be in use too, which on Windows keeps them from being moved or deleted.
//!
//! Without arguments it runs a few fixed sessions. `--minutes N` runs new ones for that
//! long, `--replay "STEPS"` runs one again and `--report DIR` writes what was found.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use assert_fs::TempDir;
use serde_json::{json, Value};

const LOST: &str = "no work is lost";
const OUTSIDE: &str = "nothing outside the workspace changes";
const TWO_AGENTS: &str = "an issue never has two agents";
const STUCK: &str = "an issue never gets stuck";

/// Normal CI runs one session of each kind, with a thread each: these, with crashes and
/// with each way that a folder can be in use, and a random one that is always the same.
const WRITTEN: [&str; 4] = [
    "start 1 killed after 5, start 1, close 1, start 1, close 1, release 1 killed after 5, release 1 failed before 5",
    "start 1, open 1, close 1, release 1, free 1, create 1, cleanup 1",
    "start 1, commit 1, deliver 1, enter 1, cleanup 1",
    "start 1, commit 1, push 1, close 1, release 1 locked, start 1",
];
const LENGTH: usize = 16;
const SHORTEN_FOR: Duration = Duration::from_secs(300);

/// What a session can do, how often, and what that means.
const VERBS: [(&str, usize, &str); 18] = [
    ("start", 7, "`clabby start`, which also reopens"),
    ("release", 5, "`clabby release` for the issue"),
    ("cleanup", 3, "`clabby release` for all delivered work"),
    ("close", 8, "close the agent's pane"),
    ("create", 1, "write a new file in the workspace"),
    ("edit", 1, "change a tracked file"),
    ("hide", 1, "change a file that git was told to hide"),
    ("ignore", 1, "write an ignored file that is not disposable"),
    (
        "build",
        2,
        "write to `target/`, with a link to a folder outside",
    ),
    ("commit", 3, "commit in the workspace"),
    ("push", 2, "push the workspace's branch"),
    (
        "deliver",
        3,
        "deliver the last commit and end the agent's turn",
    ),
    ("ready", 3, "make the issue ready in the tracker"),
    ("finish", 1, "make the issue done in the tracker"),
    (
        "occupy",
        1,
        "put the operator's own worktree in the issue's folder",
    ),
    ("open", 2, "keep a file in the workspace open"),
    ("enter", 2, "run a program in the workspace"),
    (
        "free",
        2,
        "close the files and end the programs that use the issue's folders",
    ),
];

const CONFIG: &str = r#"
[project]
name = "Random"
db_path = ".clabby/clabby.db"
worktrees_dir = "../wt"

[tracker]
fetch = "node ../tracker.mjs ../issues.json fetch"
push = "node ../tracker.mjs ../issues.json transition {{ key }} \"{{ status }}\""

[tracker.map]
items = "$"
key = "key"
summary = "fields.summary"
status = "fields.status.name"

[start]
from = "Ready"
claim = "In Progress"
check = "git --version"
refresh = "git fetch -q origin main"
base = "origin/main"
branch = "work/{{ key }}"
agent = "agent"
delivered = "node ../delivered.mjs{% for run in runs %} {{ run.head }}{% endfor %}"
disposable = ["target/"]

[start.launch]
agent = ["agent", "{{ key }}"]
"#;

// ---- steps ------------------------------------------------------------------

/// Written as `start 1 killed before 5`: the verb, the issue and the trouble.
#[derive(Clone)]
struct Step {
    verb: &'static str,
    issue: usize,
    /// Whether Clabby is `killed`, or only told that a command `failed`, right `before` or
    /// `after` the command with this number does its work. `locked` opens a file right after
    /// Git moves a workspace, so that deleting it fails. Empty for no trouble.
    trouble: String,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let text = format!("{} {} {}", self.verb, self.issue, self.trouble);
        f.write_str(text.trim_end())
    }
}

fn parse(text: &str) -> Option<Step> {
    let words: Vec<_> = text.split_whitespace().collect();
    let [verb, issue, trouble @ ..] = &words[..] else {
        return None;
    };
    let known = match trouble {
        [] | ["locked"] => true,
        ["killed" | "failed", "before" | "after", at] => at.parse::<usize>().is_ok(),
        _ => false,
    };
    known.then_some(Step {
        verb: VERBS.iter().find(|(name, ..)| name == verb)?.0,
        issue: issue.parse().ok().filter(|n| [1, 2].contains(n))?,
        trouble: trouble.join(" "),
    })
}

fn parse_all(steps: &str) -> Vec<Step> {
    let parsed = steps.split(',');
    parsed
        .map(|step| parse(step).unwrap_or_else(|| panic!("unknown step {step:?}")))
        .collect()
}

fn random_step(rng: &mut fastrand::Rng) -> Step {
    let weighted = VERBS.iter().flat_map(|(verb, n, _)| [*verb].repeat(*n));
    let verb = rng.choice(weighted.collect::<Vec<_>>()).unwrap();
    // About as many commands as Clabby runs for it.
    let commands = match verb {
        "start" => 16,
        "release" => 14,
        "cleanup" => 24,
        _ => 0,
    };
    let mut trouble = String::new();
    if commands > 0 && rng.u8(..5) < 2 {
        let what = if rng.u8(..4) > 0 { "killed" } else { "failed" };
        let when = if rng.bool() { "before" } else { "after" };
        trouble = format!("{what} {when} {}", rng.usize(1..=commands));
        if verb != "start" && rng.u8(..3) == 0 {
            trouble = "locked".to_owned();
        }
    }
    Step {
        verb,
        issue: rng.usize(1..=2),
        trouble,
    }
}

// ---- the commands that Clabby runs --------------------------------------------

struct Tools {
    /// Holds this program as `git` and `node`, for as long as this lives.
    _dir: TempDir,
    path: std::ffi::OsString,
    git: PathBuf,
    node: PathBuf,
}

impl Tools {
    fn new() -> Self {
        let path = std::env::var_os("PATH").unwrap();
        let real = |name: &str| {
            let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            let mut found = std::env::split_paths(&path).map(|dir| dir.join(&name));
            found
                .find(|file| file.is_file())
                .unwrap_or_else(|| panic!("{name} is not on PATH"))
        };
        let (git, node) = (real("git"), real("node"));
        let dir = TempDir::new().unwrap();
        for name in ["git", "node"] {
            let copy = dir
                .path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            std::fs::copy(std::env::current_exe().unwrap(), copy).unwrap();
        }
        let dirs = std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(&path));
        let path = std::env::join_paths(dirs).unwrap();
        Tools {
            _dir: dir,
            path,
            git,
            node,
        }
    }
}

/// Be `git` or `node` for Clabby: count the command, and cause the trouble if it is its turn.
fn stand_in(name: &str) -> ! {
    let control = PathBuf::from(std::env::var_os("SESSION_CONTROL").unwrap());
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(control.join("commands"));
    std::io::Write::write_all(&mut log.unwrap(), b".").unwrap();
    let count = std::fs::metadata(control.join("commands")).unwrap().len();
    let trouble = std::fs::read_to_string(control.join("trouble")).unwrap();
    let words: Vec<_> = trouble.split_whitespace().collect();
    let cause = |now: &str| {
        let [what, when, at] = words[..] else { return };
        if when != now || at != count.to_string() {
            return;
        }
        if what == "killed" {
            // The session kills Clabby and then removes this file.
            std::fs::write(control.join("reached"), "").unwrap();
            while control.join("reached").exists() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        eprintln!("this command was made to fail");
        std::process::exit(128);
    };
    cause("before");
    let mut args = std::env::args_os();
    args.next();
    let args: Vec<_> = args.collect();
    let real = std::env::var_os(format!("REAL_{}", name.to_uppercase())).unwrap();
    let status = Command::new(real).args(&args).status();
    let moved = args.windows(2).any(|two| two == ["worktree", "move"])
        && status.as_ref().is_ok_and(|status| status.success());
    if moved && words == ["locked"] {
        // The session opens a file in the new folder and then removes this one.
        let (writing, ready) = (control.join("moving"), control.join("moved"));
        std::fs::write(&writing, args.last().unwrap().to_str().unwrap()).unwrap();
        std::fs::rename(writing, &ready).unwrap();
        while ready.exists() {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    cause("after");
    std::process::exit(status.unwrap().code().unwrap_or(1));
}

// ---- a session ----------------------------------------------------------------

struct Broken {
    rule: &'static str,
    detail: String,
}

fn broken<T>(rule: &'static str, detail: impl Into<String>) -> Result<T, Broken> {
    let detail = detail.into();
    Err(Broken { rule, detail })
}

/// A program that uses a folder until this is dropped.
struct Hold {
    dir: String,
    program: Child,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let _ = self.program.kill();
        let _ = self.program.wait();
    }
}

/// Be that program: keep the file open, if one is given, until the session ends this.
fn hold(file: Option<&String>) {
    let mut options = std::fs::OpenOptions::new();
    // As most programs do: others may read and write it, but not move or delete it.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 3);
    let _file = file.map(|file| options.read(true).open(file).unwrap());
    println!();
    let _ = std::io::stdin().read_line(&mut String::new());
}

/// How often each action succeeded, was refused and was interrupted.
type Counts = BTreeMap<&'static str, [usize; 3]>;

/// Paths are relative to `tmp` and use `/`.
struct World<'a> {
    tools: &'a Tools,
    /// Before `tmp`, which can only be deleted once nothing uses it.
    holds: Vec<Hold>,
    tmp: TempDir,
    /// Whether each issue may have something to release.
    started: [bool; 2],
    /// Whether each issue's last start is known to have finished, so that a cleanup may
    /// release it.
    active: [bool; 2],
    /// Folders that a cleanup must remove once nothing uses them, unless they have new work.
    leaving: BTreeSet<String>,
    /// The folder that each issue's last agent opened in.
    workspaces: [Option<String>; 2],
    /// The operator's own worktrees.
    own: BTreeSet<String>,
    /// Uncommitted files that must survive, with their content.
    files: BTreeMap<String, String>,
    commits: Vec<String>,
    /// Makes every file and branch different.
    serial: usize,
    counts: Counts,
    /// Those that did something.
    steps: Vec<Step>,
}

/// If the test itself fails, say where.
impl Drop for World<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("The steps were: {}", list(&self.steps));
        }
    }
}

fn list(steps: &[Step]) -> String {
    let steps: Vec<_> = steps.iter().map(Step::to_string).collect();
    steps.join(", ")
}

fn key(issue: usize) -> String {
    format!("PROJ-{issue}")
}

/// Whether a folder or branch name was made for this issue: `PROJ-1`, `PROJ-1-2` or
/// `PROJ-1~releasing`.
fn is_for(name: &str, issue: usize) -> bool {
    let rest = name.strip_prefix(&key(issue));
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '~']))
}

impl<'a> World<'a> {
    fn new(tools: &'a Tools) -> Self {
        let w = World {
            tools,
            holds: Vec::new(),
            tmp: TempDir::new().unwrap(),
            started: [false; 2],
            active: [false; 2],
            leaving: BTreeSet::new(),
            workspaces: [None, None],
            own: BTreeSet::new(),
            files: BTreeMap::new(),
            commits: Vec::new(),
            serial: 0,
            counts: Counts::new(),
            steps: Vec::new(),
        };
        for dir in ["control", "outside", "repo"] {
            std::fs::create_dir(w.path(dir)).unwrap();
        }
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        for file in ["tracker.mjs", "fake-rex.mjs"] {
            std::fs::copy(fixtures.join(file), w.path(file)).unwrap();
        }
        let issue =
            |n| json!({"key": key(n), "fields": {"summary": "", "status": {"name": "Ready"}}});
        w.write("issues.json", &json!([issue(1), issue(2)]).to_string());
        w.write("rex.json", r#"{"blocks": []}"#);
        w.write("delivered", "");
        w.write(
            "delivered.mjs",
            "import { readFileSync } from 'node:fs';
            const done = readFileSync('../delivered', 'utf8').split('\\n');
            console.log(process.argv.slice(2).filter((head) => done.includes(head)).join(' '));",
        );
        w.write(
            "gitconfig",
            "[user]\nname = t\nemail = t@example.test\n[gc]\nauto = 0\n[maintenance]\nauto = false\n",
        );
        w.write("outside/keep.txt", "precious");
        w.git(".", &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        w.git("repo", &["init", "-q", "-b", "main"]);
        w.write("repo/clabby.toml", CONFIG);
        w.write("repo/.gitignore", ".clabby/\ntarget/\nignored.txt\n");
        w.write("repo/tracked.txt", "seed");
        w.write("repo/hidden.txt", "seed");
        w.git("repo", &["add", "-A"]);
        w.git("repo", &["commit", "-q", "-m", "seed"]);
        let origin = w.path("origin.git");
        w.git(
            "repo",
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        w.git("repo", &["push", "-q", "-u", "origin", "main"]);
        w
    }

    fn path(&self, rel: &str) -> PathBuf {
        // Joined piece by piece, because `mklink` takes no forward slashes.
        rel.split('/')
            .fold(self.tmp.path().to_owned(), |path, part| path.join(part))
    }

    fn write(&self, rel: &str, text: &str) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.path(rel)).unwrap()
    }

    fn json(&self, rel: &str) -> Value {
        serde_json::from_str(&self.read(rel)).unwrap()
    }

    /// Run a command that is not Clabby's.
    fn git(&self, dir: &str, args: &[&str]) -> String {
        let mut command = Command::new(&self.tools.git);
        command.args(args).current_dir(self.path(dir));
        let out = self.isolated(&mut command).output().unwrap();
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {error}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// Keep the settings of this computer out of the session.
    fn isolated<'c>(&self, command: &'c mut Command) -> &'c mut Command {
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.path("gitconfig"))
    }

    fn set_status(&self, issue: usize, status: &str) {
        let mut issues = self.json("issues.json");
        issues[issue - 1]["fields"]["status"]["name"] = json!(status);
        self.write("issues.json", &issues.to_string());
    }

    fn panes(&self, issue: usize) -> Vec<Value> {
        let state = self.json("rex.json");
        let panes = state["blocks"].as_array().unwrap().iter();
        let own = panes.filter(|pane| pane["argv"][1] == key(issue));
        own.cloned().collect()
    }

    /// Change or, with `None`, close the panes of an issue.
    fn set_panes(&self, issue: usize, records: Option<Value>) {
        let mut state = self.json("rex.json");
        let panes = state["blocks"].as_array_mut().unwrap();
        match records {
            None => panes.retain(|pane| pane["argv"][1] != key(issue)),
            Some(records) => panes
                .iter_mut()
                .filter(|pane| pane["argv"][1] == key(issue))
                .for_each(|pane| pane["records"] = records.clone()),
        }
        self.write("rex.json", &state.to_string());
    }

    /// The issue's workspace, if it exists.
    fn workspace(&self, issue: usize) -> Option<String> {
        let dir = self.workspaces[issue - 1].clone()?;
        let there = !self.own.contains(&dir) && self.path(&dir).join(".git").exists();
        there.then_some(dir)
    }

    /// The folders of an issue that something uses.
    fn held(&self, issue: usize) -> impl Iterator<Item = &str> {
        let dirs = self.holds.iter().map(|hold| hold.dir.as_str());
        dirs.filter(move |dir| is_for(dir.trim_start_matches("wt/"), issue))
    }

    /// Start a program that runs in this folder, or that only has a file in it open.
    fn hold(&mut self, dir: String, only_file: bool) {
        let path = self.path(&dir);
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.arg("--hold");
        if only_file {
            command.arg(path.join("tracked.txt"));
        } else {
            command.current_dir(path);
        }
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut program = command.spawn().unwrap();
        // Once it answers, it surely uses the folder.
        std::io::Read::read_exact(program.stdout.as_mut().unwrap(), &mut [0]).unwrap();
        self.holds.push(Hold { dir, program });
    }

    fn applies(&self, step: &Step) -> bool {
        match step.verb {
            "start" | "ready" | "finish" => true,
            "release" => self.started[step.issue - 1],
            "cleanup" => self.started.contains(&true),
            "close" => !self.panes(step.issue).is_empty(),
            "free" => self.held(step.issue).next().is_some(),
            "occupy" => !self.path(&format!("wt/{}", key(step.issue))).exists(),
            _ => self.workspace(step.issue).is_some(),
        }
    }

    fn perform(&mut self, step: &Step) -> Result<(), Broken> {
        let issue = step.issue;
        self.serial += 1;
        match step.verb {
            "start" | "release" => {
                return self
                    .clabby(&[step.verb, &key(issue)], &step.trouble)
                    .map(drop)
            }
            "cleanup" => return self.clabby(&["release"], &step.trouble).map(drop),
            "close" => self.set_panes(issue, None),
            "ready" => self.set_status(issue, "Ready"),
            "finish" => self.set_status(issue, "Done"),
            "occupy" => {
                let dir = format!("wt/{}", key(issue));
                let (branch, path) = (format!("own-{}", self.serial), self.path(&dir));
                let add = ["worktree", "add", "-q", "-b", &branch];
                let add = [&add[..], &[path.to_str().unwrap(), "origin/main"]].concat();
                self.git("repo", &add);
                self.own.insert(dir);
            }
            "open" => self.hold(self.workspace(issue).unwrap(), true),
            "enter" => self.hold(self.workspace(issue).unwrap(), false),
            "free" => self
                .holds
                .retain(|hold| !is_for(hold.dir.trim_start_matches("wt/"), issue)),
            _ => self.work(step.verb, &self.workspace(issue).unwrap(), issue),
        }
        self.counts.entry(step.verb).or_default()[0] += 1;
        Ok(())
    }

    /// What an agent does in its workspace.
    fn work(&mut self, verb: &str, dir: &str, issue: usize) {
        match verb {
            "create" => self.save(dir, &format!("new-{}.txt", self.serial)),
            "edit" => self.save(dir, "tracked.txt"),
            "ignore" => self.save(dir, "ignored.txt"),
            "hide" => {
                self.git(dir, &["update-index", "--skip-worktree", "hidden.txt"]);
                self.save(dir, "hidden.txt");
            }
            "build" => {
                self.write(&format!("{dir}/target/app"), "output");
                let link = self.path(&format!("{dir}/target/link"));
                if !link.exists() {
                    link_to(&self.path("outside"), &link);
                }
            }
            "commit" => {
                self.git(dir, &["add", "-A"]);
                let message = format!("work {}", self.serial);
                self.git(dir, &["commit", "-q", "--allow-empty", "-m", &message]);
                self.commits.push(self.git(dir, &["rev-parse", "HEAD"]));
                let own = format!("{dir}/");
                let left_out = |file: &str| file == "ignored.txt" || file == "hidden.txt";
                self.files
                    .retain(|path, _| path.strip_prefix(&own).is_none_or(left_out));
            }
            "push" => {
                self.git(dir, &["push", "-q", "origin", "HEAD"]);
            }
            "deliver" => {
                let head = self.git(dir, &["rev-parse", "HEAD"]);
                self.write("delivered", &format!("{}{head}\n", self.read("delivered")));
                self.set_panes(issue, Some(json!([{"state": "done"}])));
            }
            _ => unreachable!("{verb}"),
        }
    }

    /// Write a file that must not be lost.
    fn save(&mut self, dir: &str, file: &str) {
        let (path, text) = (format!("{dir}/{file}"), format!("draft {}", self.serial));
        self.write(&path, &text);
        self.files.insert(path, text);
    }

    /// Run Clabby and check the rules. Returns whether it did what it was asked, and its output.
    fn clabby(&mut self, args: &[&str], trouble: &str) -> Result<(bool, String), Broken> {
        // Without an issue it may release both.
        let named = args.get(1).copied();
        let issues: Vec<_> = [1, 2]
            .into_iter()
            .filter(|n| named.is_none_or(|k| k == key(*n)))
            .collect();
        let had_workspace = self.workspace(issues[0]).is_some();
        let before = self.outside(&issues);

        self.write("control/trouble", trouble);
        self.write("control/commands", "");
        let output = std::fs::File::create(self.path("control/output")).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_clabby"));
        command
            .args(args)
            .current_dir(self.path("repo"))
            .env("PATH", &self.tools.path)
            .env("SESSION_CONTROL", self.path("control"))
            .env("REAL_GIT", &self.tools.git)
            .env("REAL_NODE", &self.tools.node)
            .env("CLABBY_REX", "node ../fake-rex.mjs")
            .env("REX_BLOCK", "block:board")
            .stdin(Stdio::null())
            .stderr(output.try_clone().unwrap())
            .stdout(output);
        let mut child = self.isolated(&mut command).spawn().unwrap();
        let reached = self.path("control/reached");
        let moved = self.path("control/moved");
        let began = Instant::now();
        let mut killed = false;
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if reached.exists() {
                killed = true;
                child.kill().unwrap();
                child.wait().unwrap();
                std::fs::remove_file(&reached).unwrap();
            }
            if let Ok(dir) = std::fs::read_to_string(&moved) {
                let name = Path::new(&dir).file_name().unwrap().to_str().unwrap();
                self.hold(format!("wt/{name}"), true);
                self.counts.entry("locked").or_default()[0] += 1;
                let issue = if is_for(name, 1) { 1 } else { 2 };
                if self.active[issue - 1] {
                    let name = name.trim_end_matches("~releasing");
                    self.leaving.insert(format!("wt/{name}"));
                }
                std::fs::remove_file(&moved).unwrap();
            }
            assert!(
                began.elapsed() < Duration::from_secs(120),
                "clabby {args:?} hangs"
            );
            std::thread::sleep(Duration::from_millis(2));
        };
        let output = self.read("control/output");
        let done = status.success()
            && ["Started", "Reopened", "Released"]
                .iter()
                .any(|word| output.contains(word));
        let action = match args {
            ["start", _] if output.contains("eopened") || killed && had_workspace => "reopen",
            ["start", _] => "start",
            ["release"] => "cleanup",
            _ => "release",
        };
        let result = if killed { 2 } else { usize::from(!done) };
        self.counts.entry(action).or_default()[result] += 1;
        for issue in &issues {
            let started = &mut self.started[issue - 1];
            let released = output.contains(&format!("Released {}", key(*issue)));
            *started = args[0] == "start" || *started && !released;
            let active = &mut self.active[issue - 1];
            if args[0] == "start" {
                *active = done || *active && trouble.is_empty();
            } else if released {
                *active = false;
                self.leaving.extend(self.workspaces[issue - 1].clone());
            }
        }
        let mut leaving = std::mem::take(&mut self.leaving);
        leaving
            .retain(|dir| !self.own.contains(dir) && self.path(dir).exists() || self.is_aside(dir));
        self.leaving = leaving;

        for issue in [1, 2] {
            if let Some(cwd) = self
                .panes(issue)
                .last()
                .and_then(|pane| pane["cwd"].as_str())
            {
                let name = Path::new(cwd).file_name().unwrap().to_str().unwrap();
                self.workspaces[issue - 1] = Some(format!("wt/{name}"));
            }
        }
        self.check(&before, &self.outside(&issues))
            .map_err(|Broken { rule, detail }| Broken {
                rule,
                detail: format!("{detail}, after `clabby {}`:\n{output}", args.join(" ")),
            })?;
        if done && args[0] == "start" && self.panes(issues[0]).is_empty() {
            return broken(STUCK, format!("no agent is open after:\n{output}"));
        }
        Ok((done, output))
    }

    fn is_aside(&self, dir: &str) -> bool {
        self.path(&format!("{dir}~releasing")).exists()
    }

    /// Whether a released folder got work since that is nowhere else.
    fn has_new_work(&self, dir: &str) -> bool {
        let own = format!("{dir}/");
        if self.files.keys().any(|file| file.starts_with(&own)) {
            return true;
        }
        if !self.path(dir).join(".git").exists() {
            return false;
        }
        let head = self.git(dir, &["rev-parse", "HEAD"]);
        let remote = self.git(dir, &["branch", "-r", "--contains", &head]);
        remote.is_empty() && !self.read("delivered").contains(&head)
    }

    /// Every file and link that a command about these issues must leave alone.
    fn outside(&self, issues: &[usize]) -> BTreeMap<String, String> {
        let mut found = BTreeMap::new();
        let mut dirs: Vec<String> = ["outside", "repo", "wt", "origin.git/refs"]
            .map(Into::into)
            .into();
        while let Some(dir) = dirs.pop() {
            let Ok(entries) = std::fs::read_dir(self.path(&dir)) else {
                continue; // `wt` appears with the first workspace
            };
            for entry in entries {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                let path = format!("{dir}/{name}");
                let theirs = ["wt", "repo/.git/refs/heads/work"].contains(&dir.as_str())
                    && issues.iter().any(|issue| is_for(&name, *issue))
                    && !self.own.contains(&path);
                // Of git's own files, only what is checked out and the branches.
                let internal = path == "repo/.clabby"
                    || dir == "repo/.git" && !["HEAD", "refs"].contains(&name.as_str())
                    || dir == "repo/.git/refs" && name != "heads";
                if theirs || internal {
                    continue;
                }
                let kind = entry.file_type().unwrap();
                if kind.is_dir() {
                    dirs.push(path);
                } else if kind.is_symlink() {
                    found.insert(path, "a link".to_owned());
                } else {
                    let text = std::fs::read(entry.path()).unwrap();
                    found.insert(path, String::from_utf8_lossy(&text).into_owned());
                }
            }
        }
        found
    }

    fn check(
        &self,
        before: &BTreeMap<String, String>,
        after: &BTreeMap<String, String>,
    ) -> Result<(), Broken> {
        for (path, text) in &self.files {
            if std::fs::read_to_string(self.path(path)).ok().as_ref() != Some(text) {
                return broken(
                    LOST,
                    format!("the uncommitted file {path} is gone or changed"),
                );
            }
        }
        let known = self.git("repo", &["rev-list", "--all"]);
        let known: HashSet<_> = known.lines().collect();
        if let Some(commit) = self.commits.iter().find(|c| !known.contains(c.as_str())) {
            return broken(LOST, format!("no branch has commit {commit} any more"));
        }
        let paths: BTreeSet<_> = before.keys().chain(after.keys()).collect();
        if let Some(path) = paths.into_iter().find(|p| before.get(*p) != after.get(*p)) {
            return broken(OUTSIDE, format!("{path} was added, changed or removed"));
        }
        let workspaces = [1, 2].into_iter().filter_map(|issue| self.workspace(issue));
        for dir in self.own.iter().cloned().chain(workspaces) {
            let link = self.read(&format!("{dir}/.git"));
            let registration = Path::new(link.trim_start_matches("gitdir: ").trim());
            if !registration.join("HEAD").exists() {
                let rule = if self.own.contains(&dir) {
                    OUTSIDE
                } else {
                    LOST
                };
                return broken(rule, format!("git no longer knows the worktree {dir}"));
            }
        }
        for issue in [1, 2] {
            let agents = self.panes(issue).len();
            let dir = self.workspaces[issue - 1].as_ref();
            if let Some(dir) = dir.filter(|dir| agents > 0 && self.own.contains(*dir)) {
                return broken(OUTSIDE, format!("an agent works in the operator's {dir}"));
            }
            if agents > 1 {
                return broken(TWO_AGENTS, format!("{} has {agents} agents", key(issue)));
            }
        }
        Ok(())
    }

    /// Fix every problem outside Clabby and commit all work. Then each issue must be free
    /// to release and start again.
    fn settle(&mut self) -> Result<(), Broken> {
        // Clabby rightly asks the operator which of the two folders is theirs.
        let blocking = self.own.iter().filter(|dir| self.is_aside(dir));
        let blocking: Vec<_> = blocking.cloned().collect();
        for dir in blocking {
            let path = self.path(&dir);
            self.git("repo", &["worktree", "remove", path.to_str().unwrap()]);
            self.own.remove(&dir);
        }
        for issue in [1, 2] {
            self.serial += 1;
            self.set_panes(issue, None);
            if let Some(dir) = self.workspace(issue) {
                self.git(&dir, &["update-index", "--no-skip-worktree", "hidden.txt"]);
                let _ = std::fs::remove_file(self.path(&format!("{dir}/ignored.txt")));
                self.work("commit", &dir, issue);
                self.work("push", &dir, issue);
                self.files
                    .retain(|path, _| !path.starts_with(&format!("{dir}/")));
            }
        }
        // A folder in use holds nothing back either, unless deleting it has already begun.
        for issue in [1, 2] {
            let held: Vec<_> = self.held(issue).collect();
            if !held.is_empty() && !held.iter().any(|dir| dir.ends_with("~releasing")) {
                self.renew(issue)?;
                self.set_panes(issue, None);
            }
        }
        self.holds.clear();
        self.clean_up()?;
        for issue in [1, 2] {
            self.renew(issue)?;
        }
        Ok(())
    }

    /// Release an issue and start it again.
    fn renew(&mut self, issue: usize) -> Result<(), Broken> {
        self.eventually("release", issue)?;
        self.set_status(issue, "Ready");
        self.eventually("start", issue)
    }

    /// Now that nothing uses them, a cleanup must remove the folders it left. Repeated for
    /// the same reason as in [`Self::eventually`].
    fn clean_up(&mut self) -> Result<(), Broken> {
        let mut answer = String::new();
        for attempt in 0..5 {
            let left = self.leaving.iter().find(|dir| !self.has_new_work(dir));
            let Some(left) = left.cloned() else {
                return Ok(());
            };
            if attempt == 4 {
                let detail = format!("{left} was released and is free, but stays:\n{answer}");
                return broken(STUCK, detail);
            }
            if attempt > 0 {
                std::thread::sleep(Duration::from_secs(1));
            }
            (_, answer) = self.clabby(&["release"], "")?;
        }
        unreachable!()
    }

    /// Release or start an issue that nothing holds back. Repeats a refusal, because a virus
    /// scanner can keep a file in use for a moment and a busy computer can be slow to answer.
    fn eventually(&mut self, verb: &str, issue: usize) -> Result<(), Broken> {
        let mut answer = String::new();
        for _ in 0..5 {
            let (done, output) = self.clabby(&[verb, &key(issue)], "")?;
            if done || output.contains("no workspace to release") {
                return Ok(());
            }
            answer = output;
            std::thread::sleep(Duration::from_secs(1));
        }
        broken(
            STUCK,
            format!("`clabby {verb} {}` keeps failing:\n{answer}", key(issue)),
        )
    }
}

fn link_to(target: &Path, link: &Path) {
    #[cfg(windows)]
    {
        let mut command = Command::new("cmd");
        command.args(["/C", "mklink", "/J"]).arg(link).arg(target);
        assert!(command.output().unwrap().status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
}

struct Session {
    steps: Vec<Step>,
    broken: Option<Broken>,
    counts: Counts,
}

/// Run the steps that `next` gives until it stops or a rule breaks. `None` if the test
/// itself failed, which says nothing about Clabby.
fn session(tools: &Tools, mut next: impl FnMut(&World) -> Option<Step>) -> Option<Session> {
    let run = || {
        let mut world = World::new(tools);
        let mut result = Ok(());
        while let (Ok(()), Some(step)) = (&result, next(&world)) {
            world.steps.push(step.clone());
            result = world.perform(&step);
        }
        // Before settling, which always starts and releases.
        let counts = std::mem::take(&mut world.counts);
        let result = result.and_then(|()| world.settle());
        Session {
            steps: std::mem::take(&mut world.steps),
            broken: result.err(),
            counts,
        }
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).ok()
}

fn random(tools: &Tools, seed: u64) -> Option<Session> {
    let mut rng = fastrand::Rng::with_seed(seed);
    let mut left = LENGTH;
    session(tools, |world| {
        left = left.checked_sub(1)?;
        std::iter::repeat_with(|| random_step(&mut rng)).find(|step| world.applies(step))
    })
}

fn replay(tools: &Tools, steps: &[Step]) -> Option<Session> {
    let mut steps = steps.iter();
    session(tools, |world| {
        steps.find(|step| world.applies(step)).cloned()
    })
}

// ---- failures -----------------------------------------------------------------

/// The fewest steps found that still break the same rule, or `None` if it doesn't repeat.
fn shorten(tools: &Tools, steps: &[Step], rule: &str) -> Option<Session> {
    let again = |steps: &[Step]| {
        let session = replay(tools, steps)?;
        let same = session.broken.as_ref().is_some_and(|b| b.rule == rule);
        same.then_some(session)
    };
    let began = Instant::now();
    let mut best = again(steps)?;
    let mut size = best.steps.len().div_ceil(2);
    let (mut at, mut shorter) = (0, false);
    while began.elapsed() < SHORTEN_FOR && size > 0 {
        if at >= best.steps.len() {
            // Once single steps make no difference, it is done.
            size = if shorter { size } else { size / 2 };
            (at, shorter) = (0, false);
            continue;
        }
        let mut fewer = best.steps.clone();
        fewer.drain(at..(at + size).min(fewer.len()));
        match again(&fewer) {
            Some(session) => (best, shorter) = (session, true),
            None => at += size,
        }
    }
    Some(best)
}

fn describe(session: &Session, repeats: bool) -> String {
    let broken = session.broken.as_ref().unwrap();
    let mut text = format!("Random sessions broke a rule: {}\n\n", broken.rule);
    if !repeats {
        text +=
            "**It did not repeat** when the same steps ran again, so these were not shortened.\n\n";
    }
    writeln!(text, "~~~text\n{}\n~~~\n\n## Steps\n", broken.detail.trim()).unwrap();
    for step in &session.steps {
        writeln!(text, "1. {step}").unwrap();
    }
    text += "\nThe number is the issue. `killed` ends Clabby right before or after the command with that number, \
             and `failed` makes the command fail. `locked` opens a file right after Git moves the \
             workspace. At the end all panes close, all work is committed and pushed, and each \
             issue is released and started again, first while its folder is still in use.\n\n";
    for (verb, _, meaning) in VERBS {
        if session.steps.iter().any(|step| step.verb == verb) {
            writeln!(text, "- `{verb}`: {meaning}").unwrap();
        }
    }
    let steps = list(&session.steps);
    writeln!(
        text,
        "\n## Replay\n\n~~~sh\ncargo test -p clabby --test random_sessions -- --replay \"{steps}\"\n~~~"
    )
    .unwrap();
    text
}

fn summary(sessions: u64, counts: &Counts) -> String {
    let mut text = format!(
        "{sessions} sessions ran.\n\n\
         | Action | Succeeded | Refused or nothing to do | Interrupted |\n| --- | ---: | ---: | ---: |\n"
    );
    for (action, [done, refused, interrupted]) in counts {
        writeln!(text, "| {action} | {done} | {refused} | {interrupted} |").unwrap();
    }
    text
}

fn main() -> ExitCode {
    let me = std::env::current_exe().unwrap();
    if let Some(name @ ("git" | "node")) = me.file_stem().and_then(|name| name.to_str()) {
        stand_in(name);
    }
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "--hold") {
        hold(args.get(2));
        return ExitCode::SUCCESS;
    }
    let option = |name: &str| {
        let at = args.iter().position(|arg| arg == name)?;
        Some(
            args.get(at + 1)
                .unwrap_or_else(|| panic!("{name} needs a value")),
        )
    };
    let minutes: Option<u64> = option("--minutes").map(|n| n.parse().unwrap());
    let steps = option("--replay");
    // nextest only runs what is listed here. It asks a second time for the ignored tests.
    if args.iter().any(|arg| arg == "--list") {
        if !args.iter().any(|arg| arg == "--ignored") {
            println!("random_sessions: test");
        }
        return ExitCode::SUCCESS;
    }
    // `cargo test NAME` passes the name to every test program.
    if args
        .get(1)
        .is_some_and(|name| !name.starts_with('-') && !"random_sessions".contains(name.as_str()))
    {
        return ExitCode::SUCCESS;
    }

    let tools = Tools::new();
    if let Some(steps) = steps {
        let Some(session) = replay(&tools, &parse_all(steps)) else {
            return ExitCode::FAILURE;
        };
        if session.broken.is_some() {
            println!("{}", describe(&session, true));
            return ExitCode::FAILURE;
        }
        println!("No rule was broken.");
        return ExitCode::SUCCESS;
    }

    // If even this fails, the setup is at fault and there is nothing to report.
    if replay(&tools, &[]).is_none_or(|session| session.broken.is_some()) {
        println!("Releasing and starting without any trouble fails. Is this computer set up?");
        return ExitCode::FAILURE;
    }

    let deadline = minutes.map(|n| Instant::now() + Duration::from_secs(n * 60));
    let threads = match minutes {
        Some(_) => std::thread::available_parallelism().unwrap().get() as u64,
        None => WRITTEN.len() as u64 + 1,
    };
    let sessions = AtomicU64::new(0);
    let faults = AtomicU64::new(0);
    let counts = Mutex::new(Counts::new());
    // The first failure of each rule. The others keep being checked.
    let failures = Mutex::new(BTreeMap::new());
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let (tools, sessions, faults) = (&tools, &sessions, &faults);
            let (counts, failures) = (&counts, &failures);
            scope.spawn(move || loop {
                let session = match (deadline, WRITTEN.get(thread as usize)) {
                    (Some(_), _) => random(tools, fastrand::u64(..)),
                    (None, Some(steps)) => replay(tools, &parse_all(steps)),
                    (None, None) => random(tools, thread),
                };
                if let Some(session) = session {
                    sessions.fetch_add(1, Ordering::Relaxed);
                    for (action, more) in &session.counts {
                        let mut counts = counts.lock().unwrap();
                        let total = counts.entry(action).or_default();
                        (0..3).for_each(|n| total[n] += more[n]);
                    }
                    if let Some(rule) = session.broken.as_ref().map(|b| b.rule) {
                        failures.lock().unwrap().entry(rule).or_insert(session);
                    }
                } else {
                    faults.fetch_add(1, Ordering::Relaxed);
                }
                if deadline.is_none_or(|deadline| Instant::now() > deadline) {
                    break;
                }
            });
        }
    });

    let counts = counts.into_inner().unwrap();
    let summary = summary(sessions.into_inner(), &counts);
    println!("{summary}");
    let report = option("--report").map(PathBuf::from);
    let write = |name: &str, text: &str| {
        if let Some(dir) = &report {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join(name), text).unwrap();
        }
    };
    write("summary.md", &summary);
    let failures = failures.into_inner().unwrap();
    for (n, (rule, session)) in failures.iter().enumerate() {
        let short = shorten(&tools, &session.steps, rule);
        let text = describe(short.as_ref().unwrap_or(session), short.is_some());
        println!("{text}");
        write(&format!("failure-{n}.md"), &text);
    }
    let actions = VERBS
        .iter()
        .map(|(verb, ..)| *verb)
        .chain(["reopen", "locked"]);
    let never: Vec<_> = actions
        .filter(|a| counts.get(a).is_none_or(|c| c[0] == 0))
        .collect();
    let idle = minutes.is_some() && !never.is_empty();
    if idle {
        println!("These actions never succeeded, so the sessions test too little: {never:?}");
    }
    let faults = faults.into_inner();
    if faults > 0 {
        println!("The test itself failed in {faults} sessions; see the errors above.");
    }
    if idle || faults > 0 || !failures.is_empty() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
