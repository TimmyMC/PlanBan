//! Managed starts: claim an issue, give it a workspace, and later release it.
//!
//! The run is saved before each external effect, so a repeated call continues an
//! interrupted start rather than duplicating it (§2). Opening the agent's terminal
//! belongs to the driver (§7): it calls [`prepare`], launches the returned argument
//! list, then [`launched`].

use std::collections::{HashMap, HashSet};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::config::{Config, RefineConfig, StartConfig};
use crate::db::{Db, NewSession};
use crate::events::EventBus;
use crate::model::{Run, RunState, SessionKind, SessionStatus};
use crate::{git, runner, sync, template, Error, Result};

pub enum Prepared {
    /// The issue already has a recorded agent.
    Running(Run),
    /// The workspace is ready for `argv` to be launched in it.
    Launch { run: Run, argv: Vec<String> },
}

/// How far the review of a run's work has come, in the configured command's words.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Review {
    pub text: String,
    /// Whether the operator has to act on it.
    pub attention: bool,
    /// Whether an agent that still works can take care of it, so that the operator need not yet.
    #[serde(default)]
    pub fixable: bool,
    /// `RRGGBB` to mark it with. The engine gives it no meaning and does not check it.
    #[serde(default)]
    pub color: Option<String>,
}

/// How long the review and next commands may take.
const READ_LIMIT: Duration = Duration::from_secs(30);

/// Serialize starts and releases across processes. Held until the file is dropped;
/// the operating system frees it if the process dies.
pub fn lock(config: &Config) -> Result<File> {
    let file = File::create(config.db_file().with_extension("start.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(Error::other(
            "another start or release is in progress; try again when it finishes",
        )),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

fn settings(config: &Config) -> Result<&StartConfig> {
    let missing = || Error::config("[start] is not configured; cannot start or release issues");
    config.start.as_ref().ok_or_else(missing)
}

/// Keys become path, branch and command text, so allow only plain characters.
fn check_key(key: &str) -> Result<()> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let starts_plain = key.starts_with(|c: char| c.is_ascii_alphanumeric());
    if starts_plain && key.chars().all(plain) && !key.contains("..") && !key.ends_with('.') {
        return Ok(());
    }
    Err(Error::other(format!(
        "issue key {key:?} is not safe to use in a path"
    )))
}

fn context(run: &Run) -> Value {
    json!({
        "key": run.issue_key,
        "branch": run.branch,
        "worktree_path": run.worktree_path,
    })
}

/// Run a configured command from the repository, turning failure into an error.
async fn command(config: &Config, what: &str, template: &str, ctx: &Value) -> Result<()> {
    let line = template::render(template, ctx)?;
    let out = runner::run_capture(&line, Some(&config.repo_dir())).await?;
    if out.success() {
        return Ok(());
    }
    Err(Error::command(format!("{what}: {}", out.detail())))
}

