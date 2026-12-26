//! Managed workspaces: joins the engine's start and release steps to Rex.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::events::EventBus;
use clabby_core::model::{Run, RunState};
use clabby_core::start::{self, Cleanup, Prepared, Review};

use crate::rex::{self, Activity, Pane};

/// Labels the pane of a refining session, before the issue key. The open pane is the only
/// record of it: once closed, nothing is left to resume or clean up.
const REFINE: &str = "Refine ";

/// Why a workspace is kept while its agent may still use it.
pub const PANE_OPEN: &str = "its agent pane is still open";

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
        reads.spawn(async move { (key, rex::activity(&pane).await) });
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
        let pane = pane(&run).ok().flatten();
        reads.spawn(async move {
            let activity = match pane {
                Some(pane) => rex::activity(&pane).await,
                None => Activity::Unknown,
            };
            (run.issue_key, activity)
        });
    }
    Ok(reads.join_all().await.into_iter().collect())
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
            let review = start::review(&config, &run).await;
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
    let closed = {
        let _lock = start::lock(config)?;
        let run = db.open_run(key).await?;
        let run = run.context("it has no workspace to release")?;
        match open_pane(&run).await? {
            Some(pane) => {
                if rex::activity(&pane).await != Activity::TurnFinished {
                    bail!(PANE_OPEN);
                }
                start::check_removable(config, &run).await?;
                // The checks can take seconds, enough for the operator to reply.
                if rex::activity(&pane).await != Activity::TurnFinished {
                    bail!(PANE_OPEN);
                }
                rex::close(&pane).await?;
                true
            }
            None => false,
        }
    };
    let mut released = try_release(config, db, key).await;
    // The programs in a closed pane take a moment to let go of the folder.
    for _ in 0..10 {
        if !closed || released.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        released = try_release(config, db, key).await;
    }
    released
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
        let noted = async {
            if open_pane(&run).await?.is_none() {
                start::disconnected(db, &run).await?;
            }
            anyhow::Ok(())
        };
        let noted = noted.await;
        let blocked = match start::cleanup(config, &run).await {
            Ok(Cleanup::NotYet) => {
                let failed = noted.err().map(|e| format!("{key}: {e:#}"));
                outcome.messages.extend(failed);
                continue;
            }
            Ok(Cleanup::Due) => match finish(config, db, key).await {
                Ok(message) => {
                    outcome.messages.push(message);
                    continue;
                }
                Err(e) => format!("{e:#}"),
            },
            Ok(Cleanup::Missing) => format!(
                "its folder is missing, but git still lists it; `clabby release {key}` closes it"
            ),
            Err(e) => {
                outcome.messages.push(format!("{key}: {e:#}"));
                continue;
            }
        };
        outcome.blocked.insert(key.clone(), blocked);
    }
    Ok(outcome)
}
