//! clabby — headless command-center CLI.
//!
//! A thin driver over `clabby-core` (§7). Everything it does is also doable by the
//! future GUI through the same engine functions. UX-first (§10): the default
//! command (`status`) is the overview.

#![warn(clippy::all)]
#![forbid(unsafe_code)]
// Enforce the no-panic-in-production rule (§ error handling); tests may unwrap freely.
#![cfg_attr(not(test), warn(clippy::unwrap_used, clippy::expect_used))]
#![warn(clippy::dbg_macro)]
// Pedantic/style noise stays opt-out so velocity isn't taxed if pedantic is enabled later.
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::module_name_repetitions)]

mod board;
mod log;
mod render;
mod rex;
mod update;
mod workspace;

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use clap::Parser;
use tokio::sync::broadcast::error::RecvError;

use clabby::{Cli, Command, CronCmd, IssueCmd, LogsCmd, SessionCmd, WorktreeCmd};
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::engine::{self, TransitionOutcome};
use clabby_core::events::{Event, EventBus};
use clabby_core::{git, overview, session, sync};
use update::{Opened, Updates};

fn main() -> Result<()> {
    let cli = Cli::parse();
    let opened = Opened::take();
    // Asked for before an update can replace the file.
    let _ = update::program();
    if matches!(cli.command, Command::Board) {
        board::require_terminal()?;
        if opened.is_none() && update::release().is_some() {
            // Found only once, so that a restart can't open another project.
            let found = match cli.config {
                Some(_) => None,
                None => Some(load_config(None)?.root_dir.join("clabby.toml")),
            };
            std::process::exit(update::supervise(found)?);
        }
    }
    let config = cli.config.clone();
    let reopens = move || {
        if let Some(path) = config.as_deref().filter(|path| !path.exists()) {
            // The board shows only what to do, and the log also the path.
            let name = path.file_name().unwrap_or(path.as_os_str());
            let restore = anyhow!("restore {}", name.to_string_lossy());
            return Err(restore.context(format!("{} is missing", path.display())));
        }
        load_config(config.as_deref()).map(drop)
    };
    start(cli, Updates::new(opened, reopens))
}

#[tokio::main]
async fn start(cli: Cli, updates: Option<Updates>) -> Result<()> {
    if let Command::Done { undo } = cli.command {
        return cmd_done(undo).await; // its pane may be outside the project's folder
    }
    if let Command::Report { step } = cli.command {
        return workspace::report(step).await;
    }
    let config = load_config(cli.config.as_deref())?;
    let log = log::install(&config, &cli.command);
    let key = issue_key(&cli.command).map(str::to_owned);
    let key = key.as_deref();

    let db = Db::connect(config.db_file()).await;
    let db = db.context("opening database");
    let given = given_worktree(&cli.command, &config);
    log::outcome("command", key, given.as_deref(), &db);
    let db = db?;
    let Some(key) = key else {
        return workspace::logged(
            &db,
            "command",
            None,
            run(cli.command, &config, &db, updates),
        )
        .await;
    };
    let known = async || match &given {
        Some(path) => Some(path.clone()),
        None => db.worktree_path(key).await,
    };
    log.about(key, known().await);
    let result = run(cli.command, &config, &db, updates).await;
    // Asked again, because the command may have created it.
    log::outcome("command", Some(key), known().await.as_deref(), &result);
    result
}

/// The worktree that a command names itself, before the database knows it.
fn given_worktree(command: &Command, config: &Config) -> Option<String> {
    match command {
        Command::Session(SessionCmd::Attach { worktree, .. }) => Some(worktree.clone()),
        Command::Worktree(WorktreeCmd::Add { key, path, .. }) => {
            let default = || config.worktrees_dir().join(key);
            let path = path.clone().unwrap_or_else(default);
            Some(path.to_string_lossy().into_owned())
        }
        _ => None,
    }
}