#[derive(Debug, Deserialize)]
pub struct Wait {
    pub summary: String,
    pub detail: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct Selection {
    pub key: Option<String>,
    pub waiting: HashMap<String, Wait>,
}

/// The next automatic start and the reasons other issues have to wait.
pub async fn next(config: &Config, running: &[Run]) -> Result<Selection> {
    let Some(start) = &config.start else {
        return Ok(Selection::default());
    };
    let Some(next) = &start.next else {
        return Ok(Selection::default());
    };
    let full = running.len() >= start.max_parallel;
    if full && !start.next_report {
        return Ok(Selection::default());
    }
    let running: Vec<_> = running.iter().map(context).collect();
    let line = template::render(next, &json!({ "running": running, "full": full }))?;
    let out = runner::run_capture_within(&line, Some(&config.repo_dir()), READ_LIMIT).await?;
    if !out.success() {
        return Err(Error::command(out.stderr.trim()));
    }
    let mut selection = if start.next_report {
        serde_json::from_str(&out.stdout)?
    } else {
        let key = out.stdout.trim();
        Selection {
            key: (!key.is_empty()).then(|| key.to_owned()),
            ..Selection::default()
        }
    };
    if full {
        selection.key = None;
    } else if let Some(key) = &selection.key {
        check_key(key)?;
    }
    Ok(selection)
}

/// The command that refines an issue with the operator, or a new idea without a key, and
/// the directory to run it in. Without an agent it uses the default of a start. Changes nothing.
/// Call [`check_refinable`] first for an issue that takes part in the workflow.
pub fn refine(
    config: &Config,
    key: Option<&str>,
    agent: Option<&str>,
) -> Result<(PathBuf, Vec<String>)> {
    let refine = refining(config)?;
    let (table, launch) = match key {
        Some(key) => {
            check_key(key)?;
            ("refine.launch", &refine.launch)
        }
        None => ("refine.idea", &refine.idea),
    };
    let default = || config.start.as_ref().map(|start| start.agent.as_str());
    let agent = agent.or_else(default).ok_or_else(|| {
        Error::config("no agent is chosen to refine with; set `agent` in [start]")
    })?;
    let argv = argv(table, launch, agent, &json!({ "key": key }))?;
    // Absolute, because the terminal does not share this process's directory.
    let cwd = std::path::absolute(config.root_dir.join(&refine.cwd))?;
    Ok((cwd, argv))
}

fn refining(config: &Config) -> Result<&RefineConfig> {
    let missing = || Error::config("[refine] is not configured; cannot refine issues");
    config.refine.as_ref().ok_or_else(missing)
}

/// Whether the workflow allows refining this issue from the status it has.
pub async fn check_refinable(db: &Db, config: &Config, key: &str) -> Result<()> {
    let from = &refining(config)?.from;
    check_key(key)?;
    let issue = db.get_issue(key).await?;
    let issue = issue.ok_or_else(|| Error::not_found(format!("unknown issue '{key}'")))?;
    let status = issue.local_status;
    if !from.contains(&status) {
        let from = from.join("', '");
        return Err(Error::other(format!(
            "{key} is '{status}'; only '{from}' issues can be refined"
        )));
    }
    Ok(())
}

/// Claim the issue and create its workspace, continuing any interrupted attempt.
/// Call with [`lock`] held.
pub async fn prepare(
    db: &Db,
    config: &Config,
    bus: &EventBus,
    key: &str,
    agent: Option<&str>,
) -> Result<Prepared> {
    let start = settings(config)?;
    check_key(key)?;

    // Decide from the tracker as it is now, never from the cache.
    let began = Utc::now();
    sync::sync(db, config, bus).await?;
    let issue = db.get_issue(key).await?;
    let issue = issue
        .filter(|i| i.last_synced.is_some_and(|seen| seen >= began))
        .ok_or_else(|| Error::not_found("the tracker did not return it"))?;
    let status = issue.tracker_status.as_str();

    let mut run = match db.open_run(key).await? {
        Some(run) if run.state == RunState::Active => return Ok(Prepared::Running(run)),
        Some(run) if run.state == RunState::Claiming && status == start.claim => {
            return Err(Error::other(format!(
                "it is '{status}', but an earlier start never confirmed the claim was \
                 Clabby's. Check the tracker, then run `clabby release {key}` to discard it"
            )));
        }
        Some(run) if run.is_requeued() => return Ok(Prepared::Running(run)),
        Some(run) if run.state != RunState::Claiming && status != start.claim => {
            return Err(moved(status));
        }
        existing => {
            if existing
                .as_ref()
                .is_none_or(|r| r.state == RunState::Claiming)
            {
                if status != start.from {
                    return Err(Error::other(format!(
                        "it is '{status}'; only '{}' issues can be started",
                        start.from
                    )));
                }
                check_eligible(config, start, key).await?;
            }
            match existing {
                Some(run) => run,
                None => new_run(db, config, start, key, agent).await?,
            }
        }
    };
    // Resolve the agent before any effect; a resumed run keeps its original one.
    let argv = start_argv(start, &run)?;
    if run.state == RunState::Launching {
        check_workspace(config, &run).await?;
    }

    if run.state == RunState::Claiming {
        sync::push_status(db, config, key, &start.claim).await?;
        run.state = RunState::Claimed;
        db.update_run(&run).await?;
    }
    if run.state == RunState::Claimed {
        create_workspace(db, config, start, &mut run).await?;
    }
    Ok(Prepared::Launch { run, argv })
}

async fn check_eligible(config: &Config, start: &StartConfig, key: &str) -> Result<()> {
    command(
        config,
        "it is not eligible",
        &start.check,
        &json!({ "key": key }),
    )
    .await
}

/// Record loss of the previous claim before any attempt to acquire another.
/// The caller holds the start lock and has confirmed the pane is gone.
pub async fn requeue(db: &Db, run: &mut Run) -> Result<()> {
    if run.state == RunState::Active {
        run.state = RunState::Claiming;
        db.update_run(run).await?;
    }
    Ok(())
}

/// Check that a run whose terminal is gone can continue where it stopped, and return
/// the command to launch in its workspace. Call after [`prepare`], with [`lock`] held.
pub async fn reopen(db: &Db, config: &Config, run: &mut Run) -> Result<Vec<String>> {
    let start = settings(config)?;
    let issue = db.get_issue(&run.issue_key).await?;
    let status = issue.map(|i| i.tracker_status).unwrap_or_default();
    if status != start.from && (status != start.claim || run.is_requeued()) {
        return Err(moved(&status));
    }
    check_workspace(config, run).await?;
    let argv = start_argv(start, run)?;
    if status != start.claim {
        requeue(db, run).await?;
        let key = &run.issue_key;
        check_eligible(config, start, key).await?;
        sync::push_status(db, config, key, &start.claim).await?;
        run.state = RunState::Active;
        db.update_run(run).await?;
    }
    disconnected(db, run).await?;
    Ok(argv)
}

fn moved(status: &str) -> Error {
    Error::other(format!(
        "it moved to '{status}' in the tracker after Clabby claimed it"
    ))
}

/// An agent must never run in a folder that is not the run's workspace.
async fn check_workspace(config: &Config, run: &Run) -> Result<()> {
    let leaves = format!(
        "ends this start and leaves that folder alone. It is at {}",
        run.worktree_path
    );
    let (problem, effect) = match occupant(config, run).await? {
        Occupant::Workspace => return Ok(()),
        Occupant::Nothing => ("its folder is missing", "discards this start"),
        Occupant::Other => ("another worktree is in its folder", leaves.as_str()),
        Occupant::Unknown(why) => return Err(Error::other(why)),
    };
    Err(Error::other(format!(
        "{problem}; `clabby release {}` {effect}",
        run.issue_key
    )))
}

async fn new_run(
    db: &Db,
    config: &Config,
    start: &StartConfig,
    key: &str,
    agent: Option<&str>,
) -> Result<Run> {
    let agent = agent.unwrap_or(&start.agent);
    if !start.launch.contains_key(agent) {
        return Err(Error::not_found(format!(
            "agent '{agent}' is not in [start.launch]"
        )));
    }
    let (branch, path) = free_names(db, config, start, key).await?;
    db.insert_run(key, agent, &branch, &path).await
}

/// The first branch and folder for an issue that nothing uses yet. An earlier start keeps
/// its branch, and a folder can be the operator's own or still be listed by git after it
/// disappeared. A leftover keeps its folder's name until it is known to be gone, or a sync
/// would remove the new workspace in its place.
async fn free_names(
    db: &Db,
    config: &Config,
    start: &StartConfig,
    key: &str,
) -> Result<(String, String)> {
    let repo = config.repo_dir();
    let name = template::render(&start.branch, &json!({ "key": key }))?;
    let mut branch = name.clone();
    let mut attempt = 1;
    while git::branch_exists(&repo, &branch).await? {
        attempt += 1;
        branch = format!("{name}-{attempt}");
    }
    // Absolute, because the terminal does not share this process's directory.
    let folder = std::path::absolute(config.worktrees_dir().join(key))?;
    let mut path = folder.clone();
    let mut attempt = 1;
    let leftovers = db.leftover_runs().await?;
    let is_left = |path: &Path| {
        leftovers
            .iter()
            .any(|r| Path::new(&r.worktree_path) == path)
    };
    while path.exists() || is_left(&path) || git::is_listed(&repo, &path).await? {
        attempt += 1;
        path = folder.with_file_name(format!("{key}-{attempt}"));
    }
    Ok((branch, path.display().to_string()))
}

fn start_argv(start: &StartConfig, run: &Run) -> Result<Vec<String>> {
    argv("start.launch", &start.launch, &run.agent, &context(run))
}

/// The agent's command in `launch`, which is the config's `table`.
fn argv(
    table: &str,
    launch: &HashMap<String, Vec<String>>,
    agent: &str,
    ctx: &Value,
) -> Result<Vec<String>> {
    let templates = launch.get(agent).filter(|args| !args.is_empty());
    let missing = || Error::config(format!("[{table}] has no command for '{agent}'"));
    let templates = templates.ok_or_else(missing)?.iter();
    templates.map(|arg| template::render(arg, ctx)).collect()
}

async fn create_workspace(
    db: &Db,
    config: &Config,
    start: &StartConfig,
    run: &mut Run,
) -> Result<()> {
    let repo = config.repo_dir();
    if !matches!(occupant(config, run).await?, Occupant::Workspace) {
        // Its names may have been taken since, also by an interrupted attempt of its own.
        (run.branch, run.worktree_path) = free_names(db, config, start, &run.issue_key).await?;
        db.update_run(run).await?;
        if let Some(refresh) = &start.refresh {
            command(config, "updating the base failed", refresh, &context(run)).await?;
        }
        let path = Path::new(&run.worktree_path);
        // The lock proves whose worktree it is if this stops before the mark.
        let (branch, base, label) = (&run.branch, &start.base, run.label());
        git::add_worktree(&repo, path, Some(branch), true, Some(base), Some(&label)).await?;
    }
    adopt_workspace(db, run).await
}

/// Record that the run's workspace is complete, and mark it. From here on it is never created
/// again, so if it is missing, a release was interrupted or someone else removed it.
async fn adopt_workspace(db: &Db, run: &mut Run) -> Result<()> {
    let path = Path::new(&run.worktree_path);
    git::mark(path, &run.label()).await?;
    if git::lock_reason(path).await? == Some(run.label()) {
        git::unlock(path).await?;
    }
    db.upsert_worktree(&crate::model::Worktree {
        path: run.worktree_path.clone(),
        issue_key: Some(run.issue_key.clone()),
        branch: Some(run.branch.clone()),
        created_at: Utc::now(),
    })
    .await?;
    run.marked = true;
    run.state = RunState::Launching;
    db.update_run(run).await
}

/// What is in the place of a run's workspace.
enum Occupant {
    Nothing,
    Workspace,
    /// Someone else's worktree.
    Other,
    /// Possibly the workspace. Holds why that is uncertain.
    Unknown(String),
}

/// Look for the run's workspace in its place, also if its agent switched branches.
async fn occupant(config: &Config, run: &Run) -> Result<Occupant> {
    let path = Path::new(&run.worktree_path);
    if !path.exists() {
        return Ok(Occupant::Nothing);
    }
    // The next sync finishes a leftover by itself.
    let then_release = if run.state == RunState::Leftover {
        String::new()
    } else {
        format!(
            ", then run `clabby release {}`. It is at {}",
            run.issue_key,
            path.display()
        )
    };
    let known = git::list_worktrees(&config.repo_dir()).await?;
    let place = path.canonicalize()?;
    let listed = known
        .into_iter()
        .find(|(p, _)| Path::new(p).canonicalize().is_ok_and(|p| p == place));
    // Git still lists a worktree after another folder took its place.
    let Some((_, branch)) = listed.filter(|_| path.join(".git").exists()) else {
        return Ok(Occupant::Unknown(format!(
            "its folder is not a worktree of this repository; move it away{then_release}"
        )));
    };
    if let Some(mark) = git::marked(path).await? {
        return Ok(if mark == run.label() {
            Occupant::Workspace
        } else {
            Occupant::Other
        });
    }
    if run.marked {
        return Ok(Occupant::Other);
    }
    // Until the run is past this state, only the lock tells its worktree from the operator's.
    // An older version set no lock, so such a start takes other names instead.
    if run.state == RunState::Claimed && git::lock_reason(path).await? != Some(run.label()) {
        return Ok(Occupant::Unknown(format!(
            "nothing shows that Clabby created its folder; if it is yours, move it \
             away{then_release}"
        )));
    }
    // Its start was interrupted before the mark, or an older version recorded it as complete.
    if branch.as_ref() == Some(&run.branch) {
        return Ok(Occupant::Workspace);
    }
    Ok(Occupant::Unknown(format!(
        "its folder is not on branch {}, so it may not be Clabby's; switch it to that \
         branch, or if it is yours, move it away{then_release}",
        run.branch
    )))
}

/// Record that the driver is about to open a terminal described by `terminal`.
pub async fn launching(db: &Db, run: &mut Run, terminal: String) -> Result<()> {
    run.state = RunState::Launching;
    run.terminal = Some(terminal);
    db.update_run(run).await
}

/// Record the agent's terminal and show the agent in the overview.
pub async fn launched(db: &Db, run: &mut Run, terminal: String) -> Result<()> {
    let session = db
        .insert_session(NewSession {
            issue_key: &run.issue_key,
            kind: SessionKind::Managed,
            pid: None,
            worktree_path: Some(&run.worktree_path),
            branch: Some(&run.branch),
            agent: Some(&run.agent),
            status: SessionStatus::Running,
            log_path: None,
        })
        .await?;
    run.state = RunState::Active;
    run.terminal = Some(terminal);
    run.session_id = Some(session.id);
    db.update_run(run).await
}

/// Record that the agent's terminal is gone. This says nothing about success.
pub async fn disconnected(db: &Db, run: &Run) -> Result<()> {
    let Some(id) = run.session_id else {
        return Ok(());
    };
    let session = db.get_session(id).await?;
    if session.is_some_and(|s| !s.status.is_terminal()) {
        db.update_session_status(id, SessionStatus::Exited, None)
            .await?;
    }
    Ok(())
}

/// The commits that the configured command confirms were delivered, among those checked out
/// in the runs' workspaces. Asks once for all of them. A workspace whose commit can't be
/// read is left out; [`cleanup`] says why.
pub async fn delivered(config: &Config, runs: &[Run]) -> Result<HashSet<String>> {
    let Some(delivered) = &settings(config)?.delivered else {
        return Ok(HashSet::new());
    };
    let mut asked = Vec::new();
    for run in runs {
        let path = Path::new(&run.worktree_path);
        if !path.exists() {
            continue;
        }
        if let Ok(head) = git::head(path).await {
            let mut ctx = context(run);
            ctx["head"] = json!(head);
            asked.push(ctx);
        }
    }
    if asked.is_empty() {
        return Ok(HashSet::new());
    }
    let line = template::render(delivered, &json!({ "runs": asked }))?;
    let out = runner::run_capture_within(&line, Some(&config.repo_dir()), READ_LIMIT).await?;
    if !out.success() {
        return Err(Error::command(out.detail()));
    }
    Ok(out.stdout.split_whitespace().map(str::to_owned).collect())
}

/// Ask the configured command once about the reviews of all `runs`, by issue key. Runs
/// without a review are left out. One that can't be read does not affect the others.
pub async fn reviews(config: &Config, runs: &[Run]) -> Result<HashMap<String, Result<Review>>> {
    let Some(review) = config.start.as_ref().and_then(|s| s.review.as_ref()) else {
        return Ok(HashMap::new());
    };
    if runs.is_empty() {
        return Ok(HashMap::new());
    }
    let asked: Vec<_> = runs.iter().map(context).collect();
    let line = template::render(review, &json!({ "runs": asked }))?;
    let out = runner::run_capture_within(&line, Some(&config.repo_dir()), READ_LIMIT).await?;
    if !out.success() {
        return Err(Error::command(out.detail()));
    }
    let found: HashMap<String, Value> = serde_json::from_str(&out.stdout)?;
    let found = found.into_iter().map(|(key, value)| (key, read(value)));
    Ok(found.collect())
}

fn read(review: Value) -> Result<Review> {
    if let Some(error) = review["error"].as_str() {
        return Err(Error::command(error));
    }
    let review: Review = serde_json::from_value(review)?;
    if review.text.trim().is_empty() {
        return Err(Error::other("the review command printed an empty text"));
    }
    Ok(review)
}

/// What a sync can do about the workspace of an active run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cleanup {
    /// Its work is not known to be delivered.
    NotYet,
    /// The delivered commit, or None if the workspace is already gone or on its way out.
    Due(Option<String>),
    /// Its folder is gone, but not because Clabby removed it.
    Missing,
}

