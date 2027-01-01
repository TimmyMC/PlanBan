//! Managed workspaces: joins the engine's start and release steps to Rex.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use clabby::{Report, Step};
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::events::EventBus;
use clabby_core::model::{Run, RunState};
use clabby_core::start::{self, Cleanup, Prepared, Release, Review};
use serde::{Deserialize, Serialize};

use crate::log::{self, Expected};
use crate::rex::{self, Activity, Pane};
use crate::update;

/// Labels the pane of a refining session, before the issue key. The open pane is the only
/// record of it: once closed, nothing is left to resume or clean up.
const REFINE: &str = "Refine ";

/// Stands in for the issue key in the label of a pane that refines a new idea.
const NEW_IDEA: &str = "a new idea";

/// Tells the agent in a pane which program to report to. Only Clabby sets it.
const PROGRAM: &str = "CLABBY";

/// Why a workspace is kept while its agent may still use it.
pub const PANE_OPEN: &str = "its agent pane is still open";

/// Do `work` and log its failure, with the worktree of the issue it is about.
pub async fn logged<T>(
    db: &Db,
    check: &str,
    issue: Option<&str>,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    let result = work.await;
    let worktree = match (&result, issue) {
        (Err(_), Some(key)) => db.worktree_path(key).await,
        _ => None,
    };
    log::outcome(check, issue, worktree.as_deref(), &result);
    result
}

fn pane(run: &Run) -> Result<Option<Pane>> {
    let saved = run.terminal.as_deref().map(serde_json::from_str);
    saved.transpose().context("reading the saved Rex pane")
}

/// The run's pane, if Rex still has it open.
async fn open_pane(run: &Run) -> Result<Option<Pane>> {
    match pane(run)? {
        Some(pane) => rex::find(&pane, &run.label()).await,
        None => Ok(None),
    }
}

/// Start an agent on an issue, continue an interrupted start, or reopen an agent whose
/// pane is closed.
pub async fn start(config: &Config, db: &Db, key: &str, agent: Option<&str>) -> Result<String> {
    // Continuing a launch that failed is a reopen too: the board shows it as disconnected.
    let run = db.open_run(key).await?;
    let reopens = run.is_some_and(|run| run.state != RunState::Claiming || run.is_requeued());
    let done = if reopens { "reopened" } else { "started" };
    try_start(config, db, key, agent, reopens)
        .await
        .with_context(|| format!("{key} was not {done}"))
}

async fn try_start(
    config: &Config,
    db: &Db,
    key: &str,
    agent: Option<&str>,
    reopens: bool,
) -> Result<String> {
    let here = rex::here().await?;
    let here =
        here.context("run this inside a Rex session, so the agent has a pane to open beside")?;
    let _lock = start::lock(config)?;
    let (mut run, argv) = match start::prepare(db, config, &EventBus::new(), key, agent).await? {
        Prepared::Launch { run, argv } => (run, argv),
        Prepared::Running(mut run) => {
            if open_pane(&run).await?.is_some() {
                return Ok(format!("{key} is already running {}", run.agent));
            }
            let argv = start::reopen(db, config, &mut run).await?;
            (run, argv)
        }
    };

    // An interrupted launch may have opened a pane without recording it.
    let adopted = open_pane(&run).await?;
    let pane = match adopted {
        Some(pane) => pane,
        None => {
            let intent = Pane {
                block: None,
                ..here.clone()
            };
            start::launching(db, &mut run, serde_json::to_string(&intent)?).await?;
            let cwd = Path::new(&run.worktree_path);
            let runs = db.open_runs().await?;
            let agents: Vec<_> = runs.iter().filter_map(|r| pane(r).ok()?).collect();
            rex::launch(&here, &agents, &run.label(), cwd, &argv, &program()?).await?
        }
    };
    start::launched(db, &mut run, serde_json::to_string(&pane)?).await?;
    let done = if reopens { "Reopened" } else { "Started" };
    Ok(format!(
        "{done} {} on {key} in {}",
        run.agent, run.worktree_path
    ))
}