/// The issue that a command is about, if it is about one.
fn issue_key(command: &Command) -> Option<&str> {
    match command {
        Command::Start { key, .. }
        | Command::Refine { key, .. }
        | Command::Issue(IssueCmd::SetStatus { key, .. })
        | Command::Session(SessionCmd::Spawn { key, .. } | SessionCmd::Attach { key, .. })
        | Command::Worktree(WorktreeCmd::Add { key, .. })
        | Command::Move { key, .. }
        | Command::Override { key, .. } => Some(key),
        Command::Focus { key } | Command::Release { key } => key.as_deref(),
        _ => None,
    }
}

async fn run(command: Command, config: &Config, db: &Db, updates: Option<Updates>) -> Result<()> {
    match command {
        Command::Sync => cmd_sync(config, db).await,
        Command::Status { watch } => cmd_status(config, db, watch).await,
        Command::Board => board::run(config, db, updates).await,
        Command::Start { key, agent } => {
            let message = workspace::start(config, db, &key, agent.as_deref()).await?;
            println!("{message}");
            Ok(())
        }
        Command::Refine { key, agent } => {
            let refine = workspace::refine(config, db, Some(&key), agent.as_deref(), None, false);
            let (pane, was_open) = refine.await?;
            if was_open {
                rex::focus(&pane).await?;
            }
            Ok(())
        }
        Command::Done { undo } => cmd_done(undo).await,
        Command::Report { step } => workspace::report(step).await,
        Command::Focus { key } => match key {
            Some(key) => rex::focus(&workspace::agent_pane(db, &key).await?)
                .await
                .with_context(|| format!("cannot focus {key}")),
            None => board::focus(config).await,
        },
        Command::Release { key: Some(key) } => {
            println!("{}", workspace::release(config, db, &key).await?);
            Ok(())
        }
        Command::Release { key: None } => {
            let outcome = workspace::release_delivered(config, db, None).await?;
            for message in outcome.messages {
                println!("{message}");
            }
            for (key, reason) in outcome.blocked {
                println!("{key} was not released: {reason}");
            }
            if let Some(error) = outcome.error {
                return Err(anyhow!(error));
            }
            Ok(())
        }
        Command::Issue(IssueCmd::SetStatus { key, status }) => {
            sync::push_status(db, config, &key, &status).await?;
            println!("Pushed {key} -> {status}");
            Ok(())
        }
        Command::Session(cmd) => cmd_session(config, db, cmd).await,
        Command::Worktree(cmd) => cmd_worktree(config, db, cmd).await,
        Command::Logs(LogsCmd::Tail { session_id, lines }) => {
            let rows = db.tail_logs(session_id, lines).await?;
            if rows.is_empty() {
                println!("(no log lines for session {session_id})");
            }
            for (stream, line, ts) in rows {
                let marker = if stream == "stderr" { "!" } else { " " };
                println!("{} {marker} {line}", ts.format("%H:%M:%S"));
            }
            Ok(())
        }
        Command::Cron(CronCmd::Run { once }) => cmd_cron_run(config, db, once).await,
        Command::Move { key, to } => cmd_move(config, db, &key, &to).await,
        Command::Override { key, reason } => cmd_override(config, db, &key, &reason).await,
    }
}

/// Subscribe to the event bus and print streamed agent log lines live (§7: core
/// only publishes). Returns a handle to await after dropping the bus.
fn spawn_log_printer(bus: &EventBus) -> tokio::task::JoinHandle<()> {
    let mut rx = bus.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(Event::SessionLog { stream, line, .. }) => {
                    if stream == "stderr" {
                        eprintln!("{line}");
                    } else {
                        println!("{line}");
                    }
                }
                Ok(_) => {}
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    })
}