/// `delivered` holds the commits known to be delivered.
pub async fn cleanup(config: &Config, run: &Run, delivered: &HashSet<String>) -> Result<Cleanup> {
    let path = Path::new(&run.worktree_path);
    if matches!(occupant(config, run).await?, Occupant::Other) {
        return Ok(Cleanup::Due(None));
    }
    if path.exists() {
        let head = git::head(path).await?;
        return Ok(if delivered.contains(&head) {
            Cleanup::Due(Some(head))
        } else {
            Cleanup::NotYet
        });
    }
    if set_aside(path).exists() || !git::is_listed(&config.repo_dir(), path).await? {
        return Ok(Cleanup::Due(None));
    }
    Ok(Cleanup::Missing)
}

/// Where a workspace waits to be deleted. Keys cannot contain `~`, so this is never
/// the workspace of another issue.
fn set_aside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push("~releasing");
    name.into()
}

/// What authorizes removal of a workspace.
#[derive(Clone, Copy)]
pub enum Release<'a> {
    Manual,
    Leftover(&'a HashSet<String>),
    /// Require the same delivered commit or the same interrupted release.
    Automatic(Option<&'a str>),
}

impl Release<'_> {
    /// Check again after any slow checks, immediately before closing or removing.
    pub async fn verify(self, config: &Config, run: &Run) -> Result<()> {
        let path = Path::new(&run.worktree_path);
        let unchanged = match self {
            Self::Automatic(Some(head)) => git::head(path).await? == head,
            Self::Automatic(None) => {
                cleanup(config, run, &HashSet::new()).await? == Cleanup::Due(None)
            }
            _ => true,
        };
        if !unchanged {
            return Err(Error::other("the workspace changed during cleanup"));
        }
        Ok(())
    }
}