/// The pane to refine an issue in with the operator, and whether it was already open.
/// Without a key it is one that still waits for its idea, such as `asking`, or a new one. An open
/// one keeps its agent. A new one gets the focus. `other` is for an issue that the tracker
/// reports outside the workflow, which therefore has no status to refine it from.
pub async fn refine(
    config: &Config,
    db: &Db,
    key: Option<&str>,
    agent: Option<&str>,
    asking: Option<&Pane>,
    other: bool,
) -> Result<(Pane, bool)> {
    let here = rex::here().await?;
    let here =
        here.context("run this inside a Rex session, so refining has a pane to open beside")?;
    // Two presses in a row must not open two sessions.
    let _lock = start::lock(config)?;
    let refining = rex::labelled(&here.session, REFINE).await?;
    let label = key.unwrap_or(NEW_IDEA);
    for (_, pane) in refining
        .iter()
        .filter(|(open, _)| Report::split(open).0 == label)
    {
        if key.is_some() || asking == Some(pane) || awaits_idea(pane).await? {
            return Ok((pane.clone(), true));
        }
    }
    if let Some(key) = key.filter(|_| !other) {
        start::check_refinable(db, config, key).await?;
    }
    let (cwd, argv) = start::refine(config, key, agent)?;
    let runs = db.open_runs().await?;
    let agents = runs.iter().filter_map(|r| pane(r).ok()?);
    let beside: Vec<_> = agents.chain(refining.into_iter().map(|(_, p)| p)).collect();
    let label = format!("{REFINE}{label}");
    let pane = rex::launch(&here, &beside, &label, &cwd, &argv, &program()?).await?;
    // Closing at once means that the command failed, so that is no expected answer.
    let shown = rex::focus(&pane).await;
    shown.map_err(|e| anyhow!("{e:#}"))?;
    Ok((pane, false))
}

/// The environment variable for the agent's pane.
fn program() -> Result<String> {
    Ok(format!("{PROGRAM}={}", update::program()?.display()))
}

/// Whether the agent in the pane has had no prompt yet. One that just opened reports nothing.
/// Failing to find out is an error, because a guess could leave the operator with many panes.
async fn awaits_idea(pane: &Pane) -> Result<bool> {
    let activity = rex::activity(pane).await?;
    Ok(matches!(activity, Activity::Idle | Activity::Unknown))
}

/// The idea pane a board opened last, until its agent has the idea. An agent may take a turn just
/// to ask for it, and that turn looks the same in Rex as any later one. Codex does, and reports no
/// state before it. Claude waits for the idea at once, and reports idle as soon as it opens.
// ponytail: forgotten when the operator closes the board, after which `n` can open one pane too
// many.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asking {
    pub pane: Pane,
    /// Whether the agent has stopped to wait for the idea.
    pub rested: bool,
}

impl Asking {
    /// Note what the panes for ideas are doing. Returns whether this one still waits.
    pub fn still(&mut self, ideas: &[Idea]) -> bool {
        let mine = ideas.iter().find(|(pane, ..)| *pane == self.pane);
        let activity = mine.map(|(_, activity, _)| *activity);
        self.rested |= matches!(activity, Some(Activity::Idle | Activity::TurnFinished));
        // Working, or already asking for something.
        !(self.rested && activity > Some(Activity::TurnFinished))
    }
}

/// The label of the pane this runs in, and the pane, if Clabby opened it for an agent.
async fn own_pane() -> Result<Option<(String, Pane)>> {
    if std::env::var_os(PROGRAM).is_none() {
        return Ok(None);
    }
    let Some(here) = rex::here().await? else {
        return Ok(None);
    };
    let panes = rex::labelled(&here.session, "").await?;
    Ok(panes.into_iter().find(|(_, pane)| *pane == here))
}

/// Show the operator which step the agent in this pane is at. Replaces its last report.
pub async fn report(step: Step) -> Result<()> {
    let own = own_pane().await?;
    let (label, pane) = own.context("nothing to do: Clabby did not open this pane")?;
    let (base, before) = Report::split(&label);
    rex::rename(&pane, &Report::new(step, before).label(base)).await
}

