//! Managed workspaces: joins the engine's start and release steps to Rex.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::events::EventBus;
use clabby_core::model::{Run, RunState};
use clabby_core::start::{self, Prepared, Review};

use crate::rex::{self, Activity, Pane};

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

/// Start an agent on an issue, or continue an interrupted start.
pub async fn start(config: &Config, db: &Db, key: &str, agent: Option<&str>) -> Result<String> {
    let here = rex::here().await?;
    let here =
        here.context("run this inside a Rex session, so the agent has a pane to open beside")?;
    let _lock = start::lock(config)?;
    let (mut run, argv) = match start::prepare(db, config, &EventBus::new(), key, agent).await? {
        Prepared::Launch { run, argv } => (run, argv),
        Prepared::Running(run) => {
            return Ok(match open_pane(&run).await? {
                Some(_) => format!("{key} is already running {}", run.agent),
                None => format!(
                    "{key} was already started, but its pane is closed. Its work is in {}",
                    run.worktree_path
                ),
            });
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
            rex::launch(&here, &agents, &run.label(), cwd, &argv).await?
        }
    };
    start::launched(db, &mut run, serde_json::to_string(&pane)?).await?;
    Ok(format!(
        "Started {} on {key} in {}",
        run.agent, run.worktree_path
    ))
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
    let _lock = start::lock(config)?;
    let run = db.open_run(key).await?;
    let mut run = run.with_context(|| format!("{key} has no workspace to release"))?;
    if open_pane(&run).await?.is_some() {
        bail!("{key} was not released: its agent pane is still open");
    }
    start::release(db, config, &mut run)
        .await
        .with_context(|| format!("{key} was not released"))?;
    Ok(format!("Released {key}. Branch {} is kept", run.branch))
}

/// Release every run whose work was delivered, and note agents that have gone.
/// One unsafe workspace does not stop the others; each outcome is reported.
pub async fn release_delivered(config: &Config, db: &Db) -> Result<Vec<String>> {
    let mut messages = Vec::new();
    if config.start.is_none() {
        return Ok(messages); // a read-only profile may share this database
    }
    for run in db.open_runs().await? {
        if run.state != RunState::Active {
            continue;
        }
        let key = &run.issue_key;
        let outcome = async {
            if open_pane(&run).await?.is_none() {
                start::disconnected(db, &run).await?;
            }
            if start::is_delivered(config, &run).await? {
                return release(config, db, key).await.map(Some);
            }
            Ok(None)
        };
        match outcome.await {
            Ok(message) => messages.extend(message),
            Err(e) => messages.push(format!("{e:#}")),
        }
    }
    Ok(messages)
}