/// Say how a move ended. If a step blocked it, this ends the command.
async fn report_outcome(db: &Db, o: &TransitionOutcome) {
    if o.completed {
        println!(
            "Moved {} : {} -> {}  (transition #{})",
            o.issue_key, o.from, o.to, o.transition_run_id
        );
    } else if let Some(b) = &o.blocked {
        println!("BLOCKED moving {} : {} -> {}", o.issue_key, o.from, o.to);
        println!("  required step '{}' failed: {}", b.step_id, b.error);
        println!(
            "  override with: clabby override {} --reason \"...\"",
            o.issue_key
        );
        let failed = anyhow!("required step '{}' failed: {}", b.step_id, b.error);
        let worktree = db.worktree_path(&o.issue_key).await;
        let (key, worktree) = (Some(o.issue_key.as_str()), worktree.as_deref());
        log::outcome::<()>("command", key, worktree, &Err(failed));
        // Gate worked as designed, but signal "did not complete" to scripts.
        std::process::exit(1);
    }
}

async fn cmd_move(config: &Config, db: &Db, key: &str, to: &str) -> Result<()> {
    let bus = EventBus::new();
    let printer = spawn_log_printer(&bus);
    let outcome = engine::transition(db, config, &bus, key, to).await;
    drop(bus);
    let _ = printer.await;

    let outcome = outcome?;
    report_outcome(db, &outcome).await;
    Ok(())
}

async fn cmd_override(config: &Config, db: &Db, key: &str, reason: &str) -> Result<()> {
    let bus = EventBus::new();
    let printer = spawn_log_printer(&bus);
    let outcome = engine::override_for_issue(db, config, &bus, key, reason).await;
    drop(bus);
    let _ = printer.await;

    let outcome = outcome?;
    println!("Override recorded for {key} (reason logged to audit).");
    report_outcome(db, &outcome).await;
    Ok(())
}

/// Load config (explicit path or discovered).
fn load_config(path: Option<&Path>) -> Result<Config> {
    match path {
        Some(p) => Config::load(p).with_context(|| format!("loading config {}", p.display())),
        None => Config::discover(std::env::current_dir()?)
            .context("discovering clabby.toml (use --config to point at one)"),
    }
}

async fn cmd_done(undo: bool) -> Result<()> {
    if let Some(message) = workspace::done(undo).await? {
        println!("{message}");
    }
    Ok(())
}

async fn cmd_sync(config: &Config, db: &Db) -> Result<()> {
    let bus = EventBus::new();
    let outcome = sync::sync(db, config, &bus).await?;
    println!(
        "Synced {} issue(s); {} diverged.",
        outcome.fetched, outcome.diverged
    );
    for k in &outcome.diverged_keys {
        println!("  ! {k} changed in the tracker since our last push");
    }
    Ok(())
}