/// Remove a run's workspace if nothing can be lost, and close the run. Otherwise
/// delete nothing and say why. A repeated call finishes an interrupted one. The local
/// branch is kept. Call with [`lock`] held, after confirming the agent's terminal is gone.
///
/// Someone else's worktree in its place is left alone. A folder that a program uses stays
/// whole and the run becomes [`RunState::Leftover`]. Release it again to remove the folder.
pub async fn release(db: &Db, config: &Config, run: &mut Run, reason: Release<'_>) -> Result<()> {
    let has_workspace = has_workspace(config, run).await?;
    if has_workspace && run.state == RunState::Claimed {
        // Or a start could not tell an interrupted release from a workspace never created.
        adopt_workspace(db, run).await?;
    }
    let gone = !has_workspace || remove_workspace(config, run, reason).await?;
    let state = if gone {
        RunState::Released
    } else {
        RunState::Leftover
    };
    if run.state == RunState::Leftover {
        run.state = state;
        return db.update_run(run).await;
    }
    if has_workspace {
        db.delete_worktree(&run.worktree_path).await?;
    }
    disconnected(db, run).await?;
    run.state = state;
    db.update_run(run).await?;
    db.insert_audit(
        "release",
        Some(&run.issue_key),
        None,
        Some(&run.worktree_path),
    )
    .await
}