/// Report that the work of the refining pane this runs in is complete. `undo` withdraws any
/// report, because the operator wrote something new. Returns what to tell the agent.
pub async fn done(undo: bool) -> Result<Option<&'static str>> {
    let own = own_pane().await?;
    let own = own.filter(|(label, _)| undo || label.starts_with(REFINE));
    let (label, pane) =
        own.context("nothing to do: Clabby did not open this pane for an idea or for refining")?;
    let (base, before) = Report::split(&label);
    let complete = before.is_some_and(|report| report.step == Step::Complete);
    if undo {
        if before.is_some() {
            rex::rename(&pane, base).await?;
        }
        let withdrawn =
            "Your completion report was withdrawn. Report again once everything is done.";
        return Ok(complete.then_some(withdrawn));
    }
    if !complete {
        rex::rename(&pane, &Report::new(Step::Complete, None).label(base)).await?;
    }
    Ok(Some(
        "Reported. An open board closes this pane once your turn ends.",
    ))
}

/// A pane for a new idea, with what its agent is doing and reported.
pub type Idea = (Pane, Activity, Option<Report>);

/// The refining sessions of this Rex session.
#[derive(Default)]
pub struct Refining {
    /// What each open one is doing, by issue key.
    pub open: HashMap<String, Activity>,
    /// What each agent reported, by issue key.
    pub steps: HashMap<String, Report>,
    /// Those for a new idea, which has no issue yet.
    pub ideas: Vec<Idea>,
    /// Whether one was just closed.
    pub closed: bool,
}

/// Look at every refining session, and close the pane of each one whose agent reported
/// completion and has ended its turn.
pub async fn refining(config: &Config, here: Option<Pane>) -> Result<Refining> {
    let mut refining = Refining::default();
    let (Some(_), Some(here)) = (&config.refine, here) else {
        return Ok(refining);
    };
    let mut reads = tokio::task::JoinSet::new();
    for (label, pane) in rex::labelled(&here.session, REFINE).await? {
        reads.spawn(async move {
            let (key, step) = Report::split(&label);
            // Read after the label, so a message sent since then shows as a working agent.
            let activity = rex::activity(&pane).await;
            log::outcome("refining check", Some(key), None, &activity);
            let activity = activity.unwrap_or(Activity::Unknown);
            let mut closed = false;
            let complete = step.is_some_and(|report| report.step == Step::Complete);
            if complete && activity == Activity::TurnFinished {
                let result = rex::close(&pane).await;
                log::outcome("closing a complete pane", Some(key), None, &result);
                closed = result.is_ok();
            }
            (key.to_owned(), pane, activity, step, closed)
        });
    }
    for (key, pane, activity, step, closed) in reads.join_all().await {
        refining.closed |= closed;
        if closed || activity == Activity::Disconnected {
            continue;
        }
        if key == NEW_IDEA {
            refining.ideas.push((pane, activity, step));
        } else {
            refining.steps.extend(step.map(|step| (key.clone(), step)));
            refining.open.insert(key, activity);
        }
    }
    Ok(refining)
}

/// Only ongoing work counts towards capacity and file conflicts.
pub async fn next(
    config: &Config,
    db: &Db,
    blocked: &BTreeMap<String, String>,
    requeued: &HashMap<String, i64>,
) -> Result<start::Selection> {
    let mut running = db.open_runs().await?;
    // A reopen between sync and selection gives the run a new session.
    running.retain(|r| {
        !blocked.contains_key(&r.issue_key)
            && !(r.is_requeued()
                && r.session_id
                    .is_some_and(|id| requeued.get(&r.issue_key) == Some(&id)))
    });
    Ok(start::next(config, &running).await?)
}

/// What the agent of every open run reported last, by issue key. Read-only.
pub async fn steps(db: &Db) -> Result<HashMap<String, Report>> {
    let mut steps = HashMap::new();
    let mut sessions: HashMap<String, Vec<(String, Pane)>> = HashMap::new();
    for run in db.open_runs().await? {
        // One that can't be read is logged with the agent's state.
        let Ok(Some(pane)) = pane(&run) else { continue };
        if !sessions.contains_key(&pane.session) {
            let open = rex::labelled(&pane.session, "").await?;
            sessions.insert(pane.session.clone(), open);
        }
        let mut open = sessions[&pane.session].iter();
        let label = open.find(|(_, p)| *p == pane).map(|(label, _)| label);
        let step = label.and_then(|label| Report::split(label).1);
        steps.extend(step.map(|step| (run.issue_key, step)));
    }
    Ok(steps)
}

