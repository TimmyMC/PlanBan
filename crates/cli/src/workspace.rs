//! Managed workspaces: joins the engine's start and release steps to Rex.

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::events::EventBus;
use clabby_core::model::{Run, RunState};
use clabby_core::start::{self, Cleanup, Prepared, Review};

use crate::log;
use crate::rex::{self, Activity, Pane};

/// Labels the pane of a refining session, before the issue key. The open pane is the only
/// record of it: once closed, nothing is left to resume or clean up.
const REFINE: &str = "Refine ";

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
    let here = rex::here().await?;
    let here =
        here.context("run this inside a Rex session, so the agent has a pane to open beside")?;
    let _lock = start::lock(config)?;
    let (mut run, argv) = match start::prepare(db, config, &EventBus::new(), key, agent).await? {
        Prepared::Launch { run, argv } => (run, argv),
        Prepared::Running(run) => {
            if open_pane(&run).await?.is_some() {
                return Ok(format!("{key} is already running {}", run.agent));
            }
            let argv = start::reopen(db, config, &run).await?;
            (run, argv)
        }
    };

    let done = match run.session_id {
        Some(_) => "Reopened",
        None => "Started",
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
            rex::launch(&here, &agents, &run.label(), cwd, &argv).await?
        }
    };
    start::launched(db, &mut run, serde_json::to_string(&pane)?).await?;
    Ok(format!(
        "{done} {} on {key} in {}",
        run.agent, run.worktree_path
    ))
}

/// Refine an issue with the operator: go to its open session, or open one and go there.
pub async fn refine(config: &Config, db: &Db, key: &str) -> Result<()> {
    let here = rex::here().await?;
    let here =
        here.context("run this inside a Rex session, so refining has a pane to open beside")?;
    // Two presses in a row must not open two sessions.
    let _lock = start::lock(config)?;
    let refining = rex::labelled(&here.session, REFINE).await?;
    let pane = match refining.iter().find(|(open, _)| open == key) {
        Some((_, pane)) => pane.clone(),
        None => {
            let (cwd, argv) = start::refine(db, config, key).await?;
            let runs = db.open_runs().await?;
            let agents = runs.iter().filter_map(|r| pane(r).ok()?);
            let beside: Vec<_> = agents.chain(refining.into_iter().map(|(_, p)| p)).collect();
            rex::launch(&here, &beside, &format!("{REFINE}{key}"), &cwd, &argv).await?
        }
    };
    rex::focus(&pane).await
}

/// What every open refining session in this Rex session is doing, by issue key. Read-only.
pub async fn refining(config: &Config, here: Option<Pane>) -> Result<HashMap<String, Activity>> {
    let (Some(_), Some(here)) = (&config.refine, here) else {
        return Ok(HashMap::new());
    };
    let mut reads = tokio::task::JoinSet::new();
    for (key, pane) in rex::labelled(&here.session, REFINE).await? {
        reads.spawn(async move {
            let activity = rex::activity(&pane).await;
            log::outcome("refining check", Some(&key), None, &activity);
            (key, activity.unwrap_or(Activity::Unknown))
        });
    }
    let mut refining: HashMap<_, _> = reads.join_all().await.into_iter().collect();
    refining.retain(|_, activity| *activity != Activity::Disconnected); // closed just now
    Ok(refining)
}

/// The issue to start without asking, if any. Runs in `blocked` don't count as under way:
/// they only wait for their workspace to be removed.
pub async fn next(
    config: &Config,
    db: &Db,
    blocked: &BTreeMap<String, String>,
) -> Result<Option<String>> {
    let mut running = db.open_runs().await?;
    running.retain(|r| !blocked.contains_key(&r.issue_key));
    Ok(start::next(config, &running).await?)
}

/// What the agent of every open run is doing right now, by issue key. Read-only.
pub async fn activities(db: &Db) -> Result<HashMap<String, Activity>> {
    let mut reads = tokio::task::JoinSet::new();
    for run in db.open_runs().await? {
        reads.spawn(async move {
            let activity = agent_activity(&run, pane(&run)).await;
            (run.issue_key, activity)
        });
    }
    Ok(reads.join_all().await.into_iter().collect())
}

/// What the agent in the run's `pane` is doing. A failure to find out is logged.
async fn agent_activity(run: &Run, pane: Result<Option<Pane>>) -> Activity {
    let activity = match pane {
        Ok(Some(pane)) => rex::activity(&pane).await,
        Ok(None) => Ok(Activity::Unknown),
        Err(e) => Err(e),
    };
    let (key, worktree) = (&run.issue_key, &run.worktree_path);
    log::outcome("agent check", Some(key), Some(worktree), &activity);
    activity.unwrap_or(Activity::Unknown)
}