/// Whether the run got as far as creating its workspace. If not, a folder in that place is
/// someone else's.
async fn has_workspace(config: &Config, run: &Run) -> Result<bool> {
    match run.state {
        RunState::Claiming => Ok(run.is_requeued()),
        RunState::Claimed => Ok(matches!(occupant(config, run).await?, Occupant::Workspace)),
        _ => Ok(true),
    }
}

/// Fail with the reason if removing the run's workspace could lose work. Changes nothing.
pub async fn check_removable(config: &Config, run: &Run, reason: Release<'_>) -> Result<()> {
    let start = settings(config)?;
    let path = Path::new(&run.worktree_path);
    let aside = set_aside(path);
    let occupant = occupant(config, run).await?;
    if !matches!(occupant, Occupant::Nothing | Occupant::Other) {
        if aside.exists() {
            return Err(Error::other(format!(
                "both {} and {} exist; check them and remove one",
                path.display(),
                aside.display()
            )));
        }
        if let Occupant::Unknown(why) = occupant {
            return Err(Error::other(why));
        }
        if matches!(reason, Release::Manual | Release::Leftover(_))
            && !git::is_on_remote(path).await?
        {
            let head = git::head(path).await?;
            let safe = match reason {
                Release::Leftover(known) => known.contains(&head),
                _ => delivered(config, std::slice::from_ref(run))
                    .await?
                    .contains(&head),
            };
            if !safe {
                return Err(Error::other("its latest commit is not on the remote"));
            }
        }
        // Last, because the checks above can take seconds.
        let files = git::files_at_risk(path, &start.disposable).await?;
        if !files.is_empty() {
            let shown = files.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
            return Err(Error::other(format!(
                "{} file(s) would be lost, including {shown}",
                files.len()
            )));
        }
    }
    reason.verify(config, run).await
}