/// What the agent of every open run is doing right now, by issue key. Read-only.
pub async fn activities(config: &Config, db: &Db) -> Result<HashMap<String, Activity>> {
    let mut runs = db.open_runs().await?;
    let mut under_way = false;
    if runs.iter().any(|run| run.state != RunState::Active) {
        // ponytail: also busy during the start or release of another issue, which shows a
        // failed launch as unknown until it ends. A start in the instant that this holds the
        // lock is refused. Save who is starting in the database if either bothers.
        under_way = start::lock(config).is_err();
        runs = db.open_runs().await?; // a start may have ended since the first read
        if !under_way {
            // The claim failed, so there is no agent to go to or reopen.
            runs.retain(|run| run.state != RunState::Claiming || run.is_requeued());
        }
    }
    let mut reads = tokio::task::JoinSet::new();
    for run in runs {
        reads.spawn(async move {
            let activity = match run.state {
                RunState::Active => agent_activity(&run, pane(&run)).await,
                _ if under_way => Activity::Unchecked,
                _ => failed_launch(&run).await,
            };
            (run.issue_key, activity)
        });
    }
    let mut found: HashMap<_, _> = reads.join_all().await.into_iter().collect();
    let gone = |activity: &&mut Activity| **activity == Activity::Disconnected;
    // A cleanup closes the pane before it releases the run, which needs nobody.
    if found.values_mut().any(|a| gone(&a)) && start::lock(config).is_err() {
        let gone = found.values_mut().filter(gone);
        gone.for_each(|activity| *activity = Activity::Unchecked);
    }
    Ok(found)
}

/// Whether a launch that ended without recording a pane left one open.
async fn failed_launch(run: &Run) -> Activity {
    let open = open_pane(run).await;
    let (key, worktree) = (&run.issue_key, &run.worktree_path);
    log::outcome("agent check", Some(key), Some(worktree), &open);
    match open {
        Ok(None) => Activity::Disconnected,
        _ => Activity::Unchecked,
    }
}

/// What the agent in the run's `pane` is doing. A failure to find out is logged.
async fn agent_activity(run: &Run, pane: Result<Option<Pane>>) -> Activity {
    let activity = match pane {
        Ok(Some(pane)) => rex::activity(&pane).await,
        Ok(None) => Ok(Activity::Unchecked),
        Err(e) => Err(e),
    };
    let (key, worktree) = (&run.issue_key, &run.worktree_path);
    log::outcome("agent check", Some(key), Some(worktree), &activity);
    activity.unwrap_or(Activity::Unchecked)
}

/// The outcome of [`reviews`].
pub struct Reviews {
    /// How far each review has come, by issue key. Runs without one are left out.
    pub found: HashMap<String, Review>,
    /// Whether the command answered at all. If not, every review is unknown.
    pub answered: bool,
}

/// How far the reviews of all open runs have come. Read-only.
pub async fn reviews(config: &Config, db: &Db) -> Result<Reviews> {
    let runs = db.open_runs().await?;
    let answer = start::reviews(config, &runs).await.map_err(Into::into);
    log::outcome("asking for reviews", None, None, &answer);
    let answered = answer.is_ok();
    let mut answer = answer.unwrap_or_default();
    let mut found = HashMap::new();
    for run in runs {
        let (key, worktree) = (run.issue_key, run.worktree_path);
        let review = if answered {
            let review = answer.remove(&key).transpose().map_err(Into::into);
            log::outcome("review check", Some(&key), Some(&worktree), &review);
            review.unwrap_or_else(|_| Some(unknown_review()))
        } else {
            Some(unknown_review())
        };
        found.extend(review.map(|review| (key, review)));
    }
    Ok(Reviews { found, answered })
}

pub fn unknown_review() -> Review {
    Review {
        text: "PR state unknown".to_owned(),
        attention: false,
        fixable: false,
        color: None,
    }
}

pub async fn agent_pane(db: &Db, key: &str) -> Result<Pane> {
    let run = db.open_run(key).await?;
    let run = run.with_context(|| Expected(format!("{key} has not been started")))?;
    let launched = pane(&run)?.filter(|pane| pane.block.is_some());
    launched.with_context(|| Expected(format!("{key} has no agent pane yet")))
}