async fn cmd_status(config: &Config, db: &Db, watch: bool) -> Result<()> {
    if !watch {
        let rows = overview::build(db).await?;
        print!("{}", render::overview_table(&rows));
        return Ok(());
    }

    use std::io::Write;
    loop {
        let rows = overview::build(db).await?;
        print!("\x1b[2J\x1b[H");
        println!(
            "clabby — {}   (watching, Ctrl-C to exit)\n",
            config.project.name
        );
        print!("{}", render::overview_table(&rows));
        std::io::stdout().flush().ok();
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

async fn cmd_session(config: &Config, db: &Db, cmd: SessionCmd) -> Result<()> {
    match cmd {
        SessionCmd::Spawn { key, agent } => {
            let bus = EventBus::new();
            let printer = spawn_log_printer(&bus);
            let result = session::run_managed(db, &bus, config, &key, &agent).await;
            drop(bus); // closes the channel so the printer task ends
            let _ = printer.await;

            let s = result?;
            println!(
                "\nSession {} finished: {} (exit {})",
                s.id,
                s.status,
                s.exit_code
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "?".to_string())
            );
            Ok(())
        }
        SessionCmd::Attach {
            key,
            worktree,
            branch,
            log,
        } => {
            let s = session::attach(db, &key, &worktree, branch.as_deref(), log.as_deref()).await?;
            println!(
                "Attached external session {} to {key} (worktree {worktree})",
                s.id
            );
            Ok(())
        }
        SessionCmd::List => {
            let sessions = db.list_sessions().await?;
            if sessions.is_empty() {
                println!("(no sessions)");
            }
            for s in sessions {
                let line = format!(
                    "{:>4}  {:8}  {:8}  {:10}  {}",
                    s.id,
                    s.kind.as_str(),
                    s.status.as_str(),
                    s.issue_key,
                    s.worktree_path.unwrap_or_default()
                );
                println!("{}", line.trim_end());
            }
            Ok(())
        }
    }
}

async fn cmd_worktree(config: &Config, db: &Db, cmd: WorktreeCmd) -> Result<()> {
    match cmd {
        WorktreeCmd::Add {
            key,
            branch,
            base,
            path,
        } => {
            let path = match path {
                Some(p) => p,
                None => config.worktrees_dir().join(&key),
            };
            let branch_name = branch.unwrap_or_else(|| key.clone());
            let repo = config.repo_dir();
            let mut wt = git::add_worktree(
                &repo,
                &path,
                Some(&branch_name),
                true,
                base.as_deref(),
                None,
            )
            .await?;
            wt.issue_key = Some(key.clone());
            db.upsert_worktree(&wt).await?;
            println!(
                "Created worktree {} on branch {branch_name} for {key}",
                path.display()
            );
            Ok(())
        }
        WorktreeCmd::List => {
            let wts = db.list_worktrees().await?;
            if wts.is_empty() {
                println!("(no worktrees)");
            }
            for w in wts {
                println!(
                    "{:30}  {:20}  {}",
                    w.path,
                    w.branch.unwrap_or_default(),
                    w.issue_key.unwrap_or_default()
                );
            }
            Ok(())
        }
    }
}

async fn cmd_cron_run(config: &Config, db: &Db, once: bool) -> Result<()> {
    use tokio_cron_scheduler::{Job, JobScheduler};

    if config.cron.is_empty() {
        println!("No [[cron]] jobs configured in clabby.toml.");
        return Ok(());
    }

    let bus = EventBus::new();

    if once {
        for c in &config.cron {
            println!("Running '{}' once...", c.action);
            run_cron_action(db, config, &bus, &c.action).await;
        }
        let total = db.count_cron_runs().await?;
        println!("Done. {total} cron run(s) recorded in total.");
        return Ok(());
    }

    let sched = JobScheduler::new().await?;

    for c in &config.cron {
        let action = c.action.clone();
        let schedule = c.schedule.clone();
        let db = db.clone();
        let config = config.clone();
        let bus = bus.clone();

        let job = Job::new_async(schedule.as_str(), move |_uuid, _lock| {
            let db = db.clone();
            let config = config.clone();
            let bus = bus.clone();
            let action = action.clone();
            Box::pin(async move {
                run_cron_action(&db, &config, &bus, &action).await;
            })
        })?;
        sched.add(job).await?;
        println!("Scheduled '{}' on '{}'", c.action, c.schedule);
    }

    sched.start().await?;
    println!("Scheduler running. Press Ctrl-C to stop.");
    tokio::signal::ctrl_c().await?;
    println!("Stopping scheduler.");
    Ok(())
}

/// Dispatch a cron action by name and record the run. Adding new actions here is
/// the only code change needed to extend the scheduler (§11).
async fn run_cron_action(db: &Db, config: &Config, bus: &EventBus, action: &str) {
    let result = match action {
        "sync" => match sync::sync(db, config, bus).await {
            Ok(o) => Ok(format!("fetched {} diverged {}", o.fetched, o.diverged)),
            Err(e) => Err(e.into()),
        },
        _ => Err(anyhow!("unknown cron action")),
    };
    log::outcome(&format!("cron action '{action}'"), None, None, &result);
    log::no_crash();
    let ok = result.is_ok();
    let detail = result.unwrap_or_else(|e| e.to_string());
    let _ = db.insert_cron_run(action, ok, Some(&detail)).await;
}