/// Returns `false`, having changed nothing, while a program uses the folder.
async fn remove_workspace(config: &Config, run: &Run, reason: Release<'_>) -> Result<bool> {
    check_removable(config, run, reason).await?;
    let repo = config.repo_dir();
    let path = Path::new(&run.worktree_path);
    let aside = set_aside(path);
    if matches!(occupant(config, run).await?, Occupant::Workspace) {
        // All or nothing, unlike deleting: this fails while a program uses the folder.
        if let Err(e) = git::move_worktree(&repo, path, &aside).await {
            if e.to_string().contains("failed to move") {
                return Ok(false);
            }
            return Err(e);
        }
    }
    if aside.exists() {
        // An interrupted move leaves git listing the old path. Clear that first: without
        // the folder, it would look as if someone else had deleted the workspace.
        if !path.exists() && git::is_listed(&repo, path).await? {
            git::forget_worktree(&repo, path).await?;
        }
        // Unlike git, this never follows a link out of the folder.
        let deleted = tokio::fs::remove_dir_all(&aside).await;
        deleted.map_err(|e| Error::other(format!("could not delete {}: {e}", aside.display())))?;
    }
    if git::is_listed(&repo, &aside).await? {
        git::forget_worktree(&repo, &aside).await?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is in the place of a run that has `state`, after `git worktree add` with `lock`.
    async fn found(state: RunState, branch: &str, lock: Option<&str>) -> Occupant {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let text = "project.name = 't'\n[tracker]\nfetch = 'none'\nmap = { items = 'i', key = 'k', summary = 's', status = 't' }\n";
        std::fs::write(root.join("clabby.toml"), text).unwrap();
        let config = Config::load(root.join("clabby.toml")).unwrap();
        let repo = config.repo_dir();
        for args in [
            "init -q",
            "-c user.name=t -c user.email=t@example.test commit -q --allow-empty -m seed",
        ] {
            let out = runner::run_capture(&format!("git {args}"), Some(&repo)).await;
            assert!(out.unwrap().success(), "{args}");
        }
        let path = root.join("wt");
        git::add_worktree(&repo, &path, Some(branch), true, None, lock)
            .await
            .unwrap();
        let run = Run {
            id: 3,
            issue_key: "PROJ-1".into(),
            agent: "one".into(),
            state,
            branch: "work/PROJ-1".into(),
            worktree_path: path.display().to_string(),
            terminal: None,
            session_id: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            marked: false,
        };
        occupant(&config, &run).await.unwrap()
    }

    #[tokio::test]
    async fn an_unmarked_worktree_is_the_workspace_only_with_proof_that_its_start_made_it() {
        use RunState::{Active, Claimed};
        let own = "work/PROJ-1";
        for (state, branch, lock) in [
            (Claimed, own, Some("PROJ-1 #3")),
            // An older version recorded that it had created the workspace.
            (Active, own, None),
        ] {
            let found = found(state, branch, lock).await;
            assert!(matches!(found, Occupant::Workspace), "{state:?} {lock:?}");
        }
        for (state, branch, lock, reason) in [
            (Claimed, own, None, "nothing shows"),
            (Claimed, own, Some("PROJ-1 #2"), "nothing shows"),
            (Claimed, "other", Some("PROJ-1 #3"), "is not on branch"),
            (Active, "other", None, "is not on branch"),
        ] {
            let Occupant::Unknown(why) = found(state, branch, lock).await else {
                panic!("{state:?} {branch} {lock:?} was identified");
            };
            assert!(why.contains(reason), "{why}");
            assert!(
                why.contains("if it is yours, move it away, then run"),
                "{why}"
            );
        }
    }

    #[test]
    fn only_plain_keys_are_accepted() {
        for key in ["GH-198", "PROJ-1", "a.b_c"] {
            assert!(check_key(key).is_ok(), "{key}");
        }
        for key in [
            "", "-b", "../x", "a..b", "a/b", "a b", "a\"&calc", "a%PATH%", "é", "a.",
        ] {
            assert!(check_key(key).is_err(), "{key}");
        }
    }
}