pub async fn release(config: &Config, db: &Db, key: &str) -> Result<String> {
    async {
        let _lock = start::lock(config)?;
        let run = db
            .open_run(key)
            .await?
            .with_context(|| Expected("it has no workspace to release".to_owned()))?;
        try_release(config, db, run, Release::Manual).await
    }
    .await
    .with_context(|| format!("{key} was not released"))
}

async fn try_release(
    config: &Config,
    db: &Db,
    mut run: Run,
    reason: Release<'_>,
) -> Result<String> {
    if open_pane(&run).await?.is_some() {
        bail!(Expected(PANE_OPEN.to_owned()));
    }
    start::release(db, config, &mut run, reason).await?;
    let key = &run.issue_key;
    let folder = if run.state == RunState::Leftover {
        ". A program still uses its folder, so a later sync removes it".to_owned()
    } else if Path::new(&run.worktree_path).exists() {
        ". Its folder may not be Clabby's, so it was left alone".to_owned()
    } else {
        String::new()
    };
    Ok(format!(
        "Released {key}. Branch {} is kept{folder}",
        run.branch
    ))
}

/// Release a run whose work was delivered. If its agent finished its turn, close its pane
/// first, but only once nothing else holds the release back.
async fn finish(
    config: &Config,
    db: &Db,
    original: &Run,
    reason: Release<'_>,
) -> Result<Option<String>> {
    let _lock = start::lock(config)?;
    // Keep the lock through pane closure and release so a new start cannot take its place.
    let Some(run) = db
        .open_run(&original.issue_key)
        .await?
        .filter(|r| r.id == original.id)
    else {
        return Ok(None);
    };
    if let Some(pane) = open_pane(&run).await? {
        if agent_activity(&run, Ok(Some(pane.clone()))).await != Activity::TurnFinished {
            bail!(Expected(PANE_OPEN.to_owned()));
        }
        start::check_removable(config, &run, reason).await?;
        // The checks can take seconds, enough for the operator to reply.
        if agent_activity(&run, Ok(Some(pane.clone()))).await != Activity::TurnFinished {
            bail!(Expected(PANE_OPEN.to_owned()));
        }
        reason.verify(config, &run).await?;
        rex::close(&pane).await?;
    }
    try_release(config, db, run, reason).await.map(Some)
}

/// The outcome of [`release_delivered`].
#[derive(Default)]
pub struct Released {
    /// Sessions confirmed gone whose issues the tracker just returned to ready.
    pub requeued: HashMap<String, i64>,
    /// Workspaces that were released, and runs that could not be checked.
    pub messages: Vec<String>,
    /// Why a workspace that should be gone is still there, by issue key.
    pub blocked: BTreeMap<String, String>,
    /// Why it is unknown which work was delivered, so that nothing could be released for it.
    pub error: Option<String>,
}

/// Remove the folders of released runs that no program uses any more. Returns what keeps
/// others for another reason, such as new work in them.
async fn remove_leftovers(
    config: &Config,
    db: &Db,
    delivered: &HashSet<String>,
) -> Result<Vec<String>> {
    let mut kept = Vec::new();
    for mut run in db.leftover_runs().await? {
        let Ok(_lock) = start::lock(config) else {
            break; // a start is under way, and the next sync tries again
        };
        let removed = start::release(db, config, &mut run, Release::Leftover(delivered)).await;
        let removed = removed.map_err(anyhow::Error::from);
        let (key, folder) = (&run.issue_key, &run.worktree_path);
        log::outcome("leftover folder", Some(key), Some(folder), &removed);
        if let Err(e) = removed {
            kept.push(format!("{key} is released, but {folder} is kept: {e:#}"));
        }
    }
    Ok(kept)
}