/// How far the review of every open run has come, by issue key. Runs without a review
/// are left out. Read-only.
pub async fn reviews(config: &Config, db: &Db) -> Result<HashMap<String, Review>> {
    if config.start.as_ref().is_none_or(|s| s.review.is_none()) {
        return Ok(HashMap::new());
    }
    let mut reads = tokio::task::JoinSet::new();
    for run in db.open_runs().await? {
        let config = config.clone();
        reads.spawn(async move {
            let review = start::review(&config, &run).await.map_err(Into::into);
            let (key, worktree) = (&run.issue_key, &run.worktree_path);
            log::outcome("review check", Some(key), Some(worktree), &review);
            let review = review.unwrap_or_else(|_| Some(unknown_review()));
            Some((run.issue_key, review?))
        });
    }
    Ok(reads.join_all().await.into_iter().flatten().collect())
}

pub fn unknown_review() -> Review {
    Review {
        text: "PR state unknown".to_owned(),
        attention: false,
        color: None,
    }
}

pub async fn focus_agent(db: &Db, key: &str) -> Result<()> {
    let run = db.open_run(key).await?;
    let run = run.with_context(|| format!("{key} has not been started"))?;
    let pane = pane(&run)?.with_context(|| format!("{key} has no agent pane yet"))?;
    rex::focus(&pane)
        .await
        .with_context(|| format!("cannot focus {key}"))
}

pub async fn release(config: &Config, db: &Db, key: &str) -> Result<String> {
    try_release(config, db, key)
        .await
        .with_context(|| format!("{key} was not released"))
}

async fn try_release(config: &Config, db: &Db, key: &str) -> Result<String> {
    let _lock = start::lock(config)?;
    let run = db.open_run(key).await?;
    let mut run = run.context("it has no workspace to release")?;
    if open_pane(&run).await?.is_some() {
        bail!(PANE_OPEN);
    }
    start::release(db, config, &mut run).await?;
    Ok(format!("Released {key}. Branch {} is kept", run.branch))
}

/// Release a run whose work was delivered. If its agent finished its turn, close its pane
/// first, but only once nothing else holds the release back.
async fn finish(config: &Config, db: &Db, key: &str) -> Result<String> {
    {
        let _lock = start::lock(config)?;
        let run = db.open_run(key).await?;
        let run = run.context("it has no workspace to release")?;
        if let Some(pane) = open_pane(&run).await? {
            if agent_activity(&run, Ok(Some(pane.clone()))).await != Activity::TurnFinished {
                bail!(PANE_OPEN);
            }
            start::check_removable(config, &run).await?;
            // The checks can take seconds, enough for the operator to reply.
            if agent_activity(&run, Ok(Some(pane.clone()))).await != Activity::TurnFinished {
                bail!(PANE_OPEN);
            }
            rex::close(&pane).await?;
        }
    }
    try_release(config, db, key).await
}

/// The outcome of [`release_delivered`].
#[derive(Default)]
pub struct Released {
    /// Workspaces that were released, and runs that could not be checked.
    pub messages: Vec<String>,
    /// Why a workspace that should be gone is still there, by issue key.
    pub blocked: BTreeMap<String, String>,
}

/// Release every run whose work was delivered, finish interrupted releases, and note
/// agents that have gone. Closes the panes of finished agents. One unsafe workspace does
/// not stop the others.
pub async fn release_delivered(config: &Config, db: &Db) -> Result<Released> {
    let mut outcome = Released::default();
    if config.start.is_none() {
        return Ok(outcome); // a read-only profile may share this database
    }
    for run in db.open_runs().await? {
        if run.state != RunState::Active {
            continue;
        }
        let key = &run.issue_key;
        let log = |check: &str, result: &Result<()>| {
            log::outcome(check, Some(key), Some(&run.worktree_path), result);
        };
        let noted = async {
            if open_pane(&run).await?.is_none() {
                start::disconnected(db, &run).await?;
            }
            anyhow::Ok(())
        };
        let noted = noted.await;
        log("pane check", &noted);
        let blocked = match start::cleanup(config, &run).await {
            Ok(Cleanup::NotYet) => {
                log("cleanup", &Ok(()));
                let failed = noted.err().map(|e| format!("{key}: {e:#}"));
                outcome.messages.extend(failed);
                continue;
            }
            Ok(Cleanup::Due) => match finish(config, db, key).await {
                Ok(message) => {
                    log("cleanup", &Ok(()));
                    outcome.messages.push(message);
                    continue;
                }
                Err(e) => {
                    let reason = format!("{e:#}");
                    // Waiting for the agent is no failure.
                    let waits = reason == PANE_OPEN;
                    log("cleanup", &if waits { Ok(()) } else { Err(e) });
                    reason
                }
            },
            Ok(Cleanup::Missing) => {
                let reason = format!(
                    "its folder is missing, but git still lists it; `clabby release {key}` closes it"
                );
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