/// Release every run whose work was delivered, finish interrupted releases, and note
/// agents that have gone. Closes the panes of finished agents. One unsafe workspace does
/// not stop the others.
pub async fn release_delivered(
    config: &Config,
    db: &Db,
    synced_from: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<Released> {
    let mut outcome = Released::default();
    if config.start.is_none() {
        return Ok(outcome); // a read-only profile may share this database
    }
    let mut runs = db.open_runs().await?;
    runs.retain(|run| run.state == RunState::Active || run.is_requeued());
    // Asked about together, so that leftovers cost no request of their own.
    let mut asked = db.leftover_runs().await?;
    asked.extend(runs.iter().cloned());
    let delivered = start::delivered(config, &asked).await.map_err(Into::into);
    log::outcome("asking what was delivered", None, None, &delivered);
    let delivered = delivered.unwrap_or_else(|e| {
        outcome.error = Some(format!("could not check what was delivered: {e:#}"));
        HashSet::new()
    });
    if outcome.error.is_none() {
        outcome.messages = remove_leftovers(config, db, &delivered).await?;
    }
    for run in runs {
        let key = &run.issue_key;
        let log = |check: &str, result: &Result<()>| {
            log::outcome(check, Some(key), Some(&run.worktree_path), result);
        };
        let mut gone = None;
        let noted = async {
            if open_pane(&run).await?.is_none() {
                start::disconnected(db, &run).await?;
                gone = run.session_id.filter(|_| run.terminal.is_some());
            }
            anyhow::Ok(())
        };
        let noted = noted.await;
        log("pane check", &noted);
        let blocked = match start::cleanup(config, &run, &delivered).await {
            Ok(Cleanup::NotYet) => {
                log("cleanup", &Ok(()));
                if let (Some(since), Some(id)) = (synced_from, gone) {
                    if requeued(config, db, &run, since).await? {
                        outcome.requeued.insert(key.clone(), id);
                    }
                }
                let failed = noted.err().map(|e| format!("{key}: {e:#}"));
                outcome.messages.extend(failed);
                continue;
            }
            Ok(Cleanup::Due(head)) => {
                match finish(config, db, &run, Release::Automatic(head.as_deref())).await {
                    Ok(message) => {
                        log("cleanup", &Ok(()));
                        outcome.messages.extend(message);
                        continue;
                    }
                    Err(e) => {
                        let reason = format!("{e:#}");
                        log("cleanup", &Err(e));
                        reason
                    }
                }
            }
            Ok(Cleanup::Missing) => {
                let reason =
                    format!("its folder is missing; `clabby release {key}` discards this start");
                log("cleanup", &Err(anyhow!(reason.clone())));
                reason
            }
            Err(e) => {
                outcome.messages.push(format!("{key}: {e:#}"));
                log("cleanup", &Err(e.into()));
                continue;
            }
        };
        outcome.blocked.insert(key.clone(), blocked);
    }
    Ok(outcome)
}

/// A new start can replace the session between the pane check and this sync.
async fn requeued(
    config: &Config,
    db: &Db,
    original: &Run,
    since: chrono::DateTime<chrono::Utc>,
) -> Result<bool> {
    let Some(start) = &config.start else {
        return Ok(false);
    };
    let key = &original.issue_key;
    let Some(issue) = db.get_issue(key).await? else {
        return Ok(false);
    };
    if issue.last_synced < Some(since)
        || issue.tracker_status != start.from
        || start.from == start.claim
    {
        return Ok(false);
    }
    if original.is_requeued() {
        return Ok(true);
    }
    let Ok(_lock) = start::lock(config) else {
        return Ok(false); // A later sync can retry without holding up other runs.
    };
    let Some(mut run) = db.open_run(key).await?.filter(|r| r == original) else {
        return Ok(false);
    };
    start::requeue(db, &mut run).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idea_pane_waits_until_its_agent_works_after_a_rest() {
        use Activity::*;
        let pane = Pane {
            session: "session:1".into(),
            block: Some("block:1".into()),
        };
        // What each agent reports from opening until it has the idea.
        let claude = [Unknown, Idle];
        let codex = [Unknown, Working, TurnFinished, Idle];
        for before in [&claude[..], &codex] {
            for has_idea in [Working, NeedsPermission, NeedsAttention] {
                let asked = pane.clone();
                let mut asking = Asking {
                    pane: pane.clone(),
                    rested: false,
                };
                let ideas = |activity| [(asked.clone(), activity, None)];
                let mut still = |activity| asking.still(&ideas(activity));
                assert!(before.iter().all(|activity| still(*activity)), "{before:?}");
                assert!(!still(has_idea), "{before:?}, then {has_idea:?}");
            }
        }
    }
}
