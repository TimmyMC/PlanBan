//! `clabby board` — the overview as a keyboard-driven terminal board.
//!
//! Presentation (§7): core supplies the rows, this module lays them out, and
//! `workspace` carries out starts and releases.
//! [`event_loop`] is generic over the backend and input source so tests drive the
//! real loop headlessly (§8).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Local, Utc};
use clabby::{Report, Step};
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::events::EventBus;
use clabby_core::model::{Issue, SessionStatus};
use clabby_core::overview::{self, OverviewRow};
use clabby_core::start::{Review, Selection, Wait};
use clabby_core::sync;
use ratatui::backend::Backend;
use ratatui::crossterm::event::{
    self, DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture, Event,
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, HighlightSpacing, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::time::{interval, sleep_until, Instant, MissedTickBehavior};

use crate::log::{self, Expected};
use crate::render::{git_cell, session_cell};
use crate::rex::{self, Activity, Pane};
use crate::update::{self, Found, How, Updates};
use crate::workspace::{self, Asking, Refining, Released, Reviews};

mod others;
mod phone;
mod timer;

use others::Others;
use timer::Timer;

const COLUMN_WIDTH: u16 = 28;
const NO_AGENT: &str = "no agent";
/// Why a cleanup is still blocked once its agent has finished.
const NEEDS_SYNC: &str = "waiting for a sync";
/// Said on a phone once a refining pane opened. It is over with the next key or tap.
const OPENED: &str = "opened; swipe to its pane";
const OUTSIDE: &str = "started outside Clabby";
const POLL: Duration = Duration::from_secs(2);
/// How often to check what the operator is looking at or an agent is changing.
const FAST: Duration = Duration::from_secs(10);
/// How often to check issues and pull requests otherwise.
const SYNC: Duration = Duration::from_secs(5 * 60);
const REVIEW: Duration = Duration::from_secs(60);
/// How often to look for an issue to start when nothing is known to have changed. This costs
/// several times more than a sync.
const LOOK: Duration = Duration::from_secs(5 * 60);
/// How long the board counts as in use after the last sign of the operator.
const IN_USE: Duration = Duration::from_secs(2 * 60);

/// How often to look for a new release.
const RELEASE: Duration = Duration::from_secs(60 * 60);
/// How long the board has to be left alone before it restarts by itself.
const UNTOUCHED: Duration = Duration::from_secs(60);
/// How long the board says that it was updated.
const BRIEFLY: Duration = Duration::from_secs(10);

/// Fail early, before touching the project, when there is no terminal to draw on.
pub fn require_terminal() -> Result<()> {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return Ok(());
    }
    bail!("`clabby board` needs an interactive terminal; use `clabby status` instead")
}

pub async fn run(config: &Config, db: &Db, updates: Option<Updates>) -> Result<()> {
    let mut terminal = ratatui::try_init()?;
    // Ratatui restores its part of the terminal in a crash, but not what the phone layout adds.
    let restore = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        reset_terminal();
        restore(info);
    }));
    let (tx, input) = mpsc::unbounded_channel();
    // Blocks in `read` until the process exits; the board is the last thing it runs.
    std::thread::spawn(move || {
        loop {
            let event = event::read().map_err(anyhow::Error::from);
            log::outcome("reading input", None, None, &event);
            // Without input the board closes.
            if event.map_or(true, |event| tx.send(event).is_err()) {
                break;
            }
        }
    });
    // Without it the first input after a while does the same.
    let _ = execute!(io::stdout(), EnableFocusChange);
    let result = event_loop(
        &mut terminal,
        input,
        config,
        db,
        io::stdout(),
        capture_mouse,
        updates,
    )
    .await;
    reset_terminal();
    ratatui::restore();
    if let End::Restart = result? {
        std::process::exit(update::RESTART);
    }
    Ok(())
}

pub fn reset_terminal() {
    let _ = execute!(io::stdout(), DisableFocusChange);
    // Fails if it was never on, which is fine.
    let _ = capture_mouse(false);
    if std::env::var_os("REX_BLOCK").is_some() {
        let _ = phone::remove_picture(&mut io::stdout());
    }
}

/// Ask the terminal for taps and swipes. It then stops selecting text with the mouse,
/// so only the phone layout does this.
fn capture_mouse(on: bool) -> io::Result<()> {
    if on {
        execute!(io::stdout(), EnableMouseCapture)
    } else {
        execute!(io::stdout(), DisableMouseCapture)
    }
}

#[derive(Debug, PartialEq)]
enum End {
    Quit,
    /// To continue with the program that is installed by now.
    Restart,
}

async fn event_loop<B>(
    terminal: &mut Terminal<B>,
    mut input: mpsc::UnboundedReceiver<Event>,
    config: &Config,
    db: &Db,
    mut out: impl Write,
    capture_mouse: fn(bool) -> io::Result<()>,
    mut updates: Option<Updates>,
) -> Result<End>
where
    B: Backend,
    B::Error: Send + Sync + 'static,
{
    let file = saved_file(config);
    let file_of = |u: &Updates| file.with_extension(format!("{}.json", u.opened().waiting));
    let kept_file = updates.as_ref().map(file_of);
    // Its file stays until this version has started, for the one that returns if it doesn't.
    let kept = updates.as_ref().filter(|u| u.opened().how != How::Normally);
    let kept = kept.and_then(|u| load_saved::<Option<Kept>>(&file_of(u)));
    let known = kept.as_ref().map(|kept| kept.saved.clone());
    let mut saved = Saved {
        pane: None,
        ..known.unwrap_or_else(|| load_saved(&file))
    };
    let mut stored = None;
    let states = config.states.iter().map(|s| s.name.clone()).collect();
    let mut board = Board::new(&config.project.name, states);
    board.selected.clone_from(&saved.selected);
    if let Some(start) = &config.start {
        board.starters = start.launch.keys().cloned().collect();
        board.starters.sort();
        let known = |agent: &String| board.starters.contains(agent);
        let agent = saved.agent.take().filter(known);
        board.starter = agent.or_else(|| Some(start.agent.clone()));
        board.first = vec![start.claim.clone(), start.from.clone()];
    }
    if let Some(refine) = &config.refine {
        board.refinable.clone_from(&refine.from);
        board.ideas = !refine.idea.is_empty();
    }
    board.others.configured = config.tracker.map.others.is_some();
    let asking: RefCell<Option<Asking>> = RefCell::default();
    if let Some(mut kept) = kept {
        asking.replace(kept.asking.take());
        board.restore(kept, overview::build(db).await?);
    } else {
        board.set_rows(overview::build(db).await?);
    }

    let mut job: Option<Job> = None;
    board.syncing = true;
    // Rex may be slow or unreachable, so every call to it runs beside the input.
    let mut here: Option<Task<Result<Option<Pane>>>> = Some(Box::pin(rex::here()));
    // Ends with what to tell the operator, if anything.
    let mut focusing: Option<Task<Result<Option<String>>>> = None;
    let mut polling: Option<Task<Polled>> = None;
    let mut ticks = interval(POLL);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut reviewing: Option<Task<Result<Reviews>>> = None;
    let (mut syncs, mut reviews, mut looks) = (Timer::new(), Timer::new(), Timer::new());
    let starts_alone = config.start.as_ref().is_some_and(|s| s.next.is_some());
    // Opening the board is a sign of the operator too.
    let mut used = Instant::now();
    let since = used;
    let mut checks = Timer::new();
    let mut started = false;
    let mut tried = used;
    let mut not_updated: Option<String> = None;
    match updates.as_ref().map(|u| (u.opened().how, u)) {
        Some((How::Updated, updates)) => board.updated = Some(updates.updated()),
        Some((How::Failed, updates)) => {
            let failed: Result<()> = Err(anyhow!(updates.went_back()));
            log::outcome("updating Clabby", None, None, &failed);
            board.notice = Some(updates.went_back());
        }
        _ => {}
    }
    let mut checking: Option<Task<Result<Found>>> = None;
    // The issue that is being started, and the agent to use while it still waits for a job.
    let mut starting: Option<String> = None;
    let mut waiting: Option<Option<String>> = None;
    let mut work = None;
    let mut linked = None;
    let mut measuring: Option<Task<Result<(u16, u16)>>> = None;
    let mut measured = false;
    let mut size = terminal.size()?;
    let mut shown: Option<phone::Picture> = None;
    // Clearing the screen may or may not remove a picture.
    let mut stale = false;
    loop {
        // Save as it changes: closing the pane kills the process without a quit.
        saved.selected.clone_from(&board.selected);
        saved.agent.clone_from(&board.starter);
        if stored.as_ref() != Some(&saved) {
            let result = save(&file, &saved);
            log::outcome("saving the selection", None, None, &result);
            if let Err(e) = result {
                board.notice = Some(format!("could not save selection: {e}"));
            }
            stored = Some(saved.clone());
        }
        let narrow = terminal.size()?.width < phone::BELOW_WIDTH;
        if narrow != board.narrow {
            capture_mouse(narrow)?;
            board.set_narrow(narrow);
        }
        if size != terminal.size()? {
            size = terminal.size()?;
            stale = true;
            measured = false;
        }
        // It depends on the device that shows the pane, which can change without a resize.
        if let (true, false, None, Some(pane)) = (narrow, measured, &measuring, &saved.pane) {
            measuring = Some(measure(pane.clone()));
            measured = true;
        }

        let now = Instant::now();
        if now >= since + BRIEFLY {
            board.updated = None;
        }
        if let Some(updates) = &mut updates {
            if !started && now >= since + update::STARTED {
                let reported = updates.started();
                log::outcome("reporting the start", None, None, &reported);
                if reported.is_ok() {
                    forget(&kept_file);
                }
                // After the limit, nobody waits for it anymore.
                started = reported.is_ok() || now >= since + update::START_LIMIT;
            }
            let busy = job.is_some() || starting.is_some() || focusing.is_some();
            if now >= used.max(tried) + UNTOUCHED && !busy && input.is_empty() {
                let installed = updates.install();
                log::outcome("installing an update", None, None, &installed);
                if installed.is_ok() {
                    let over = not_updated.take();
                    board.notice.take_if(|n| over.as_ref() == Some(n));
                }
                match installed {
                    Ok(true) => {
                        board
                            .notice
                            .take_if(|notice| *notice == updates.went_back());
                        let kept = board.keep(saved, asking.take());
                        let result = kept_file.map_or(Ok(()), |file| save(&file, &kept));
                        log::outcome("saving the selection", None, None, &result);
                        return Ok(End::Restart);
                    }
                    Ok(false) => {}
                    Err(e) => {
                        tried = now;
                        // The log has the rest. A desktop shows only one line.
                        let failed = Some(format!("could not update: {}", e.root_cause()));
                        // The same failure must not cover newer messages.
                        if board.notice.is_none() || not_updated != failed {
                            board.notice.clone_from(&failed);
                        }
                        not_updated = failed;
                    }
                }
            }
            // By then, the waiting process has noted a version that did not start.
            let ready = now >= since + BRIEFLY;
            if ready && checking.is_none() && updates.build.is_none() && checks.due(RELEASE) <= now
            {
                checks.begin();
                checking = Some(Box::pin(updates.check()));
            }
        }
        let in_use = now < used + IN_USE;
        let working = board.agents.values().any(|a| *a == Activity::Working);
        let sync_every = if in_use { FAST } else { SYNC };
        let review_every = if in_use || working { FAST } else { REVIEW };
        let looks_now = starts_alone && board.fresh;
        // Goes before a regular sync, or slow syncs would keep it waiting.
        let look = looks_now && looks.due(LOOK) <= now;
        if job.is_none() {
            if let (Some(key), Some(agent)) = (&starting, waiting.take()) {
                board.starting(key);
                let key = key.clone();
                job = Some(Box::pin(start_job(
                    config,
                    db,
                    key,
                    agent,
                    board.synced_from,
                )));
            } else if syncs.due(sync_every) <= now && (syncs.asked() || !look) {
                syncs.begin();
                board.sync_begins();
                job = Some(Box::pin(sync_job(config, db)));
            } else if look {
                looks.begin();
                job = Some(Box::pin(next_job(
                    config,
                    db,
                    board.blocked.clone(),
                    board.requeued.clone(),
                )));
            }
        }
        if reviewing.is_none() && reviews.due(review_every) <= now {
            reviews.begin();
            reviewing = Some(Box::pin(workspace::reviews(config, db)));
        }
        // What is under way wakes the loop when it ends.
        let mut wake = now + LOOK;
        if job.is_none() {
            wake = wake.min(syncs.due(sync_every));
            if looks_now {
                wake = wake.min(looks.due(LOOK));
            }
        }
        if reviewing.is_none() {
            wake = wake.min(reviews.due(review_every));
        }

        let mut screen = phone::Drawn::default();
        let mut drawn = terminal.draw(|frame| screen = board.draw(frame))?;
        board.drawn(&screen);
        let link = board.issue_link(&screen.hits);
        let area = link.map(|(area, _)| area);
        if linked.is_some() && linked != area {
            // Ratatui skips unchanged cells, which would stay part of the old link.
            // `clear` would ask for the cursor position, but on Linux and macOS the thread
            // that reads the input keeps the answer from arriving.
            terminal.resize(size.into())?;
            drawn = terminal.draw(|frame| screen = board.draw(frame))?;
            stale = true;
        }
        if let Some((area, url)) = link {
            phone::write_link(&mut out, drawn.buffer, area, url)?;
        }
        linked = area;
        // One flick selects many issues; only the last one needs its picture.
        let changed = shown != screen.chips || (stale && shown.is_some());
        if changed && input.is_empty() {
            match &screen.chips {
                Some(picture) => picture.write(&mut out)?,
                None => phone::remove_picture(&mut out)?,
            }
            shown = screen.chips.take();
            stale = false;
        }
        tokio::select! {
            event = input.recv() => {
                let Some(event) = event else { return Ok(End::Quit) };
                let focused = event == Event::FocusGained;
                if focused || is_input(&event) {
                    let returned = used.elapsed() >= IN_USE;
                    if focused || returned {
                        syncs.soon();
                        reviews.soon();
                    }
                    if returned {
                        looks.soon();
                    }
                    used = Instant::now();
                }
                if let (true, Some(updates)) = (is_input(&event), &updates) {
                    board.notice.take_if(|notice| *notice == updates.went_back());
                }
                let action = match event {
                    Event::Key(key) => board.on_key(key),
                    Event::Mouse(mouse) if board.narrow => board.on_mouse(mouse, &screen.hits),
                    _ => continue, // a resize just redraws
                };
                match board.for_idea(action) {
                    Action::Quit => {
                        forget(&kept_file);
                        return Ok(End::Quit);
                    }
                    Action::Refresh => {
                        board.refresh(starting.is_some());
                        syncs.now();
                        reviews.now();
                    }
                    Action::Start(key) => match &starting {
                        Some(other) if *other != key => {
                            let busy = format!("busy with {other}; press s again when it finishes");
                            board.notice = Some(busy);
                        }
                        under_way => {
                            if under_way.is_none() {
                                waiting = Some(board.starter.clone());
                            }
                            board.starting(&key);
                            starting = Some(key);
                        }
                    }
                    Action::Focus(key) => {
                        focusing = Some(Box::pin(async move {
                            let go = async {
                                let device = rex::device().await?;
                                let pane = workspace::agent_pane(db, &key).await?;
                                let shown = rex::show(&pane, &device).await;
                                shown.with_context(|| format!("cannot go to {key}"))?;
                                Ok(None)
                            };
                            workspace::logged(db, "focus", Some(&key), go).await
                        }));
                    }
                    // Dropping one that is about to open a pane could open a second one.
                    Action::Refine(_) | Action::Show(_) if focusing.is_some() => {
                        board.notice = Some("busy; try again in a moment".to_owned());
                    }
                    Action::Show(pane) => {
                        focusing = Some(Box::pin(async move {
                            let show = async { rex::show(&pane, &rex::device().await?).await };
                            workspace::logged(db, "going to an idea", None, show).await?;
                            Ok(None)
                        }));
                    }
                    Action::Refine(key) => {
                        board.notice = Some(match &key {
                            Some(key) => format!("opening {key} to refine it…"),
                            None => "opening a pane for your idea…".to_owned(),
                        });
                        let agent = board.starter.clone();
                        let other = key.as_deref().is_some_and(|key| board.is_other(key));
                        let asking = &asking;
                        focusing = Some(Box::pin(async move {
                            let refine = async {
                                let device = rex::device().await;
                                let asked = asking.borrow().as_ref().map(|a| a.pane.clone());
                                let (key, agent) = (key.as_deref(), agent.as_deref());
                                let asked = asked.as_ref();
                                let refine = workspace::refine(config, db, key, agent, asked, other);
                                let (pane, was_open) = refine.await?;
                                if !was_open {
                                    if key.is_none() {
                                        let pane = pane.clone();
                                        *asking.borrow_mut() = Some(Asking { pane, rested: false });
                                    }
                                    if !narrow {
                                        return Ok(None);
                                    }
                                    // A phone does not follow the focus by itself. The operator
                                    // chose this for a new idea only, see AGENTS.md.
                                    if key.is_some() {
                                        return Ok(Some(OPENED.to_owned()));
                                    }
                                    let shown = async { rex::show(&pane, &device?).await }.await;
                                    log::outcome("showing a new pane", None, None, &shown);
                                    let hidden = |e| format!("opened, but not shown: {e:#}");
                                    return Ok(shown.err().map(hidden));
                                }
                                let shown = rex::show(&pane, &device?).await;
                                shown.context("cannot go to the refining session")?;
                                Ok(None)
                            };
                            workspace::logged(db, "refine", key.as_deref(), refine).await
                        }));
                    }
                    Action::Open(url) => {
                        focusing = Some(Box::pin(async move {
                            workspace::logged(db, "opening a page", None, rex::open(&url)).await?;
                            Ok(None)
                        }));
                    }
                    Action::None => {}
                }
            }
            // Outside Rex, or if Rex fails, the board still works; only focusing it does not.
            pane = finished(&mut here) => {
                here = None;
                log::outcome("finding the board's pane", None, None, &pane);
                saved.pane = pane.ok().flatten();
            }
            // Without a size the chips stay text, as in any other terminal.
            cell = finished(&mut measuring) => {
                measuring = None;
                log::outcome("measuring the pane", None, None, &cell);
                board.cell = cell.ok().or(board.cell);
            }
            focused = finished(&mut focusing) => {
                focusing = None;
                board.notice = match focused {
                    Ok(message) => message,
                    Err(e) => Some(format!("{e:#}")),
                };
            }
            // Without the board's pane it would find no ideas.
            _ = ticks.tick(), if polling.is_none() && here.is_none() => {
                measured = false;
                let here = saved.pane.clone();
                polling = Some(Box::pin(async move {
                    let refining = workspace::refining(config, here);
                    // The report first, so that work that went on since shows as a working agent.
                    let agents = async {
                        let steps = workspace::steps(db).await;
                        (steps, workspace::activities(config, db).await)
                    };
                    tokio::join!(agents, refining)
                }));
            }
            () = sleep_until(wake) => {}
            ((steps, agents), refining) = finished(&mut polling) => {
                polling = None;
                log::outcome("checking reports", None, None, &steps);
                log::outcome("checking agents", None, None, &agents);
                log::outcome("checking refining sessions", None, None, &refining);
                board.set_agents(agents);
                if let Ok(steps) = steps {
                    board.set_steps(steps);
                }
                if board.unblock_finished() {
                    // If it still finds the pane in use, the next poll asks again.
                    syncs.soon();
                }
                if refining.as_ref().is_ok_and(|r| r.closed) {
                    syncs.soon(); // to show the issue that was saved there
                }
                if let Ok(refining) = &refining {
                    asking.borrow_mut().take_if(|a| !a.still(&refining.ideas));
                }
                board.set_refining(refining);
            }
            found = finished(&mut checking) => {
                checking = None;
                checks.end(found.is_ok());
                log::outcome("looking for a new release", None, None, &found);
                // Without an answer, what was known still holds.
                if let (Ok(found), Some(updates)) = (found, &mut updates) {
                    log::outcome("checking a new release", None, None, &found.build);
                    board.release = match &found.build {
                        Err(e) => Some(e.to_string()),
                        Ok(_) => found.major.map(update::newer_major),
                    };
                    updates.build = found.build.ok().flatten();
                }
            }
            found = finished(&mut reviewing) => {
                reviewing = None;
                reviews.end(found.as_ref().is_ok_and(|r| r.answered));
                log::outcome("checking reviews", None, None, &found);
                board.set_reviews(found.map(|r| r.found));
            }
            done = finished(&mut job) => {
                job = None;
                match done {
                    Done::Sync(result) => {
                        syncs.end(result.as_ref().is_ok_and(|s| s.released.error.is_none()));
                        if let Ok(synced) = &result {
                            let found = Some(synced.work());
                            if found != work {
                                work = found;
                                looks.soon();
                            }
                        }
                        board.finish_sync(result);
                    }
                    Done::Next(next) => {
                        looks.end(next.is_ok());
                        match next {
                            Ok(selection) => {
                                board.waiting = selection.waiting;
                                if let Some(key) = selection.key {
                                    if starting.is_some() {
                                        // The selector did not know about the pending start.
                                        looks.soon();
                                    } else {
                                        starting = Some(key);
                                        waiting = Some(board.starter.clone());
                                    }
                                }
                            }
                            Err(e) => {
                                board.waiting.clear();
                                let failed = "could not look for an issue to start";
                                board.notice = Some(format!("{failed}: {e:#}"));
                            }
                        }
                    }
                    Done::Start(message, rows, agents) => {
                        starting = None;
                        board.notice = Some(message);
                        // With the new status, or the issue would seem started by someone else.
                        board.set_agents(agents);
                        polling = None; // it may have looked before the start ended
                        log::outcome("reading issues", None, None, &rows);
                        if let Ok(rows) = rows {
                            board.set_rows(rows);
                        }
                    }
                }
            }
        }
    }
}

/// Whether the operator did something. Moving a mouse across the board is not enough.
fn is_input(event: &Event) -> bool {
    match event {
        Event::Key(key) => key.kind != KeyEventKind::Release,
        Event::Mouse(mouse) => mouse.kind != MouseEventKind::Moved,
        _ => false,
    }
}

/// Live states by issue key.
type Activities = HashMap<String, Activity>;

/// What a look at every agent found.
type Polled = ((Result<Steps>, Result<Activities>), Result<Refining>);

/// What agents reported, by issue key.
type Steps = HashMap<String, Report>;

/// What agents had reported when they last stopped, and whether they went on since.
type Rested = HashMap<String, (Report, bool)>;

type Task<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

fn measure<'a>(pane: Pane) -> Task<'a, Result<(u16, u16)>> {
    Box::pin(async move { rex::cell_size(&pane).await })
}

/// Background work. One job runs at a time, so a start never races a sync.
type Job<'a> = Task<'a, Done>;

/// The task's result, or never if there is no task.
async fn finished<T>(task: &mut Option<Task<'_, T>>) -> T {
    match task {
        Some(task) => task.await,
        None => std::future::pending().await,
    }
}

enum Done {
    Sync(Result<Synced>),
    /// The issue to start without asking, if any.
    Next(Result<Selection>),
    Start(String, Result<Vec<OverviewRow>>, Result<Activities>),
}

struct Synced {
    synced_from: Option<DateTime<Utc>>,
    skipped: usize,
    rows: Vec<OverviewRow>,
    /// Open issues that the tracker reports outside the workflow.
    others: Vec<Issue>,
    /// Issues with an open run.
    open: BTreeSet<String>,
    released: Released,
}

impl Synced {
    /// What decides which issue can start: the issues, and those with undelivered work.
    fn work(&self) -> (Vec<Issue>, BTreeSet<String>) {
        let issues = self.rows.iter().map(|r| Issue {
            last_synced: None,
            diverged: false, // about this machine
            ..r.issue.clone()
        });
        let blocked = &self.released.blocked;
        let open = self.open.iter().filter(|key| {
            !blocked.contains_key(*key) && !self.released.requeued.contains_key(*key)
        });
        (issues.collect(), open.cloned().collect())
    }
}

async fn sync_job(config: &Config, db: &Db) -> Done {
    Done::Sync(workspace::logged(db, "sync", None, refresh(config, db)).await)
}

async fn next_job(
    config: &Config,
    db: &Db,
    blocked: BTreeMap<String, String>,
    requeued: HashMap<String, i64>,
) -> Done {
    let next = workspace::next(config, db, &blocked, &requeued);
    Done::Next(workspace::logged(db, "looking for an issue to start", None, next).await)
}

async fn start_job(
    config: &Config,
    db: &Db,
    key: String,
    agent: Option<String>,
    synced_from: Option<DateTime<Utc>>,
) -> Done {
    let start = workspace::start(config, db, &key, agent.as_deref());
    let result = workspace::logged(db, "start", Some(&key), start).await;
    let message = result.unwrap_or_else(|e| format!("{e:#}"));
    let agents = workspace::activities(config, db).await;
    Done::Start(message, current_rows(db, synced_from).await, agents)
}

async fn refresh(config: &Config, db: &Db) -> Result<Synced> {
    let started = Utc::now();
    let outcome = sync::sync(db, config, &EventBus::new()).await?;
    // A skipped record could be any cached issue, so absence proves nothing.
    let synced_from = (outcome.skipped == 0).then_some(started);
    let released = workspace::release_delivered(config, db, synced_from).await?;
    let rows = current_rows(db, synced_from).await?;
    let open = db.open_runs().await?;
    Ok(Synced {
        open: open.into_iter().map(|run| run.issue_key).collect(),
        synced_from,
        skipped: outcome.skipped,
        rows,
        others: outcome.others,
        released,
    })
}

/// Every cached issue, minus those the sync that began at `synced_from` did not
/// return, such as closed ones. An issue with work left on this machine stays.
async fn current_rows(db: &Db, synced_from: Option<DateTime<Utc>>) -> Result<Vec<OverviewRow>> {
    let runs = db.open_runs().await?;
    let mut rows = overview::build(db).await?;
    for row in &rows {
        if let Some(path) = &row.worktree_path {
            let git = row.git.as_ref().context("its folder can't be read");
            log::outcome(
                "reading the worktree",
                Some(&row.issue.key),
                Some(path),
                &git,
            );
        }
    }
    rows.retain(|row| {
        !missing_from_sync(row, synced_from)
            || row.worktree_path.is_some()
            || runs.iter().any(|run| run.issue_key == row.issue.key)
            || row
                .sessions
                .iter()
                .any(|s| matches!(s.status, SessionStatus::Running | SessionStatus::Waiting))
    });
    Ok(rows)
}

fn missing_from_sync(row: &OverviewRow, synced_from: Option<DateTime<Utc>>) -> bool {
    synced_from.is_some_and(|start| row.issue.last_synced.is_none_or(|seen| seen < start))
}

/// What survives closing the board. Another version may have written it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    selected: Option<String>,
    pane: Option<Pane>,
    /// Agent chosen for new starts.
    agent: Option<String>,
}

/// What the operator would miss after a restart that they did not ask for. It has a file for each
/// waiting process, because another board of the project may restart at the same time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    saved: Saved,
    asking: Option<Asking>,
    idea_panes: BTreeMap<String, Pane>,
    details: Option<u16>,
    others_open: bool,
    other: Option<(String, usize)>,
    notice: Option<String>,
    reported: Vec<String>,
    // Shown until Rex answers again.
    agents: Activities,
    refining: Activities,
    steps: Steps,
    refining_steps: Steps,
    rested: Rested,
    refining_rested: Rested,
}

fn saved_file(config: &Config) -> PathBuf {
    config.db_file().with_extension("board.json")
}

fn load_saved<T: Default + DeserializeOwned>(path: &Path) -> T {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(path: &Path, saved: &impl Serialize) -> Result<()> {
    Ok(std::fs::write(path, serde_json::to_string(saved)?)?)
}

fn forget(kept: &Option<PathBuf>) {
    let _ = kept.as_ref().map(std::fs::remove_file);
}

/// Focus the pane the board was last opened in.
pub async fn focus(config: &Config) -> Result<()> {
    let pane = load_saved::<Saved>(&saved_file(config)).pane;
    let pane = pane.with_context(|| Expected("the board has not been opened in Rex".to_owned()))?;
    rex::focus(&pane).await.context("cannot focus the board")
}

#[derive(Debug, PartialEq)]
enum Action {
    None,
    Refresh,
    Start(String),
    Focus(String),
    /// Open or return to the conversation that refines an issue, or open one for a new idea.
    Refine(Option<String>),
    /// Go to this pane.
    Show(Pane),
    /// Open a web page.
    Open(String),
    Quit,
}

struct Board {
    project: String,
    states: Vec<String>,
    rows: Vec<OverviewRow>,
    /// Live state of each open run by issue key; never saved.
    agents: HashMap<String, Activity>,
    /// What the agents of open runs reported.
    steps: Steps,
    /// The agents that reported to be cleaning up and ended their turn, and whether that still
    /// waits for the sync that removes their workspace.
    finishing: BTreeMap<String, bool>,
    /// Those that the sync under way knows about.
    in_sync: Vec<String>,
    /// Live state of each open refining session by issue key; never saved.
    refining: HashMap<String, Activity>,
    refining_steps: Steps,
    rested: Rested,
    refining_rested: Rested,
    /// The panes of new ideas by the key of the card that stands in for an issue.
    idea_panes: BTreeMap<String, Pane>,
    /// The statuses an issue can be refined from.
    refinable: Vec<String>,
    /// Whether a new idea can be refined.
    ideas: bool,
    others: Others,
    /// Progress of each open run's PR by issue key, if it has one; never saved.
    reviews: HashMap<String, Review>,
    waiting: HashMap<String, Wait>,
    /// Why the last sync could not clean up a workspace, by issue key; never saved.
    blocked: BTreeMap<String, String>,
    requeued: HashMap<String, i64>,
    /// Agents that can be started, and the one `s` uses.
    starters: Vec<String>,
    starter: Option<String>,
    /// Highlighted option while the phone's agent menu is open.
    agent_menu: Option<usize>,
    selected: Option<String>,
    /// Scroll offset of the open details view.
    details: Option<u16>,
    /// Too narrow for columns side by side: the phone layout.
    narrow: bool,
    /// The focused button of the phone layout.
    focus: usize,
    /// The issue whose Start button waits for a second press.
    armed: Option<String>,
    /// Width and height of a cell in pixels, in a terminal that shows pictures.
    cell: Option<(u16, u16)>,
    /// The statuses of work under way and of work to start, if starts are configured.
    first: Vec<String>,
    syncing: bool,
    /// Whether the most recent sync succeeded; otherwise the rows are cached.
    fresh: bool,
    skipped: usize,
    /// Only a complete sync can establish which issues are missing.
    synced_from: Option<DateTime<Utc>>,
    error: Option<String>,
    /// Outcome of the last action, shown until the next one.
    notice: Option<String>,
    /// What the last sync had to say.
    reported: Vec<String>,
    /// That Clabby was just updated.
    updated: Option<String>,
    /// Why Clabby was not updated, or what the operator can install.
    release: Option<String>,
}

impl Board {
    fn new(project: &str, states: Vec<String>) -> Self {
        Board {
            project: project.to_owned(),
            states,
            rows: Vec::new(),
            agents: HashMap::new(),
            steps: HashMap::new(),
            finishing: BTreeMap::new(),
            in_sync: Vec::new(),
            refining: HashMap::new(),
            refining_steps: HashMap::new(),
            rested: HashMap::new(),
            refining_rested: HashMap::new(),
            idea_panes: BTreeMap::new(),
            refinable: Vec::new(),
            ideas: false,
            others: Others::default(),
            reviews: HashMap::new(),
            waiting: HashMap::new(),
            blocked: BTreeMap::new(),
            requeued: HashMap::new(),
            starters: Vec::new(),
            starter: None,
            agent_menu: None,
            selected: None,
            details: None,
            narrow: false,
            focus: 0,
            armed: None,
            cell: None,
            first: Vec::new(),
            syncing: false,
            fresh: false,
            skipped: 0,
            synced_from: None,
            error: None,
            notice: None,
            reported: Vec::new(),
            updated: None,
            release: None,
        }
    }

    fn keep(&self, saved: Saved, asking: Option<Asking>) -> Kept {
        Kept {
            saved,
            asking,
            idea_panes: self.idea_panes.clone(),
            details: self.details,
            others_open: self.others.open,
            other: self.others.selected.clone(),
            notice: self.notice.clone(),
            reported: self.reported.clone(),
            agents: self.agents.clone(),
            refining: self.refining.clone(),
            steps: self.steps.clone(),
            refining_steps: self.refining_steps.clone(),
            rested: self.rested.clone(),
            refining_rested: self.refining_rested.clone(),
        }
    }

    fn restore(&mut self, kept: Kept, rows: Vec<OverviewRow>) {
        self.idea_panes = kept.idea_panes;
        self.details = kept.details;
        self.others.open = kept.others_open;
        self.others.selected = kept.other;
        self.notice = kept.notice;
        self.reported = kept.reported;
        self.agents = kept.agents;
        self.refining = kept.refining;
        self.steps = kept.steps;
        self.refining_steps = kept.refining_steps;
        self.rested = kept.rested;
        self.refining_rested = kept.refining_rested;
        self.set_rows(rows);
    }

    /// About Clabby itself. It never takes the place of anything about the work.
    fn news(&self) -> Option<&str> {
        self.updated.as_deref().or(self.release.as_deref())
    }

    fn set_narrow(&mut self, narrow: bool) {
        self.narrow = narrow;
        self.agent_menu = None;
        self.armed = None;
        // The phone layout has no details view; the issue's page has it all.
        self.details = None;
    }

    /// Row indexes per column: configured states in order, then any other status.
    /// The phone layout has groups instead.
    fn columns(&self) -> Vec<(&str, Vec<usize>)> {
        let mut columns: Vec<(&str, Vec<usize>)> =
            self.states.iter().map(|s| (s.as_str(), vec![])).collect();
        for (i, row) in self.rows.iter().enumerate() {
            let status = row.issue.local_status.as_str();
            match columns.iter_mut().find(|(name, _)| *name == status) {
                Some((_, rows)) => rows.push(i),
                None => columns.push((status, vec![i])),
            }
        }
        if self.narrow {
            return self.phone_groups(columns);
        }
        columns
    }

    /// Column and position within it of the selected issue.
    fn position(&self) -> Option<(usize, usize)> {
        let selected = self.selected.as_deref()?;
        self.columns()
            .iter()
            .enumerate()
            .find_map(|(c, (_, rows))| {
                let r = rows
                    .iter()
                    .position(|&i| self.rows[i].issue.key == selected)?;
                Some((c, r))
            })
    }

    fn selected_row(&self) -> Option<&OverviewRow> {
        let selected = self.selected.as_deref()?;
        self.rows.iter().find(|r| r.issue.key == selected)
    }

    fn set_rows(&mut self, rows: Vec<OverviewRow>) {
        self.rows = rows;
        // Where an issue would start.
        let status = self.refinable.first().cloned().unwrap_or_default();
        let idea = |key| only_issue(Issue::new(key, "Started from an idea", &status));
        let ideas = self.idea_panes.keys().map(idea);
        self.rows.extend(ideas);
        if self.selected_row().is_none() {
            self.details = None;
            let first = self.columns().iter().find_map(|(_, r)| r.first().copied());
            self.selected = first.map(|i| self.rows[i].issue.key.clone());
        }
    }

    /// Whether a start of this issue would reopen its agent, unless it is already running.
    fn reopens(&self, key: &str) -> bool {
        self.agents.contains_key(key)
    }

    /// Whether the issue's agent pane is open, so there is nothing to start. Says so.
    fn already_running(&mut self, key: &str) -> bool {
        let closed = [Activity::Disconnected, Activity::Unchecked];
        let open = self.agents.get(key).is_some_and(|a| !closed.contains(a));
        if open {
            let name = self.selected_row().map_or("agent", agent_name);
            self.notice = Some(format!("{key} is already running {name}"));
        }
        open
    }

    fn set_agents(&mut self, agents: Result<HashMap<String, Activity>>) {
        update(&mut self.agents, agents);
    }

    /// Take over what the agents reported, after what they are doing.
    fn set_steps(&mut self, steps: Steps) {
        self.steps = steps;
        forget_old(&mut self.steps, &mut self.rested, &self.agents);
    }

    /// Take over what the refining sessions are doing. A new idea gets a card like an issue, which
    /// keeps its name while its pane is open.
    fn set_refining(&mut self, refining: Result<Refining>) {
        let Ok(mut refining) = refining else {
            let unread = refining.map(|r| r.open);
            return update(&mut self.refining, unread);
        };
        let before = std::mem::take(&mut self.idea_panes);
        self.rows.retain(|r| !before.contains_key(&r.issue.key));
        let open = |pane: &Pane| refining.ideas.iter().any(|(p, ..)| p == pane);
        self.idea_panes = before.into_iter().filter(|(_, pane)| open(pane)).collect();
        for (pane, activity, step) in std::mem::take(&mut refining.ideas) {
            let known = self.idea_panes.iter().find(|(_, p)| **p == pane);
            let key = known.map(|(key, _)| key.clone()).unwrap_or_else(|| {
                let (mut name, mut n) = ("New idea".to_owned(), 1);
                while self.idea_panes.contains_key(&name) {
                    n += 1;
                    name = format!("New idea {n}");
                }
                name
            });
            refining.open.insert(key.clone(), activity);
            refining.steps.extend(step.map(|step| (key.clone(), step)));
            self.idea_panes.insert(key, pane);
        }
        if self
            .refining
            .keys()
            .any(|key| !refining.open.contains_key(key))
        {
            self.forget_opened();
        }
        self.refining = refining.open;
        self.refining_steps = refining.steps;
        let rested = &mut self.refining_rested;
        forget_old(&mut self.refining_steps, rested, &self.refining);
        let rows = std::mem::take(&mut self.rows);
        self.set_rows(rows);
    }

    /// What an action means for a new idea, which has a pane but no issue yet.
    fn for_idea(&mut self, action: Action) -> Action {
        let pane = |key: &String| self.idea_panes.get(key).cloned();
        match &action {
            Action::Refine(Some(key)) => pane(key).map_or(action, Action::Show),
            Action::Start(key) if pane(key).is_some() => {
                self.notice = Some("this idea is not an issue yet; press g to go to it".to_owned());
                Action::None
            }
            _ => action,
        }
    }

    /// Find cleanups that only waited for an agent that has since finished or gone. Returns whether
    /// there are any, so a sync can finish them. They stay marked in case it fails.
    fn unblock_finished(&mut self) -> bool {
        let mut found = false;
        for (key, reason) in &mut self.blocked {
            let agent = self.agents.get(key);
            let finished = matches!(agent, Some(Activity::Disconnected | Activity::TurnFinished));
            if finished && reason == workspace::PANE_OPEN {
                *reason = NEEDS_SYNC.to_owned();
                found = true;
            }
        }
        let cleaned = |key: &String| {
            self.agents.get(key) == Some(&Activity::TurnFinished)
                && self.steps.get(key).map(|r| r.step) == Some(Step::CleaningUp)
        };
        self.finishing.retain(|key, _| cleaned(key));
        for key in self.agents.keys().filter(|key| cleaned(key)) {
            if !self.finishing.contains_key(key) {
                self.finishing.insert(key.clone(), true);
                found = true;
            }
        }
        found
    }

    /// Whether the agent is done and only Clabby's own cleanup is left.
    fn is_finishing(&self, key: &str) -> bool {
        self.finishing.get(key) == Some(&true)
    }

    fn set_reviews(&mut self, reviews: Result<HashMap<String, Review>>) {
        match reviews {
            Ok(reviews) => self.reviews = reviews,
            // An old state must not pass for a current one.
            Err(_) => self
                .reviews
                .values_mut()
                .for_each(|r| *r = workspace::unknown_review()),
        }
    }

    fn needs_attention(&self, row: &OverviewRow) -> bool {
        let key = &row.issue.key;
        let step = |steps: &Steps| steps.get(key).map(|r| r.step);
        let agent = self.agents.get(key).filter(|_| !self.is_finishing(key));
        let refining = self.refining.get(key);
        needs_attention(row)
            || agent.is_some_and(|a| a.needs_operator(step(&self.steps)))
            || refining.is_some_and(|a| a.needs_operator(step(&self.refining_steps)))
            || self.review_needs_operator(key)
            || self.cleanup_blocked(key).is_some()
    }

    /// Whether the operator has to act on the review. Not while the agent works on it.
    fn review_needs_operator(&self, key: &str) -> bool {
        let working = self.agents.get(key) == Some(&Activity::Working);
        let review = self.reviews.get(key);
        review.is_some_and(|r| r.attention && !(r.fixable && working))
    }

    /// Select the next issue needing attention in board order, wrapping around.
    /// Goes through everything that needs the operator, first on the board and then in the other
    /// issues, wrapping around. It opens and closes those as needed.
    fn next_attention(&mut self) {
        let columns = self.columns();
        let board = columns
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(|&i| (false, &self.rows[i])));
        let others = self.others().into_iter().map(|row| (true, row));
        let order: Vec<(bool, &OverviewRow)> = board.chain(others).collect();
        let shown = if self.others.open {
            self.selected_other().map(|row| row.issue.key.as_str())
        } else {
            self.selected.as_deref()
        };
        let current = order.iter().position(|(other, row)| {
            *other == self.others.open && Some(row.issue.key.as_str()) == shown
        });
        let after = current.map_or(0, |i| i + 1);
        let next = (order[after..].iter().chain(&order[..after]))
            .find(|(_, row)| self.needs_attention(row))
            .map(|(other, row)| (*other, row.issue.key.clone()));
        match next {
            Some((true, key)) => {
                if !self.others.open {
                    self.open_others();
                }
                self.select_other(&key);
            }
            Some((false, key)) => {
                if self.others.open {
                    self.close_others();
                }
                self.selected = Some(key);
                self.details = self.details.map(|_| 0);
            }
            None => self.notice = Some("nothing needs attention".to_owned()),
        }
    }

    fn forget_opened(&mut self) {
        self.notice.take_if(|notice| notice == OPENED);
    }

    /// The operator asked for a sync. An old message would cover its progress on a
    /// phone, so clear it, but not that of a start.
    fn refresh(&mut self, starting: bool) {
        self.syncing = true;
        if !starting {
            self.error = None;
            self.notice = None;
        }
    }

    /// Say that an issue is about to start. An old error would cover the outcome.
    fn starting(&mut self, key: &str) {
        self.waiting.remove(key);
        let doing = if self.reopens(key) {
            "reopening"
        } else {
            "starting"
        };
        self.error = None;
        self.notice = Some(format!("{doing} {key}…"));
    }

    fn sync_begins(&mut self) {
        self.in_sync = self.finishing.keys().cloned().collect();
    }

    fn finish_sync(&mut self, result: Result<Synced>) {
        self.syncing = false;
        self.fresh = result.is_ok();
        if !self.fresh {
            self.waiting.clear();
            self.requeued.clear();
        }
        for key in std::mem::take(&mut self.in_sync) {
            if let Some(waits) = self.finishing.get_mut(&key) {
                *waits = false;
            }
        }
        match result {
            Ok(synced) => {
                self.error = synced.released.error;
                self.synced_from = synced.synced_from;
                self.skipped = synced.skipped;
                self.set_rows(synced.rows);
                self.others.rows = Some(synced.others.into_iter().map(only_issue).collect());
                self.pin_other();
                self.blocked = synced.released.blocked;
                self.requeued = synced.released.requeued;
                // A problem that lasts must not cover newer messages again and again.
                let messages = synced.released.messages;
                if !messages.is_empty() && messages != self.reported {
                    self.notice = Some(messages.join("; "));
                }
                self.reported = messages;
            }
            Err(e) => self.error = Some(format!("sync failed: {e}")),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Action {
        // Windows also reports key releases.
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        self.forget_opened();
        if self.others.open {
            if let Some(action) = self.on_others_key(key.code) {
                return action;
            }
        } else if self.narrow {
            if let Some(action) = self.on_phone_key(key.code) {
                return action;
            }
        }
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Action::Quit;
            }
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('r') => return Action::Refresh,
            KeyCode::Char('a') => self.next_attention(),
            KeyCode::Char('t') => self.toggle_starter(),
            KeyCode::Char('f') => {
                let key = self.selected.clone();
                return key.map_or(Action::None, |key| Action::Refine(Some(key)));
            }
            KeyCode::Char('o') if self.others.configured => self.open_others(),
            KeyCode::Char('n') if self.ideas => return Action::Refine(None),
            KeyCode::Char(c @ ('s' | 'g')) => {
                let Some(key) = self.selected.clone() else {
                    return Action::None;
                };
                let refining = self.refining.contains_key(&key) && !self.agents.contains_key(&key);
                if c == 'g' && refining {
                    return Action::Refine(Some(key));
                }
                let outside = self.selected_row().is_some_and(|r| self.started_outside(r));
                if c == 'g' && outside {
                    self.notice = Some(format!(
                        "{key} was {OUTSIDE}, so its agent cannot be opened"
                    ));
                    return Action::None;
                }
                return match c {
                    's' if self.already_running(&key) => Action::None,
                    's' => Action::Start(key),
                    _ => Action::Focus(key),
                };
            }
            KeyCode::Esc => self.details = None,
            KeyCode::Enter if self.details.is_none() && self.selected.is_some() && !self.narrow => {
                self.details = Some(0);
            }
            code => match self.details {
                Some(scroll) => self.scroll_details(code, scroll),
                None => self.move_selection(code),
            },
        }
        Action::None
    }

    fn starter_index(&self) -> Option<usize> {
        self.starters
            .iter()
            .position(|a| Some(a) == self.starter.as_ref())
    }

    /// Use the next agent for new starts, wrapping around.
    fn toggle_starter(&mut self) {
        let next = self
            .starter_index()
            .map_or(0, |i| (i + 1) % self.starters.len());
        match self.starters.get(next).cloned() {
            Some(agent) => self.starter = Some(agent),
            None => self.notice = Some("no agents are configured to start".to_owned()),
        }
    }

    fn scroll_details(&mut self, code: KeyCode, scroll: u16) {
        self.details = Some(match code {
            KeyCode::Up => scroll.saturating_sub(1),
            // Drawing stops it at the end, which depends on the size of the screen.
            KeyCode::Down => scroll.saturating_add(1),
            _ => scroll,
        });
    }

    /// Keep what only drawing can tell.
    fn drawn(&mut self, drawn: &phone::Drawn) {
        self.details = drawn.scroll.or(self.details);
    }

    fn move_selection(&mut self, code: KeyCode) {
        let Some((col, pos)) = self.position() else {
            return;
        };
        let columns = self.columns();
        // Sideways moves skip empty columns, since a selection is always an issue.
        let filled = |c: &usize| !columns[*c].1.is_empty();
        let above = (0..col).rfind(filled);
        let below = (col + 1..columns.len()).find(filled);
        let target = match code {
            // The phone layout's list runs on into the next group.
            KeyCode::Up if self.narrow && pos == 0 => above.map(|c| (c, usize::MAX)),
            KeyCode::Down if self.narrow && pos + 1 == columns[col].1.len() => {
                below.map(|c| (c, 0))
            }
            KeyCode::Up => pos.checked_sub(1).map(|p| (col, p)),
            KeyCode::Down => Some((col, pos + 1)),
            KeyCode::Left => above.map(|c| (c, pos)),
            KeyCode::Right => below.map(|c| (c, pos)),
            _ => None,
        };
        let Some((c, p)) = target else { return };
        let rows = &columns[c].1;
        let key = self.rows[rows[p.min(rows.len() - 1)]].issue.key.clone();
        self.selected = Some(key);
    }

    /// Returns what can be tapped, which only the phone layout has.
    fn draw(&self, frame: &mut Frame) -> phone::Drawn {
        if self.others.open {
            return self.draw_others(frame);
        }
        if self.narrow {
            return self.draw_phone(frame);
        }
        let showing = self.details.zip(self.selected_row());
        let help = if showing.is_some() {
            "Esc back  ↑↓ scroll  a attention  f refine  s start  t agent  g go to  r refresh  q quit"
        } else {
            "←↑↓→ move  Enter open  a attention  f refine  s start  t agent  g go to  r refresh  q quit"
        };
        let help = pack(help, "  ", usize::from(frame.area().width));
        let [header, body, others, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(self.others.configured.into()),
            Constraint::Length(help.len() as u16),
        ])
        .areas(frame.area());

        frame.render_widget(Paragraph::new(self.header()), header);
        if self.ideas {
            // Only the phone layout reads the mouse, so show the key instead of a button.
            let top = Rect {
                height: header.height.min(1),
                ..header
            };
            frame.render_widget(
                Line::from_iter(["  ".into(), " n ".reversed(), "new idea".into()]).right_aligned(),
                top,
            );
        }
        frame.render_widget(Text::from_iter(help), footer);
        if self.others.configured {
            let line = Line::from_iter([" o ".reversed(), " ".into(), self.others_label()]);
            frame.render_widget(line, others);
        }
        let scroll = showing.map(|(scroll, row)| {
            let details = Paragraph::new(self.details_lines(row)).wrap(Wrap { trim: false });
            let below = details
                .line_count(body.width)
                .saturating_sub(body.height.into());
            let scroll = scroll.min(u16::try_from(below).unwrap_or(u16::MAX));
            frame.render_widget(details.scroll((scroll, 0)), body);
            scroll
        });
        if scroll.is_none() {
            self.draw_columns(frame, body);
        }
        phone::Drawn {
            scroll,
            ..Default::default()
        }
    }

    fn sync_state(&self) -> String {
        let last = self.rows.iter().filter_map(|r| r.issue.last_synced).max();
        let last = last.map_or_else(
            || "never synced".to_owned(),
            |t| {
                let format = if self.narrow {
                    "%H:%M"
                } else {
                    "%Y-%m-%d %H:%M"
                };
                format!("synced {}", t.with_timezone(&Local).format(format))
            },
        );
        let mut state = if self.fresh {
            last
        } else {
            format!("cached, {last}")
        };
        if self.skipped > 0 {
            state.push_str(&format!(", {} skipped", self.skipped));
        }
        if self.syncing {
            state.push_str(", syncing…");
        }
        state
    }

    /// How many issues there are, without the cards of new ideas.
    fn issues(&self) -> usize {
        self.rows.len() - self.idea_panes.len()
    }

    fn header(&self) -> Vec<Line<'_>> {
        let mut state = self.sync_state();
        if let Some(agent) = &self.starter {
            state.push_str(&format!(" | agent: {agent}"));
        }
        let attention = self.rows.iter().filter(|r| self.needs_attention(r));
        let attention = attention.count() + self.others_waiting();
        let attention = format!("{attention} need attention");
        // The total stays visible beside a message.
        let message = |text: &str, color| {
            let first = text.lines().next().unwrap_or_default();
            Line::from(format!("{attention} | {first}")).fg(color)
        };
        let mut second = match (&self.error, &self.notice) {
            (Some(e), _) => message(e, Color::Red),
            (None, Some(n)) => message(n, Color::Yellow),
            (None, None) => Line::from(format!("{} issue(s), {attention}", self.issues())),
        };
        if let Some(news) = self.news() {
            second.push_span(format!(" | {news}").dim());
        }
        vec![
            Line::from(format!("{state} | {}", self.project)).bold(),
            second,
        ]
    }

    fn draw_columns(&self, frame: &mut Frame, area: Rect) {
        if self.rows.is_empty() {
            let hint = if self.syncing {
                "No issues yet. Syncing…"
            } else {
                "No issues. Press r to sync."
            };
            frame.render_widget(hint, area);
            return;
        }
        let columns = self.columns();
        let (col, pos) = self.position().unwrap_or_default();
        // Show the page of columns that contains the selection.
        let visible = usize::from(area.width / COLUMN_WIDTH).clamp(1, columns.len());
        let first = (col / visible * visible).min(columns.len() - visible);
        let areas = Layout::horizontal(vec![Constraint::Fill(1); visible]).split(area);

        for (offset, area) in areas.iter().enumerate() {
            let index = first + offset;
            let (name, rows) = &columns[index];
            let title = format!("{name} ({}) {}/{}", rows.len(), index + 1, columns.len());
            let cards = rows
                .iter()
                .map(|&i| self.card(&self.rows[i], usize::from(area.width.saturating_sub(4))));
            let list = List::new(cards)
                .block(Block::bordered().title(title))
                .highlight_symbol("> ")
                .highlight_spacing(HighlightSpacing::Always)
                .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
            let mut state = ListState::default().with_selected((index == col).then_some(pos));
            frame.render_stateful_widget(list, *area, &mut state);
        }
    }

    /// Agent activity and tracker changes can arrive before the next selector report.
    fn start_wait(&self, row: &OverviewRow) -> Option<&Wait> {
        let key = &row.issue.key;
        let wait = self.waiting.get(key)?;
        let active = row.sessions.iter().any(|session| {
            matches!(
                session.status,
                SessionStatus::Running | SessionStatus::Waiting | SessionStatus::Idle
            )
        });
        if active
            || self.agents.contains_key(key)
            || self.refining.contains_key(key)
            || self.first.first() == Some(&row.issue.local_status)
        {
            return None;
        }
        Some(wait)
    }

    fn wait_lines(&self, row: &OverviewRow, width: usize) -> Vec<String> {
        let Some(wait) = self.start_wait(row) else {
            return vec![];
        };
        let mut lines = pack(&wait.summary, " ", width);
        if self.selected.as_ref() == Some(&row.issue.key) {
            for line in wait.detail.lines().flat_map(|text| pack(text, " ", width)) {
                // Paths and URLs can be wider than a whole column.
                let mut part = String::new();
                let mut used = 0;
                for g in Span::raw(line).styled_graphemes(Style::default()) {
                    let cells = Span::raw(g.symbol).width();
                    if used + cells > width && !part.is_empty() {
                        lines.push(std::mem::take(&mut part));
                        used = 0;
                    }
                    part.push_str(g.symbol);
                    used += cells;
                }
                lines.push(part);
            }
        }
        lines
    }

    fn card<'a>(&'a self, row: &'a OverviewRow, width: usize) -> ListItem<'a> {
        let key = if self.needs_attention(row) {
            Line::from(format!("! {}", row.issue.key)).fg(Color::Yellow)
        } else {
            Line::from(row.issue.key.as_str())
        };
        let mut lines = vec![
            key.bold(),
            Line::from(row.issue.summary.as_str()),
            Line::from(self.agent_state(row)).dim(),
        ];
        // A list drops a card that does not fit. Enter opens scrollable details.
        let mut preview = self.wait_lines(row, width);
        if preview.len() > 5 {
            preview.truncate(4);
            preview.push("Enter for more".into());
        }
        lines.extend(preview.into_iter().map(|s| Line::from(s).dim()));
        let review = self.reviews.get(&row.issue.key);
        lines.extend(review.map(|r| {
            let dot = dot(r).map(|color| format!("{DOT} ").fg(color));
            Line::from_iter(dot.into_iter().chain([r.text.as_str().dim()]))
        }));
        lines.extend(self.cleanup_blocked(&row.issue.key).map(Line::from));
        lines.extend(self.warnings(row).into_iter().map(Line::from));
        ListItem::new(Text::from(lines))
    }

    /// Claimed, but not by a start of ours: there is no agent we know of.
    fn started_outside(&self, row: &OverviewRow) -> bool {
        self.first.first() == Some(&row.issue.local_status)
            && row.sessions.is_empty()
            && !self.agents.contains_key(&row.issue.key)
    }

    /// What the agent of an issue reported, if that is still true.
    fn step(&self, key: &str) -> Option<Step> {
        if self.is_finishing(key) {
            return Some(Step::CleaningUp);
        }
        let (activity, steps) = match self.agents.get(key) {
            Some(activity) => (activity, &self.steps),
            None => (self.refining.get(key)?, &self.refining_steps),
        };
        activity.current(steps.get(key).map(|r| r.step))
    }

    fn agent_state(&self, row: &OverviewRow) -> String {
        let name = agent_name(row);
        if let Some(step) = self.step(&row.issue.key) {
            return step.as_str().to_owned();
        }
        match self.agents.get(&row.issue.key) {
            Some(activity) => format!("{name} {}", activity.as_str()),
            None if self.refining.contains_key(&row.issue.key) => {
                format!("refining, {}", self.refining[&row.issue.key].as_str())
            }
            None if self.started_outside(row) => OUTSIDE.to_owned(),
            None if row.sessions.is_empty() => NO_AGENT.to_owned(),
            None => format!("{name} {}", session_cell(&row.sessions)),
        }
    }

    /// Why a cleanup needs the operator. Waiting for an agent that still works does not.
    fn cleanup_blocked(&self, key: &str) -> Option<String> {
        let reason = self.blocked.get(key)?;
        let agent = [workspace::PANE_OPEN, NEEDS_SYNC].contains(&reason.as_str());
        let working = self.agents.get(key) == Some(&Activity::Working);
        if agent && (working || self.is_finishing(key)) {
            return None;
        }
        Some(format!("cleanup blocked: {reason}"))
    }

    fn warnings(&self, row: &OverviewRow) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        if row.issue.diverged {
            warnings.push("diverged");
        }
        let idea = self.idea_panes.contains_key(&row.issue.key);
        if !idea && missing_from_sync(row, self.synced_from) {
            warnings.push("not in last sync");
        }
        warnings
    }

    fn details_lines<'a>(&'a self, row: &'a OverviewRow) -> Vec<Line<'a>> {
        let issue = &row.issue;
        let or_dash = |v: &Option<String>| v.clone().unwrap_or_else(|| "-".to_owned());
        let labels = if issue.labels.is_empty() {
            "-".to_owned()
        } else {
            issue.labels.join(", ")
        };
        let mut lines = vec![
            Line::from(issue.key.as_str()).bold(),
            Line::from(issue.summary.as_str()),
            Line::default(),
            Line::from(format!("Status:   {}", issue.local_status)),
            Line::from(format!("Tracker:  {}", issue.tracker_status)),
            Line::from(format!("Labels:   {labels}")),
            Line::from(format!("Assignee: {}", or_dash(&issue.assignee))),
            Line::from(format!("URL:      {}", or_dash(&issue.url))),
            Line::from(format!("Worktree: {}", or_dash(&row.worktree_path))),
            Line::from(format!("Git:      {}", git_cell(&row.git))),
        ];
        if let Some(wait) = self.start_wait(row) {
            lines.push(Line::from(format!("Reason:   {}", wait.summary)));
            lines.extend(
                wait.detail
                    .lines()
                    .map(|text| Line::from(format!("          {text}"))),
            );
        }
        for warning in self.warnings(row) {
            lines.push(Line::from(format!("Warning:  {warning}")).fg(Color::Yellow));
        }
        let mut agent = self.agent_state(row);
        if self.step(&issue.key).is_some() {
            agent = format!("{}: {agent}", agent_name(row));
        }
        lines.push(Line::from(format!("Agent:    {agent}")));
        if let Some(review) = self.reviews.get(&issue.key) {
            let dot = dot(review).map(|color| format!("{DOT} ").fg(color));
            let text = Span::from(review.text.clone());
            let label = Span::from("PR:       ");
            lines.push(Line::from_iter(
                [label].into_iter().chain(dot).chain([text]),
            ));
        }
        if let Some(blocked) = self.cleanup_blocked(&issue.key) {
            lines.push(Line::from(format!("Warning:  {blocked}")).fg(Color::Yellow));
        }
        for s in row.sessions.iter().rev() {
            let agent = s.agent.as_deref().unwrap_or("external");
            lines.push(Line::from(format!("  #{} {agent}: {}", s.id, s.status)));
        }
        lines
    }
}

/// An issue without anything on this machine.
fn only_issue(issue: Issue) -> OverviewRow {
    OverviewRow {
        issue,
        sessions: vec![],
        worktree_path: None,
        git: None,
    }
}

fn agent_name(row: &OverviewRow) -> &str {
    let name = row.sessions.last().and_then(|s| s.agent.as_deref());
    name.unwrap_or("agent")
}

/// Take over new live states. When they cannot be read, an old one must not pass for
/// a current one.
fn update(states: &mut Activities, new: Result<Activities>) {
    match new {
        Ok(new) => *states = new,
        Err(_) => states.values_mut().for_each(|a| *a = Activity::Unchecked),
    }
}

/// Drop the reports of agents that went on after they stopped, until they report anew. Not every
/// harness withdraws them by itself.
fn forget_old(steps: &mut Steps, rested: &mut Rested, agents: &Activities) {
    rested.retain(|key, (report, _)| steps.get(key) == Some(report));
    for (key, activity) in agents {
        match activity {
            Activity::TurnFinished | Activity::Idle => {
                if let Some(report) = steps.get(key) {
                    rested.entry(key.clone()).or_insert((*report, false));
                }
            }
            Activity::Working => {
                rested.entry(key.clone()).and_modify(|(_, on)| *on = true);
            }
            _ => {}
        }
    }
    steps.retain(|key, _| !rested.get(key).is_some_and(|(_, went_on)| *went_on));
}

/// Marks the review of an issue in the color its command chose.
const DOT: &str = "●";

/// The color of a review's dot. Anything but six hex digits means no dot.
fn dot(review: &Review) -> Option<Color> {
    let hex = review.color.as_deref()?;
    let valid = hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit());
    let rgb = u32::from_str_radix(hex, 16).ok().filter(|_| valid)?;
    let [_, r, g, b] = rgb.to_be_bytes();
    Some(Color::Rgb(r, g, b))
}

/// Break text into lines of at most `width`, only at separators.
fn pack(text: &str, separator: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in text.split(separator) {
        match lines.last_mut() {
            Some(line)
                if line.chars().count() + separator.len() + part.chars().count() <= width =>
            {
                line.push_str(separator);
                line.push_str(part);
            }
            _ => lines.push(part.to_owned()),
        }
    }
    lines
}

fn needs_attention(row: &OverviewRow) -> bool {
    let latest = row.sessions.last().map(|s| s.status);
    row.issue.diverged || matches!(latest, Some(SessionStatus::Failed | SessionStatus::Waiting))
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::prelude::*;
    use clabby_core::model::{Issue, RunState, Session, SessionKind};
    use clabby_core::start;
    use ratatui::backend::{ClearType, TestBackend, WindowSize};
    use ratatui::buffer::Cell;
    use ratatui::crossterm::event::MouseEvent;
    use ratatui::layout::{Position, Size};
    use serde_json::{json, Value};
    use std::convert::Infallible;
    use std::sync::{Arc, Mutex};

    pub(super) fn row(key: &str, status: &str) -> OverviewRow {
        let mut issue = Issue::new(key, format!("Summary of {key}"), status);
        issue.last_synced = Some(Utc::now());
        OverviewRow {
            issue,
            sessions: vec![],
            worktree_path: None,
            git: None,
        }
    }

    pub(super) fn with_session(mut row: OverviewRow, status: SessionStatus) -> OverviewRow {
        row.sessions.push(Session {
            id: 7,
            issue_key: row.issue.key.clone(),
            kind: SessionKind::Managed,
            pid: None,
            worktree_path: None,
            branch: None,
            agent: Some("codex".into()),
            status,
            log_path: None,
            exit_code: None,
            started_at: Utc::now(),
            updated_at: Utc::now(),
        });
        row
    }

    /// To do: A-1, A-2 | Empty | Done: A-3 | (unconfigured) Odd: A-4
    pub(super) fn board() -> Board {
        let states = ["To do", "Empty", "Done"].map(String::from).to_vec();
        let mut board = Board::new("Demo", states);
        board.set_rows(vec![
            row("A-1", "To do"),
            row("A-2", "To do"),
            row("A-3", "Done"),
            row("A-4", "Odd"),
        ]);
        board
    }

    pub(super) fn press(board: &mut Board, code: KeyCode) -> Action {
        board.on_key(KeyEvent::from(code))
    }

    pub(super) fn screen(board: &Board, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| {
                board.draw(f);
            })
            .unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn arrows_move_between_cards_and_skip_empty_columns() {
        let mut b = board();
        let mut path = vec![];
        for code in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Down,
            KeyCode::Right,
            KeyCode::Right,
            KeyCode::Right,
            KeyCode::Left,
            KeyCode::Left,
            KeyCode::Left,
        ] {
            press(&mut b, code);
            path.push(b.selected.clone().unwrap());
        }
        assert_eq!(
            path,
            ["A-1", "A-2", "A-2", "A-3", "A-4", "A-4", "A-3", "A-1", "A-1"]
        );
    }

    #[test]
    fn key_releases_are_ignored_and_ctrl_c_quits() {
        let mut b = board();
        let mut release = KeyEvent::from(KeyCode::Char('q'));
        release.kind = KeyEventKind::Release;
        assert_eq!(b.on_key(release), Action::None);
        assert_eq!(press(&mut b, KeyCode::Char('c')), Action::None);
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(b.on_key(ctrl_c), Action::Quit);
        assert_eq!(press(&mut b, KeyCode::Char('q')), Action::Quit);
        assert_eq!(press(&mut b, KeyCode::Char('r')), Action::Refresh);
        let selected = || "A-1".to_owned();
        assert_eq!(press(&mut b, KeyCode::Char('s')), Action::Start(selected()));
        assert_eq!(press(&mut b, KeyCode::Char('g')), Action::Focus(selected()));
        let mut empty = Board::new("Demo", vec![]);
        assert_eq!(press(&mut empty, KeyCode::Char('s')), Action::None);
    }

    #[test]
    fn wide_board_shows_every_column_including_unconfigured_statuses() {
        let s = screen(&board(), 130, 20);
        for text in ["To do (2)", "Empty (0)", "Done (1)", "Odd (1)", "no agent"] {
            assert!(s.contains(text), "missing {text}:\n{s}");
        }
        assert!(s.contains("> A-1"), "{s}");
    }

    #[test]
    fn narrow_board_follows_the_selection() {
        let mut b = board();
        let s = screen(&b, 30, 20);
        assert!(s.contains("To do (2) 1/4") && !s.contains("Done"), "{s}");
        press(&mut b, KeyCode::Right);
        let s = screen(&b, 30, 20);
        assert!(s.contains("Done (1) 3/4") && !s.contains("To do"), "{s}");
        for size in [(1, 1), (5, 3), (10, 6)] {
            screen(&b, size.0, size.1); // must not panic
        }
    }

    #[test]
    fn empty_board_explains_how_to_sync() {
        let mut b = Board::new("Demo", vec!["To do".into()]);
        for code in [KeyCode::Down, KeyCode::Right, KeyCode::Enter] {
            press(&mut b, code);
        }
        let s = screen(&b, 60, 8);
        assert!(s.contains("Press r to sync"), "{s}");
        assert!(s.contains("cached, never synced"), "{s}");
        b.syncing = true;
        assert!(screen(&b, 60, 8).contains("Syncing"));
    }

    /// Draw as the event loop does, and return the lines between the header and the help.
    fn details(b: &mut Board, (width, height): (u16, u16)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut drawn = phone::Drawn::default();
        terminal.draw(|f| drawn = b.draw(f)).unwrap();
        b.drawn(&drawn);
        let screen = terminal.backend().to_string();
        let lines = screen.lines().map(|l| l.trim_matches('"').trim_end());
        let lines: Vec<_> = lines.map(str::to_owned).collect();
        let help = lines.iter().position(|l| l.starts_with("Esc back"));
        lines[2..help.unwrap()].to_vec()
    }

    #[test]
    fn details_that_fit_do_not_scroll() {
        let mut b = board();
        press(&mut b, KeyCode::Enter);
        let before = details(&mut b, (160, 45));
        for code in [KeyCode::Down, KeyCode::Down, KeyCode::Up] {
            press(&mut b, code);
            assert_eq!(details(&mut b, (160, 45)), before);
        }
    }

    #[test]
    fn details_scroll_until_their_last_line_is_in_view() {
        let mut b = board();
        let mut long = row("A-1", "To do");
        long.issue.summary = format!("{}end of summary", "wrapped words ".repeat(20));
        b.set_rows(vec![long]);
        press(&mut b, KeyCode::Enter);
        let small = (60, 12);
        for _ in 0..30 {
            press(&mut b, KeyCode::Down);
            details(&mut b, small);
        }
        let end = details(&mut b, small);
        assert!(end.last().unwrap().starts_with("Agent:"), "{end:#?}");
        assert!(end.iter().all(|l| !l.is_empty()), "{end:#?}");

        // One press up moves at once, however often Down was pressed.
        press(&mut b, KeyCode::Up);
        let up = details(&mut b, small);
        assert_eq!(up[1..], end[..end.len() - 1]);

        // A larger pane shows all of it again.
        assert_eq!(details(&mut b, (160, 45))[0], "A-1");
    }

    #[test]
    fn details_show_tracker_labels_and_sessions_and_scroll() {
        let mut b = board();
        let mut r = with_session(row("A-1", "To do"), SessionStatus::Failed);
        r.issue.labels = vec!["area:tui".into()];
        r.issue.url = Some("https://example.test/1".into());
        b.set_rows(vec![r]);
        assert!(!screen(&b, 80, 20).contains("area:tui"));
        press(&mut b, KeyCode::Enter);
        let s = screen(&b, 80, 20);
        for text in [
            "area:tui",
            "example.test/1",
            "#7 codex: failed",
            "Assignee: -",
        ] {
            assert!(s.contains(text), "missing {text}:\n{s}");
        }
        for _ in 0..99 {
            press(&mut b, KeyCode::Down);
        }
        assert!(screen(&b, 80, 20).contains("#7 codex"));
        press(&mut b, KeyCode::Up);
        press(&mut b, KeyCode::Esc);
        assert!(screen(&b, 80, 20).contains("To do (1)"));
    }

    #[test]
    fn attention_covers_divergence_and_failed_or_waiting_agents() {
        let mut diverged = row("A-1", "To do");
        diverged.issue.diverged = true;
        assert!(needs_attention(&diverged));
        for (status, expected) in [
            (SessionStatus::Failed, true),
            (SessionStatus::Waiting, true),
            (SessionStatus::Running, false),
            (SessionStatus::Exited, false),
        ] {
            assert_eq!(
                needs_attention(&with_session(row("A", "x"), status)),
                expected
            );
        }
        let mut b = board();
        b.set_rows(vec![diverged]);
        let s = screen(&b, 60, 12);
        assert!(s.contains("! A-1") && s.contains("1 need attention"), "{s}");
    }

    #[test]
    fn waiting_agents_are_counted_marked_and_visited_in_turn() {
        let mut b = board();
        press(&mut b, KeyCode::Char('a'));
        assert_eq!(b.selected.as_deref(), Some("A-1"));
        assert!(screen(&b, 130, 20).contains("0 need attention | nothing needs attention"));

        let agents = [
            ("A-1", Activity::TurnFinished),
            ("A-2", Activity::NeedsPermission),
            ("A-3", Activity::Disconnected),
            ("A-4", Activity::NeedsAttention),
        ];
        b.set_agents(Ok(agents.map(|(k, a)| (k.to_owned(), a)).into()));
        let s = screen(&b, 130, 20);
        for text in [
            "4 need attention",
            "! A-1",
            "! A-2",
            "! A-3",
            "! A-4",
            "agent turn finished",
            "agent needs permission",
            "agent disconnected",
            "agent needs attention",
        ] {
            assert!(s.contains(text), "missing {text}:\n{s}");
        }
        for expected in ["A-2", "A-3", "A-4", "A-1"] {
            press(&mut b, KeyCode::Char('a'));
            assert_eq!(b.selected.as_deref(), Some(expected));
        }

        b.set_agents(Err(anyhow::anyhow!("database is locked")));
        let s = screen(&b, 130, 20);
        assert_eq!(s.matches("agent unknown").count(), 4, "{s}");
        assert!(s.contains("0 need attention"), "{s}");
        press(&mut Board::new("Demo", vec![]), KeyCode::Char('a')); // must not panic
    }

    pub(super) fn review(text: &str, attention: bool) -> Review {
        let text = text.to_owned();
        Review {
            text,
            attention,
            fixable: false,
            color: None,
        }
    }

    #[test]
    fn pr_progress_is_shown_and_marks_issues_that_need_help() {
        let mut b = board();
        assert!(!screen(&b, 130, 20).contains("PR"));
        let reviews = [
            ("A-2", review("#7 checks running", false)),
            ("A-3", review("#8 has conflicts", true)),
        ];
        b.set_reviews(Ok(reviews.map(|(k, r)| (k.to_owned(), r)).into()));
        let s = screen(&b, 130, 20);
        for text in ["1 need attention", "! A-3", "#7 checks running"] {
            assert!(s.contains(text), "missing {text}:\n{s}");
        }
        assert!(!s.contains("! A-2"), "{s}");
        let line = |text| s.lines().position(|l| l.contains(text)).unwrap();
        assert_eq!(line("#8 has conflicts"), line("! A-3") + 3, "{s}");

        press(&mut b, KeyCode::Enter);
        assert!(!screen(&b, 80, 20).contains("PR:"), "A-1 has no PR");
        press(&mut b, KeyCode::Char('a'));
        assert_eq!(b.selected.as_deref(), Some("A-3"));
        assert!(screen(&b, 80, 20).contains("PR:       #8 has conflicts"));

        b.set_reviews(Err(anyhow::anyhow!("database is locked")));
        press(&mut b, KeyCode::Esc);
        let s = screen(&b, 130, 20);
        assert_eq!(s.matches("PR state unknown").count(), 2, "{s}");
        assert!(s.contains("0 need attention"), "{s}");
    }

    #[test]
    fn a_review_color_shows_a_dot_and_anything_else_changes_nothing() {
        let mut b = board();
        press(&mut b, KeyCode::Down);
        let mut show = |color: Option<&str>| {
            let mut merged = review("#7 merged", false);
            merged.color = color.map(str::to_owned);
            b.set_reviews(Ok([("A-2".to_owned(), merged)].into()));
            b.details = None;
            let card = screen(&b, 130, 20);
            b.details = Some(0);
            (card, screen(&b, 80, 20))
        };
        let (card, details) = show(Some("a371f7"));
        assert!(card.contains("● #7 merged"), "{card}");
        assert!(details.contains("PR:       ● #7 merged"), "{details}");
        let plain = show(None);
        assert!(plain.0.contains("#7 merged") && !plain.0.contains('●'));
        for bad in ["", "a371f", "a371f70", "+371f7", "purple", "é71f7"] {
            assert_eq!(show(Some(bad)), plain, "{bad}");
        }

        let mut colored = review("", false);
        colored.color = Some("A371f7".to_owned());
        assert_eq!(dot(&colored), Some(Color::Rgb(0xa3, 0x71, 0xf7)));
        assert!(workspace::unknown_review().color.is_none());
    }

    pub(super) fn synced(board: &Board, blocked: &[(&str, &str)]) -> Synced {
        let blocked = blocked.iter().map(|(k, r)| ((*k).into(), (*r).into()));
        Synced {
            synced_from: None,
            skipped: 0,
            rows: board.rows.clone(),
            others: vec![],
            released: Released {
                blocked: blocked.collect(),
                ..Released::default()
            },
            open: BTreeSet::new(),
        }
    }

    #[test]
    fn after_merge_only_the_permission_request_needs_attention() {
        for (width, height) in [(57, 30), (160, 45)] {
            let mut b = board();
            b.set_narrow(width == 57);
            b.finish_sync(Ok(synced(&b, &[("A-2", workspace::PANE_OPEN)])));
            let agents = |activity| Ok([("A-2".to_owned(), activity)].into());
            b.set_agents(agents(Activity::Working));
            let s = screen(&b, width, height);
            assert!(s.contains("0 need") && s.contains("working"), "{s}");
            assert!(!s.contains("cleanup blocked"), "{s}");

            b.set_agents(agents(Activity::NeedsPermission));
            let s = screen(&b, width, height);
            assert!(
                s.contains("1 need") && s.contains("needs permission"),
                "{s}"
            );

            b.set_agents(agents(Activity::TurnFinished));
            assert!(b.unblock_finished());
            b.finish_sync(Ok(synced(&b, &[])));
            b.set_agents(Ok(Activities::default())); // The released pane is gone.
            let s = screen(&b, width, height);
            assert!(
                s.contains("0 need") && !s.contains("needs permission"),
                "{s}"
            );
            assert!(!s.contains("cleanup blocked"), "{s}");
        }
    }

    /// On a phone and on a wide screen: the count, the texts that show, and those that don't.
    fn shows(b: &mut Board, count: &str, texts: &[&str], absent: &[&str]) {
        for (width, height) in [(57, 30), (160, 45)] {
            b.set_narrow(width == 57);
            let s = screen(b, width, height);
            assert!(s.contains(count), "missing {count}:\n{s}");
            for text in texts {
                assert!(s.contains(text), "missing {text}:\n{s}");
            }
            for text in absent {
                assert!(!s.contains(text), "unexpected {text}:\n{s}");
            }
            if width == 57 {
                let group = if count.starts_with('0') {
                    "In progress"
                } else {
                    "Needs you"
                };
                assert!(s.contains(group), "missing {group}:\n{s}");
            }
        }
    }

    /// `A-2` is started, and its agent does and reports this.
    fn started(activity: Activity, step: Option<Step>) -> Board {
        let mut b = board();
        b.first = vec!["Doing".into(), "To do".into()];
        now(&mut b, activity, step);
        b
    }

    fn now(b: &mut Board, activity: Activity, step: Option<Step>) {
        let report = step.map(|step| Report::new(step, None));
        reported(b, activity, report);
    }

    fn reported(b: &mut Board, activity: Activity, report: Option<Report>) {
        let key = || "A-2".to_owned();
        b.set_agents(Ok([(key(), activity)].into()));
        b.set_steps(report.map(|report| (key(), report)).into_iter().collect());
    }

    #[test]
    fn a_report_shows_while_it_is_true_and_only_the_operators_turn_needs_attention() {
        use Activity::*;
        let progress = [Step::Building, Step::FixingChecks, Step::Verifying];
        let waits = [Step::WaitingChecks, Step::WaitingReview];
        let needs = [Step::NeedsAnswer, Step::NeedsApproval, Step::NeedsHelp];
        let check = |activity, step: Step, count, shown| {
            let mut b = started(activity, Some(step));
            let text = [step.as_str()];
            let (texts, absent): (&[&str], &[&str]) =
                if shown { (&text, &[]) } else { (&[], &text) };
            shows(&mut b, count, texts, absent);
        };
        for step in progress {
            check(Working, step, "0 need", true);
            // Nothing explains why the work stopped.
            for stopped in [TurnFinished, Idle, Disconnected] {
                check(stopped, step, "1 need", false);
            }
        }
        for activity in [Working, TurnFinished, Idle, Unknown] {
            for step in waits {
                check(activity, step, "0 need", true);
            }
            for step in needs {
                check(activity, step, "1 need", true);
            }
        }
        for step in progress.into_iter().chain(waits) {
            check(NeedsPermission, step, "1 need", false);
            check(NeedsAttention, step, "1 need", false);
            check(Unchecked, step, "0 need", false);
        }
        shows(
            &mut started(TurnFinished, None),
            "1 need",
            &["turn finished"],
            &[],
        );
    }

    #[test]
    fn an_agent_that_works_again_drops_its_old_report() {
        for old in [Step::NeedsAnswer, Step::WaitingChecks] {
            let mut b = started(Activity::TurnFinished, Some(old));
            for _ in 0..2 {
                now(&mut b, Activity::Working, Some(old));
                shows(&mut b, "0 need", &["working"], &[old.as_str()]);
            }
            // The next stop has no reason of its own.
            now(&mut b, Activity::TurnFinished, Some(old));
            shows(&mut b, "1 need", &["turn finished"], &[old.as_str()]);
            // The same report again is a new one, also while the agent goes on.
            now(&mut b, Activity::Working, Some(old));
            let count = if old.waits() { "0 need" } else { "1 need" };
            let again = Report::new(old, Some(Report::new(old, None)));
            for activity in [Activity::Working, Activity::TurnFinished] {
                reported(&mut b, activity, Some(again));
                shows(&mut b, count, &[old.as_str()], &[]);
            }
            let new = Step::FixingChecks;
            now(&mut b, Activity::Working, Some(new));
            shows(&mut b, "0 need", &[new.as_str()], &[]);
        }
        // It waits for an approval by itself and never stopped, so the report holds.
        let step = Some(Step::NeedsApproval);
        let mut b = started(Activity::Working, step);
        now(&mut b, Activity::Working, step);
        shows(&mut b, "1 need", &["Needs your approval"], &[]);
    }

    #[test]
    fn a_failure_the_agent_works_on_needs_nobody_until_the_work_stops() {
        let failed = |fixable| Review {
            fixable,
            ..review("#7 failed: Lint", true)
        };
        let step = Some(Step::FixingChecks);
        let mut b = started(Activity::Working, step);
        b.set_reviews(Ok([("A-2".to_owned(), failed(true))].into()));
        shows(
            &mut b,
            "0 need",
            &["Fixing failed checks", "#7 failed: Lint"],
            &[],
        );
        for (activity, step) in [
            (Activity::TurnFinished, step),
            (Activity::TurnFinished, Some(Step::WaitingReview)),
            (Activity::Unknown, None),
        ] {
            now(&mut b, activity, step);
            shows(&mut b, "1 need", &["#7 failed: Lint"], &[]);
        }
        // Only the operator can solve this one.
        now(&mut b, Activity::Working, step);
        b.set_reviews(Ok([("A-2".to_owned(), failed(false))].into()));
        shows(&mut b, "1 need", &["#7 failed: Lint"], &[]);
    }

    #[test]
    fn a_finished_cleanup_needs_nobody_unless_the_sync_leaves_something() {
        let done = || started(Activity::TurnFinished, Some(Step::CleaningUp));
        for reason in [None, Some(workspace::PANE_OPEN)] {
            let mut b = done();
            b.blocked = reason
                .map(|r| ("A-2".to_owned(), r.to_owned()))
                .into_iter()
                .collect();
            assert!(b.unblock_finished(), "a sync removes the workspace");
            assert!(!b.unblock_finished(), "but only one");
            shows(&mut b, "0 need", &["Cleaning up"], &["cleanup blocked"]);
        }
        for (blocked, why) in [
            (vec![], "turn finished"),
            (vec![("A-2", "3 file(s)")], "3 file(s)"),
        ] {
            let mut b = done();
            // A sync that began before the agent finished says nothing about it.
            b.sync_begins();
            b.unblock_finished();
            let early = synced(&b, &[("A-2", workspace::PANE_OPEN)]);
            b.finish_sync(Ok(early));
            b.unblock_finished();
            shows(&mut b, "0 need", &["Cleaning up"], &["cleanup blocked"]);
            b.sync_begins();
            let left = synced(&b, &blocked);
            b.finish_sync(Ok(left));
            assert!(!b.unblock_finished());
            shows(&mut b, "1 need", &[why], &["Cleaning up"]);
        }
        // Unsafe leftovers don't wait for the agent.
        let mut b = started(Activity::Working, Some(Step::CleaningUp));
        let left = synced(&b, &[("A-2", "3 file(s)")]);
        b.finish_sync(Ok(left));
        shows(&mut b, "1 need", &["Cleaning up", "3 file(s)"], &[]);
    }

    #[test]
    fn each_new_idea_has_a_card_that_leads_to_its_pane() {
        let pane = |n: u8| Pane {
            session: "session:1".into(),
            block: Some(format!("block:{n}")),
        };
        let ideas = |ideas: Vec<workspace::Idea>| {
            Ok(Refining {
                ideas,
                ..Refining::default()
            })
        };
        let mut b = board();
        b.first = vec!["Doing".into(), "Ready".into()];
        b.refinable = vec!["To do".into()];
        let first = (pane(1), Activity::Idle, None);
        let building = (
            pane(2),
            Activity::Working,
            Some(Report::new(Step::Building, None)),
        );
        b.set_refining(ideas(vec![first.clone(), building.clone()]));
        // The first one still waits for its idea.
        shows(
            &mut b,
            "0 need",
            &["New idea", "New idea 2", "Building"],
            &[],
        );
        b.set_narrow(false);
        let s = screen(&b, 160, 45);
        assert!(s.contains("4 issue(s)") && !s.contains("not in last sync"));

        // Each keeps its name when the other closes, and through a sync.
        b.selected = Some("New idea 2".into());
        let asks = (
            pane(2),
            Activity::Working,
            Some(Report::new(Step::NeedsAnswer, None)),
        );
        b.set_refining(ideas(vec![asks]));
        let again = synced(&board(), &[]);
        b.finish_sync(Ok(again));
        shows(&mut b, "1 need", &["New idea 2", "Needs your answer"], &[]);
        for key in ['f', 'g'] {
            let action = press(&mut b, KeyCode::Char(key));
            assert_eq!(b.for_idea(action), Action::Show(pane(2)));
        }
        let start = press(&mut b, KeyCode::Char('s'));
        assert_eq!(b.for_idea(start), Action::None);
        assert!(b.notice.as_ref().unwrap().contains("not an issue yet"));

        b.set_refining(Err(anyhow::anyhow!("no answer")));
        shows(
            &mut b,
            "0 need",
            &["New idea 2", "unknown"],
            &["your answer"],
        );
        b.set_refining(ideas(vec![first]));
        b.set_refining(ideas(vec![]));
        assert_eq!(b.rows.len(), 4);
        assert_eq!(b.selected.as_deref(), Some("A-1"));
    }

    #[test]
    fn a_cleanup_that_waits_for_a_working_agent_needs_nobody() {
        let mut b = board();
        let blocked = synced(&b, &[("A-2", workspace::PANE_OPEN), ("A-3", "3 file(s)")]);
        b.finish_sync(Ok(blocked));
        let agents = |activity| Ok(["A-2", "A-3"].map(|k| (k.to_owned(), activity)).into());
        b.set_agents(agents(Activity::Working));
        for narrow in [false, true] {
            b.set_narrow(narrow);
            let s = screen(&b, 200, 40);
            assert!(!s.contains(workspace::PANE_OPEN), "{s}");
            assert!(s.contains("cleanup blocked: 3 file(s)"), "{s}");
            assert!(s.contains("1 need"), "{s}");
        }
        for activity in [Activity::Idle, Activity::Unknown] {
            b.set_agents(agents(activity));
            let s = screen(&b, 200, 40);
            assert!(s.contains(workspace::PANE_OPEN), "{activity:?}:\n{s}");
            assert!(s.contains("2 need"), "{activity:?}:\n{s}");
        }
        // It finished, and then went on before the sync.
        b.set_agents(agents(Activity::TurnFinished));
        assert!(b.unblock_finished());
        b.set_agents(agents(Activity::Working));
        let s = screen(&b, 200, 40);
        assert!(!s.contains(NEEDS_SYNC) && s.contains("1 need"), "{s}");
    }

    #[test]
    fn blocked_cleanup_stays_on_the_issue_until_a_sync_no_longer_finds_it() {
        let mut b = board();
        let blocked = synced(&b, &[("A-3", "its agent pane is still open")]);
        b.finish_sync(Ok(blocked));
        let s = screen(&b, 200, 20);
        for text in [
            "1 need attention",
            "! A-3",
            "cleanup blocked: its agent pane",
        ] {
            assert!(s.contains(text), "missing {text}:\n{s}");
        }
        press(&mut b, KeyCode::Char('a'));
        assert_eq!(b.selected.as_deref(), Some("A-3"));
        press(&mut b, KeyCode::Enter);
        let s = screen(&b, 80, 20);
        assert!(
            s.contains("cleanup blocked: its agent pane is still open"),
            "{s}"
        );

        b.finish_sync(Err(anyhow::anyhow!("offline")));
        assert!(screen(&b, 80, 20).contains("cleanup blocked"));
        let clean = synced(&b, &[]);
        b.finish_sync(Ok(clean));
        let s = screen(&b, 80, 20);
        assert!(
            !s.contains("cleanup blocked") && s.contains("0 need"),
            "{s}"
        );
    }

    #[test]
    fn a_lasting_problem_covers_newer_messages_only_once() {
        let mut b = board();
        let sync = |b: &mut Board, message: &str| {
            let mut result = synced(b, &[]);
            result.released.messages = vec![message.to_owned()];
            b.finish_sync(Ok(result));
        };
        sync(&mut b, "A-1: no access");
        assert_eq!(b.notice.as_deref(), Some("A-1: no access"));
        b.notice = Some("A-2 was not started".to_owned());
        sync(&mut b, "A-1: no access");
        assert_eq!(b.notice.as_deref(), Some("A-2 was not started"));
        sync(&mut b, "Released A-1");
        assert_eq!(b.notice.as_deref(), Some("Released A-1"));
    }

    #[test]
    fn failed_sync_keeps_cached_rows_and_success_marks_missing_issues() {
        let mut b = board();
        press(&mut b, KeyCode::Down);
        b.finish_sync(Err(anyhow::anyhow!("offline")));
        let s = screen(&b, 130, 20);
        assert!(
            s.contains("cached, synced") && s.contains("sync failed: offline"),
            "{s}"
        );
        assert!(
            s.contains("> A-2") && !s.contains("not in last sync"),
            "{s}"
        );

        let started = Utc::now();
        let mut gone = row("A-1", "To do");
        gone.issue.last_synced = Some(started - chrono::Duration::seconds(1));
        let mut seen = row("A-2", "Done");
        seen.issue.last_synced = Some(started);
        b.finish_sync(Ok(Synced {
            synced_from: Some(started),
            skipped: 0,
            rows: vec![gone, seen],
            others: vec![],
            open: BTreeSet::new(),
            released: Released::default(),
        }));
        let s = screen(&b, 130, 20);
        assert!(!s.contains("cached") && !s.contains("offline"), "{s}");
        assert_eq!(s.matches("not in last sync").count(), 1, "{s}");
        assert!(s.contains("> A-2"), "selection follows the issue: {s}");
    }

    #[test]
    fn a_claimed_issue_without_an_agent_was_started_outside() {
        let outside = "started outside Clabby";
        let mut b = board();
        b.selected = Some("A-3".into());
        let focus = || Action::Focus("A-3".into());
        assert!(!screen(&b, 130, 20).contains(outside), "no [start]");
        assert_eq!(press(&mut b, KeyCode::Char('g')), focus());

        b.first = vec!["Done".into(), "To do".into()];
        let s = screen(&b, 130, 20);
        assert_eq!(s.matches(outside).count(), 1, "{s}");
        assert_eq!(s.matches("no agent").count(), 3, "{s}");
        assert_eq!(press(&mut b, KeyCode::Char('g')), Action::None);
        let s = screen(&b, 130, 20);
        assert!(s.contains("A-3 was started outside Clabby"), "{s}");
        press(&mut b, KeyCode::Enter);
        let s = screen(&b, 130, 20);
        assert!(s.contains("Agent:    started outside Clabby"), "{s}");

        // An agent we started, whether or not its session is recorded yet.
        b.set_agents(Ok([("A-3".to_owned(), Activity::Unknown)].into()));
        assert_eq!(press(&mut b, KeyCode::Char('g')), focus());
        b.set_agents(Ok(HashMap::new()));
        let row = b.rows.iter_mut().find(|r| r.issue.key == "A-3").unwrap();
        *row = with_session(row.clone(), SessionStatus::Running);
        assert_eq!(press(&mut b, KeyCode::Char('g')), focus());
    }

    #[test]
    fn t_switches_the_agent_that_s_starts() {
        let mut b = board();
        assert!(!screen(&b, 130, 20).contains("agent:"));
        press(&mut b, KeyCode::Char('t'));
        assert!(screen(&b, 130, 20).contains("no agents are configured"));

        b.starters = vec!["claude".into(), "codex".into()];
        b.starter = Some("claude".into());
        for expected in ["codex", "claude"] {
            press(&mut b, KeyCode::Char('t'));
            assert_eq!(b.starter.as_deref(), Some(expected));
            assert!(screen(&b, 130, 20).contains(&format!("agent: {expected}")));
        }
        // The whole key help fits a standard terminal, also in details.
        assert!(screen(&b, 80, 20).contains("q quit"));
        press(&mut b, KeyCode::Enter);
        assert!(screen(&b, 80, 20).contains("q quit"));
    }

    #[tokio::test]
    async fn partial_sync_keeps_cached_rows_until_the_next_complete_sync() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let mut b = board();
        b.finish_sync(refresh(&config, &db).await);
        assert_eq!(b.rows.len(), 3);

        let tracker = tmp.path().join("tracker.mjs");
        std::fs::write(&tracker, "console.log('[{},null]')").unwrap();
        b.finish_sync(refresh(&config, &db).await);
        assert_eq!(b.rows.len(), 3);
        assert_eq!(current_rows(&db, b.synced_from).await.unwrap().len(), 3);
        let rendered = screen(&b, 80, 20);
        assert!(rendered.contains("2 skipped"), "{rendered}");
        assert!(!rendered.contains("not in last sync"), "{rendered}");

        std::fs::write(&tracker, "console.log('[]')").unwrap();
        b.finish_sync(refresh(&config, &db).await);
        assert!(b.rows.is_empty());
        assert!(!screen(&b, 80, 20).contains("skipped"));
    }

    #[tokio::test]
    async fn issues_the_tracker_stops_returning_leave_unless_work_remains() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let keys = |rows: &[OverviewRow]| -> Vec<String> {
            rows.iter().map(|r| r.issue.key.clone()).collect()
        };
        let before = refresh(&config, &db).await.unwrap();
        assert_eq!(before.rows.len(), 3);
        let mut run = db.insert_run("PROJ-12", "one", "b", "w").await.unwrap();

        std::fs::write(tmp.path().join("tracker.mjs"), "console.log('[]')").unwrap();
        let after = refresh(&config, &db).await.unwrap();
        assert_eq!(keys(&after.rows), ["PROJ-12"], "its run is still open");
        assert_eq!(db.list_issues().await.unwrap().len(), 3, "cache is kept");

        let since = after.synced_from;
        for state in [RunState::Leftover, RunState::Released] {
            run.state = state;
            db.update_run(&run).await.unwrap();
            assert!(current_rows(&db, since).await.unwrap().is_empty());
        }
        // Until a sync succeeds nothing is known to be gone.
        assert_eq!(current_rows(&db, None).await.unwrap().len(), 3);
    }

    #[test]
    fn unusable_selection_files_are_ignored() {
        let tmp = assert_fs::TempDir::new().unwrap();
        let file = tmp.child("board.json");
        assert_eq!(load_saved::<Saved>(file.path()), Saved::default());
        for bad in ["", "not json", "[]", r#"{"selected":3}"#] {
            file.write_str(bad).unwrap();
            assert_eq!(load_saved::<Saved>(file.path()), Saved::default());
        }
    }

    /// The real loop against the offline tracker: sync, move, quit, then reopen.
    #[tokio::test]
    async fn selection_survives_reopening_the_board() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        refresh(&config, &db).await.unwrap();

        let open = async |keys: &[KeyCode]| {
            let screen = SharedScreen::new(140, 20);
            let (tx, rx) = mpsc::unbounded_channel();
            for &code in keys {
                tx.send(Event::Key(KeyEvent::from(code))).unwrap();
            }
            screen.play(rx, &config, &db, async {}).await;
            screen.text()
        };
        let quit = KeyCode::Char('q');
        open(&[KeyCode::Right, KeyCode::Char('r'), quit]).await;
        let chosen = load_saved::<Saved>(&saved_file(&config)).selected.unwrap();
        let reopened = open(&[quit]).await;
        assert!(reopened.contains(&format!("> {chosen}")), "{reopened}");
        assert_ne!(chosen, "PROJ-12", "the test must move off the first card");
    }

    /// A test screen that can be read while the event loop is drawing on it.
    #[derive(Clone)]
    struct SharedScreen(Arc<Mutex<TestBackend>>);

    type Drawn<T = ()> = std::result::Result<T, Infallible>;

    impl Backend for SharedScreen {
        type Error = Infallible;
        fn draw<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(&mut self, cells: I) -> Drawn {
            self.0.lock().unwrap().draw(cells)
        }
        fn hide_cursor(&mut self) -> Drawn {
            self.0.lock().unwrap().hide_cursor()
        }
        fn show_cursor(&mut self) -> Drawn {
            self.0.lock().unwrap().show_cursor()
        }
        fn get_cursor_position(&mut self) -> Drawn<Position> {
            self.0.lock().unwrap().get_cursor_position()
        }
        fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> Drawn {
            self.0.lock().unwrap().set_cursor_position(position)
        }
        fn clear(&mut self) -> Drawn {
            self.0.lock().unwrap().clear()
        }
        fn clear_region(&mut self, region: ClearType) -> Drawn {
            self.0.lock().unwrap().clear_region(region)
        }
        fn size(&self) -> Drawn<Size> {
            self.0.lock().unwrap().size()
        }
        fn window_size(&mut self) -> Drawn<WindowSize> {
            self.0.lock().unwrap().window_size()
        }
        fn flush(&mut self) -> Drawn {
            Ok(())
        }
    }

    impl SharedScreen {
        fn new(width: u16, height: u16) -> Self {
            Self(Arc::new(Mutex::new(TestBackend::new(width, height))))
        }

        fn text(&self) -> String {
            self.0.lock().unwrap().to_string()
        }

        fn found<'a>(&self, texts: &[&'a str]) -> Vec<&'a str> {
            let screen = self.text();
            let found = texts.iter().filter(|text| screen.contains(**text));
            found.copied().collect()
        }

        async fn gone(&self, text: &str) {
            let expected = format!("no {text:?} on the screen");
            until(LIMIT, &expected, || self.found(&[text]), Vec::is_empty).await;
        }

        async fn shows(&self, seconds: u64, wanted: &[&str]) {
            let limit = Duration::from_secs(seconds);
            let expected = format!("{wanted:?} on the screen");
            let all = |found: &Vec<&str>| found.len() == wanted.len();
            until(limit, &expected, || self.found(wanted), all).await;
        }

        /// Runs the real loop while `script` uses it. The script ends by quitting the board.
        async fn play(
            &self,
            input: mpsc::UnboundedReceiver<Event>,
            config: &Config,
            db: &Db,
            script: impl Future<Output = ()>,
        ) {
            let end = self.play_installed(input, config, db, None, script).await;
            assert_eq!(end, End::Quit);
        }

        /// The same for a board that updates itself. The script ends by quitting or restarting it.
        async fn play_installed(
            &self,
            input: mpsc::UnboundedReceiver<Event>,
            config: &Config,
            db: &Db,
            updates: Option<Updates>,
            script: impl Future<Output = ()>,
        ) -> End {
            let _shown = ShownOnFailure(self);
            let mut terminal = Terminal::new(self.clone()).unwrap();
            let run = event_loop(
                &mut terminal,
                input,
                config,
                db,
                io::sink(),
                |_| Ok(()),
                updates,
            );
            tokio::pin!(run);
            tokio::select! {
                biased;
                () = script => {}
                ended = &mut run => panic!("the board closed too early: {ended:?}"),
            }
            let closed = tokio::time::timeout(LIMIT, run).await;
            closed.expect("the board should close").unwrap()
        }
    }

    /// Prints the screen below any failure, whether of a wait or of another check.
    struct ShownOnFailure<'a>(&'a SharedScreen);

    impl Drop for ShownOnFailure<'_> {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("the screen last showed:\n{}", self.0.text());
            }
        }
    }

    /// For waits that need no limit of their own.
    const LIMIT: Duration = Duration::from_secs(30);

    /// Waits until what it sees is `done`. The limit is real time, because tests move the clock.
    async fn until<T: std::fmt::Debug>(
        limit: Duration,
        expected: &str,
        see: impl Fn() -> T,
        done: impl Fn(&T) -> bool,
    ) {
        let start = std::time::Instant::now();
        loop {
            let seen = see();
            if done(&seen) {
                return;
            }
            let late = start.elapsed() > limit;
            assert!(!late, "expected {expected}, but last saw {seen:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Replaces the state of the fake Rex. Written aside, then renamed, so the fake never
    /// reads half a file.
    fn set_rex(tmp: &assert_fs::TempDir, state: &Value) {
        let next = tmp.path().join("rex.next");
        std::fs::write(&next, state.to_string()).unwrap();
        let start = std::time::Instant::now();
        // Windows refuses the rename while the fake has the file open.
        while let Err(e) = std::fs::rename(&next, tmp.path().join("rex.json")) {
            let late = start.elapsed() > LIMIT;
            assert!(!late, "expected to replace rex.json, but last saw {e:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[tokio::test]
    async fn an_open_board_syncs_by_itself() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let screen = SharedScreen::new(140, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let script = async {
            screen.shows(20, &["PROJ-12"]).await;
            screen.gone("syncing").await;
            std::fs::write(tmp.path().join("tracker.mjs"), "console.log('[]')").unwrap();
            skip(SYNC).await;
            screen.gone("PROJ-12").await;
            tx.send(Event::Key(KeyEvent::from(KeyCode::Char('q'))))
                .unwrap();
        };
        screen.play(rx, &config, &db, script).await;
    }

    /// Held by tests that choose the Rex for the whole process.
    static REX: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    #[test]
    fn only_a_finished_agent_unblocks_a_cleanup_that_waited_for_it() {
        let mut b = board();
        let reasons = [("A-2", workspace::PANE_OPEN), ("A-3", "3 file(s)")];
        let blocked = synced(&b, &reasons);
        b.finish_sync(Ok(blocked));
        for activity in [Activity::Idle, Activity::Unknown, Activity::NeedsAttention] {
            b.set_agents(Ok(["A-2", "A-3"].map(|k| (k.to_owned(), activity)).into()));
            assert!(!b.unblock_finished(), "{activity:?}");
        }
        for activity in [Activity::TurnFinished, Activity::Disconnected] {
            let blocked = synced(&b, &reasons);
            b.finish_sync(Ok(blocked));
            b.set_agents(Ok(["A-2", "A-3"].map(|k| (k.to_owned(), activity)).into()));
            assert!(b.unblock_finished(), "{activity:?}");
            assert_eq!(b.blocked["A-2"], "waiting for a sync");
            assert_eq!(b.blocked["A-3"], "3 file(s)");
            assert!(!b.unblock_finished(), "one sync per finished agent");
        }
    }

    #[tokio::test]
    async fn a_requeued_run_frees_capacity_only_after_its_pane_is_confirmed_gone() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        let file = tmp.path().join("clabby.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(
            &file,
            text + r#"
[start]
from = "To Do"
claim = "In Progress"
check = "exit 1"
next = "echo PROJ-31"
base = "HEAD"
branch = "{{ key }}"
agent = "one"
launch = { one = ["one"] }
"#,
        )
        .unwrap();
        let config = Config::load(&file).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let git = "git init -q && git -c user.name=t -c user.email=t commit -q --allow-empty -m t";
        assert!(clabby_core::runner::run_capture(git, Some(tmp.path()))
            .await
            .unwrap()
            .success());
        let key = "PROJ-12";
        let mut run = db
            .insert_run(key, "one", "b", &tmp.path().to_string_lossy())
            .await
            .unwrap();
        let pane = json!({"session":"session:1","block":"block:1"});
        start::launched(&db, &mut run, pane.to_string())
            .await
            .unwrap();
        set_rex(&tmp, &json!({"blocks":[]}));
        let busy = async || refresh(&config, &db).await.unwrap().work().1.contains(key);
        assert!(busy().await, "still claimed");
        let issues = tmp.path().join("issues.json");
        let original = std::fs::read_to_string(&issues).unwrap();
        std::fs::write(&issues, original.replacen("In Progress", "To Do", 1)).unwrap();
        set_rex(&tmp, &json!({"blocks":[{"block_id":"block:1"}]}));
        assert!(busy().await, "still open");
        set_rex(&tmp, &json!({"blocks":[], "fail":"all"}));
        assert!(busy().await, "unknown");
        set_rex(&tmp, &json!({"blocks":[]}));
        let lock = start::lock(&config).unwrap();
        assert!(
            busy().await,
            "a busy lock defers recovery without failing sync"
        );
        drop(lock);
        let sync = refresh(&config, &db).await.unwrap();
        assert!(!sync.work().1.contains(key), "ready and disconnected");
        let pending = db.open_run(key).await.unwrap().unwrap();
        assert_eq!(
            pending.state.as_str(),
            "claiming",
            "older boards can still read this run"
        );
        assert_eq!(pending.session_id, run.session_id);
        assert!(!busy().await, "another sync keeps the slot free");
        let next = workspace::next(
            &config,
            &db,
            &sync.released.blocked,
            &sync.released.requeued,
        )
        .await
        .unwrap();
        assert_eq!(next.key.as_deref(), Some("PROJ-31"));
        std::fs::write(&issues, original).unwrap();
        let result = start::prepare(&db, &config, &EventBus::new(), key, None).await;
        assert!(result
            .err()
            .unwrap()
            .to_string()
            .contains("never confirmed"));
        std::fs::write(&issues, "[]").unwrap();
        assert!(busy().await, "cached ready is insufficient");
        start::launched(&db, &mut run, pane.to_string())
            .await
            .unwrap();
        let next = workspace::next(
            &config,
            &db,
            &sync.released.blocked,
            &sync.released.requeued,
        )
        .await
        .unwrap();
        assert_eq!(next.key, None, "a newer session takes the slot back");
    }

    /// The real loop: the cleanup must not wait for the next regular sync.
    #[tokio::test]
    async fn closing_the_pane_finishes_a_blocked_cleanup() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(tmp.path())
            .status();
        assert!(git.unwrap().success());
        let file = tmp.path().join("clabby.toml");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str(
            r#"
[start]
from = "none"
claim = "none"
check = "node -e process.exit(1)"
base = "main"
branch = "{{ key }}"
agent = "one"
launch = { one = ["one"] }
"#,
        );
        std::fs::write(&file, text).unwrap();
        let config = Config::load(&file).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        // Its folder is already gone, so only the open pane holds the cleanup back.
        let gone = tmp.path().join("wt").join("PROJ-12");
        let mut run = db
            .insert_run("PROJ-12", "one", "b", &gone.to_string_lossy())
            .await
            .unwrap();
        run.state = RunState::Active;
        run.terminal = Some(json!({"session": "session:1", "block": "block:1"}).to_string());
        db.update_run(&run).await.unwrap();
        let panes = |blocks: Value| {
            set_rex(&tmp, &json!({ "blocks": blocks }));
        };
        panes(json!([{"block_id": "block:1"}]));

        let screen = SharedScreen::new(200, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let script = async {
            screen.shows(20, &["cleanup blocked: its agent pane"]).await;
            panes(json!([]));
            screen.shows(20, &["Released PROJ-12"]).await;
            tx.send(Event::Key(KeyEvent::from(KeyCode::Char('q'))))
                .unwrap();
        };
        screen.play(rx, &config, &db, script).await;
        assert!(db.open_runs().await.unwrap().is_empty());
    }

    /// The real loop polling a fake Rex, through every way a report can change.
    #[tokio::test]
    async fn agent_states_follow_rex_without_a_sync_or_blocking_input() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        std::env::set_var("REX_BLOCK", "block:board");
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        refresh(&config, &db).await.unwrap();
        for key in ["PROJ-12", "PROJ-31", "PROJ-44"] {
            let mut run = db.insert_run(key, "one", key, key).await.unwrap();
            run.state = RunState::Active;
            let pane = json!({"session": "session:1", "block": format!("block:{key}")});
            run.terminal = Some(pane.to_string());
            db.update_run(&run).await.unwrap();
        }
        let runs = db.open_runs().await.unwrap();
        let tracker = std::fs::read(tmp.path().join("issues.json")).unwrap();
        let report = |fail: &str, panes: &[(&str, Value)]| {
            let blocks: Vec<Value> = panes
                .iter()
                .map(|(key, records)| {
                    json!({"block_id": format!("block:{key}"), "window_id": "window:1", "records": records})
                })
                .collect();
            set_rex(&tmp, &json!({"blocks": blocks, "fail": fail}));
        };
        let blocked = |at: &str| json!([{"state": "blocked", "kind": "permission", "msg": "SECRET", "updated_at": at}]);
        let (new, old) = ("2026-01-02T00:00:00Z", "2026-01-01T00:00:00Z");
        let waiting = [
            ("PROJ-12", blocked(new)),
            ("PROJ-31", blocked(new)),
            ("PROJ-44", json!([])), // a harness without status support
        ];
        report("", &waiting);

        let screen = SharedScreen::new(140, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let send = |c: char| {
            let key = KeyEvent::from(KeyCode::Char(c));
            tx.send(Event::Key(key)).unwrap();
        };
        let script = async {
            let both = ["2 need attention", "! PROJ-12", "! PROJ-31"];
            screen.shows(20, &both).await;
            screen.shows(20, &["agent unknown", "synced"]).await;
            assert!(!screen.text().contains("SECRET"));
            // "cached, synced" also matches above, so let the opening sync finish.
            screen.gone("syncing").await;
            // Only polling may pick up what follows: a sync would now fail visibly.
            std::fs::remove_file(tmp.path().join("tracker.mjs")).unwrap();

            // The next report wins even if it is older, and an unknown one hides nothing.
            let older = json!([{"state": "working", "updated_at": old}]);
            let unknown = json!([{"state": "new", "updated_at": new}]);
            report("", &[("PROJ-12", older), ("PROJ-31", unknown)]);
            let changed = ["1 need attention", "agent working", "agent unknown"];
            screen.shows(20, &changed).await;
            // PROJ-44 lost its pane.
            let lost = ["! PROJ-44", "agent disconnected"];
            screen.shows(20, &lost).await;

            report("all", &waiting);
            screen.shows(20, &["0 need attention"]).await;
            let unknown = || screen.text().matches("agent unknown").count();
            until(LIMIT, "3 unknown agents", unknown, |n| *n >= 3).await;

            report("", &waiting);
            screen.shows(20, &both).await;
            send('a');
            screen.shows(5, &["> ! PROJ-31"]).await;
            send('g');
            let state = || std::fs::read_to_string(tmp.path().join("rex.json")).unwrap();
            let focused = r#""focused":"block:PROJ-31""#;
            until(LIMIT, focused, state, |state| state.contains(focused)).await;

            // Both the poll and the focus are now stuck, and keys still work.
            report("hang", &waiting);
            send('g');
            send('a');
            screen.shows(5, &["> ! PROJ-12"]).await;
            send('q');
        };
        screen.play(rx, &config, &db, script).await;

        assert_eq!(db.open_runs().await.unwrap(), runs);
        let calls = std::fs::read_to_string(tmp.path().join("rex-calls.log")).unwrap();
        for call in calls.lines() {
            let reads = call.starts_with("whoami") || call.contains(" program_status ");
            let jump = [
                "block ls ",
                "client ls ",
                "focus ",
                "-C client:phone do session.select ",
            ];
            let jump = jump.iter().any(|allowed| call.starts_with(allowed));
            assert!(reads || jump, "unexpected: {call}");
        }
        let after = std::fs::read(tmp.path().join("issues.json")).unwrap();
        assert_eq!(after, tracker, "reading states never changes the tracker");
        assert!(!screen.text().contains("sync failed"));
    }

    /// The real loop with an agent for PROJ-31, a refining session for PROJ-12 and a fake Rex
    /// with two devices.
    struct Jumps {
        tmp: assert_fs::TempDir,
        config: Config,
        db: Db,
        screen: SharedScreen,
        keys: mpsc::UnboundedSender<Event>,
        _rex: tokio::sync::MutexGuard<'static, ()>,
    }

    impl Jumps {
        async fn new() -> (Self, mpsc::UnboundedReceiver<Event>) {
            let _rex = REX.lock().await;
            let tmp = assert_fs::TempDir::new().unwrap();
            tmp.copy_from("tests/fixtures", &["*"]).unwrap();
            let fake = tmp.path().join("fake-rex.mjs");
            std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
            std::env::set_var("REX_BLOCK", "block:board");
            let file = tmp.path().join("clabby.toml");
            let mut text = std::fs::read_to_string(&file).unwrap();
            text.push_str(
                r#"
[start]
from = "none"
claim = "none"
check = "node -e process.exit(1)"
base = "main"
branch = "{{ key }}"
agent = "one"
launch = {}

[refine]
from = ["In Progress"]
cwd = "."
launch = { one = ["one"], two = ["two", "{{ key }}"] }
idea = { one = ["one"] }
"#,
            );
            std::fs::write(&file, text).unwrap();
            let config = Config::load(&file).unwrap();
            let db = Db::connect(config.db_file()).await.unwrap();
            refresh(&config, &db).await.unwrap();
            let mut run = db.insert_run("PROJ-31", "one", "b", "wt").await.unwrap();
            run.state = RunState::Active;
            run.terminal = Some(json!({"session": "session:1", "block": "block:1"}).to_string());
            db.update_run(&run).await.unwrap();
            let (keys, input) = mpsc::unbounded_channel();
            let screen = SharedScreen::new(200, 24);
            let jumps = Self {
                tmp,
                config,
                db,
                screen,
                keys,
                _rex,
            };
            jumps.rex(json!({}));
            (jumps, input)
        }

        /// Sets the state of Rex: the usual one with this change.
        fn rex(&self, change: Value) {
            let mut state = json!({"blocks": [agent(), refining()], "clients": devices()});
            let change = change.as_object().unwrap().clone();
            state.as_object_mut().unwrap().extend(change);
            set_rex(&self.tmp, &state);
        }

        fn calls(&self, start: &str) -> Vec<String> {
            let log = std::fs::read_to_string(self.tmp.path().join("rex-calls.log")).unwrap();
            let calls = log.lines().filter(|call| call.starts_with(start));
            calls.map(str::to_owned).collect()
        }

        fn send(&self, c: char) {
            let key = KeyEvent::from(KeyCode::Char(c));
            self.keys.send(Event::Key(key)).unwrap();
        }

        async fn opened(&self) {
            self.screen.shows(20, &["! PROJ-31", "refining"]).await;
            self.screen.gone("syncing").await; // its messages would replace others
        }

        async fn select_agent(&self) {
            self.opened().await;
            self.send('a');
            self.screen.shows(5, &["> ! PROJ-31"]).await;
        }

        async fn narrow(&self) {
            self.opened().await;
            self.screen.0.lock().unwrap().resize(57, 30);
            self.keys.send(Event::Resize(57, 30)).unwrap();
            self.screen.shows(5, &["+ Idea"]).await;
        }

        /// Waits for the last of these jumps, given all of them so far.
        async fn jumped(&self, all: &[String]) {
            let window = all.last().unwrap().rsplit('=').next().unwrap();
            let expected = format!("a jump to {window} ({all:?})");
            until(LIMIT, &expected, || self.calls("-C"), |sent| sent == all).await;
        }

        async fn focused(&self, all: &[&str]) {
            let expected = format!("the focus on {}", all.last().unwrap());
            let all: Vec<_> = all
                .iter()
                .map(|b| format!("focus -s session:1 {b}"))
                .collect();
            until(
                LIMIT,
                &expected,
                || self.calls("focus"),
                |sent| *sent == all,
            )
            .await;
        }

        async fn play(
            &self,
            input: mpsc::UnboundedReceiver<Event>,
            script: impl Future<Output = ()>,
        ) {
            self.screen
                .play(input, &self.config, &self.db, script)
                .await;
        }
    }

    fn agent() -> Value {
        json!({"block_id": "block:1", "window_id": "window:2", "records": [{"state": "blocked"}]})
    }

    fn refining() -> Value {
        json!({"block_id": "block:2", "window_id": "window:3", "label": "Refine PROJ-12"})
    }

    /// The pane of an idea that the operator has already written down, unless it is idle.
    fn idea(state: &str) -> Value {
        json!({"block_id": "block:9", "window_id": "window:4",
            "label": "Refine a new idea", "records": [{"state": state}]})
    }

    fn app(id: &str, session: &str) -> Value {
        json!({"client_id": id, "info": {"kind": "app"}, "session_ids": [session],
            "connection_state": "connected"})
    }

    fn devices() -> Value {
        json!([
            app("client:laptop", "session:1"),
            app("client:phone", "session:1")
        ])
    }

    /// The call that shows a window on a device.
    fn select(client: &str, window: &str) -> String {
        format!("-C {client} do session.select session_id=session:1 window_id={window}")
    }

    #[tokio::test]
    async fn going_to_an_agent_shows_it_on_the_device_in_use() {
        let (b, input) = Jumps::new().await;
        let mut sent = Vec::new();
        let script = async {
            b.select_agent().await;
            for client in ["client:phone", "client:laptop"] {
                b.rex(json!({"owner": client}));
                b.send('g');
                sent.push(select(client, "window:2"));
                b.jumped(&sent).await;
            }
            assert_eq!(b.calls("focus").len(), 2);
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), sent);
    }

    #[tokio::test]
    async fn an_agent_that_cannot_be_shown_moves_no_device_or_focus() {
        let (b, input) = Jumps::new().await;
        let script = async {
            b.select_agent().await;
            let away = json!([
                app("client:laptop", "session:1"),
                app("client:phone", "session:2")
            ]);
            let mut offline = devices();
            offline[1]["connection_state"] = json!("disconnected");
            let mut cli = devices();
            cli[1]["info"]["kind"] = json!("cli");
            let not_connected = "is not connected to its Rex session";
            for (change, why) in [
                (json!({"owner": null}), "does not say which device"),
                (json!({"clients": away}), not_connected),
                (json!({"blocks": [refining()]}), "no longer open"),
                (json!({"clients": offline}), not_connected),
                (
                    json!({"blocks": [{"block_id": "block:1"}, refining()]}),
                    "in no Rex window",
                ),
                (json!({"clients": cli}), not_connected),
            ] {
                b.rex(change);
                b.send('g');
                b.screen.shows(10, &[why]).await;
            }
            b.send('q');
        };
        b.play(input, script).await;
        assert!(b.calls("-C").is_empty(), "no device gets a command");
        assert!(b.calls("focus").is_empty(), "nor does the focus move");
    }

    #[tokio::test]
    async fn a_device_that_refuses_or_ignores_a_jump_gets_one_command_per_press() {
        let (b, input) = Jumps::new().await;
        let jump = select("client:phone", "window:2");
        let script = async {
            b.select_agent().await;
            b.rex(json!({"refuse": "Error: Turn on Remote Control in its Settings."}));
            b.send('g');
            let refused = "PROJ-31: Turn on Remote Control";
            b.screen.shows(10, &[refused]).await;
            b.rex(json!({"silent": true}));
            b.send('g');
            let ignored = "did not answer; swipe to the pane";
            b.screen.shows(10, &[ignored]).await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), [jump.clone(), jump]);
    }

    #[tokio::test]
    async fn going_to_a_refining_session_shows_it_on_the_device_in_use() {
        let (b, input) = Jumps::new().await;
        let sent = [select("client:phone", "window:3")];
        let script = async {
            b.select_agent().await;
            b.keys
                .send(Event::Key(KeyEvent::from(KeyCode::Left)))
                .unwrap();
            b.screen.shows(5, &["> PROJ-12"]).await;
            b.send('g');
            b.send('t');
            let message = "no agents are configured";
            b.screen.shows(5, &[message]).await;
            b.jumped(&sent).await;
            // The end of the jump clears the message.
            b.screen.gone(message).await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), sent);
    }

    #[tokio::test]
    async fn opening_a_session_on_a_wide_screen_only_moves_the_focus() {
        let (b, input) = Jumps::new().await;
        let script = async {
            b.opened().await;
            b.screen.shows(5, &["> PROJ-12"]).await;
            b.rex(json!({"blocks": [agent()]}));
            b.send('f');
            b.focused(&["block:101"]).await;
            b.screen.gone("opening").await;
            // Nor is a new idea shown, which gets its own pane beside that one.
            b.send('n');
            b.focused(&["block:101", "block:102"]).await;
            b.screen.gone("opening").await;
            b.send('q');
        };
        b.play(input, script).await;
        assert!(b.calls("-C").is_empty());
        assert_eq!(b.calls("run").len(), 2);
    }

    #[tokio::test]
    async fn pressing_n_again_returns_to_the_pane_that_waits_for_its_idea() {
        let (b, input) = Jumps::new().await;
        let sent = [select("client:phone", "window:1")];
        let script = async {
            b.opened().await;
            b.send('n');
            b.focused(&["block:102"]).await;
            b.screen.gone("opening").await;
            assert!(b.calls("-C").is_empty());
            b.send('n');
            b.jumped(&sent).await;
            assert_eq!(b.calls("run").len(), 1, "no other pane opens");
            b.screen.gone("opening").await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), sent);
    }

    #[tokio::test]
    async fn an_update_restarts_an_untouched_board_and_changes_nothing_else() {
        let (b, mut input) = Jumps::new().await;
        let install = assert_fs::TempDir::new().unwrap();
        let mut updates = update::tests::offline(install.path(), How::Normally);
        updates.build = Some(b"new".to_vec());
        let script = async {
            b.opened().await;
            b.send('n');
            b.focused(&["block:102"]).await;
            b.screen.gone("opening").await;
            b.select_agent().await;
            b.keys
                .send(Event::Key(KeyEvent::from(KeyCode::Enter)))
                .unwrap();
            b.screen.shows(5, &["Esc back"]).await;
            skip(UNTOUCHED - Duration::from_secs(10)).await;
            b.screen.shows(20, &["Esc back"]).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            skip(Duration::from_secs(10)).await;
        };
        let (config, db) = (&b.config, &b.db);
        let play = b
            .screen
            .play_installed(input, config, db, Some(updates), script);
        assert_eq!(play.await, End::Restart);

        // The new version, and then the old one because the new one did not start.
        // Another board of the project shows something else by now.
        let kept = saved_file(&b.config).with_extension("1.json");
        std::fs::write(saved_file(&b.config), r#"{"selected":"PROJ-12"}"#).unwrap();
        for (how, news) in [
            (How::Updated, "Updated to 0.1.0"),
            (How::Failed, "Update failed, so 0.1.0 is back"),
        ] {
            assert!(kept.exists());
            b.screen.0.lock().unwrap().clear().unwrap();
            let (keys, reopened) = mpsc::unbounded_channel();
            input = reopened;
            let updates = update::tests::offline(install.path(), how);
            let script = async {
                b.screen.shows(20, &["PROJ-31", "Esc back", news]).await;
                let keys = keys;
                if how == How::Updated {
                    return; // ends before it counts as started
                }
                keys.send(Event::Key(KeyEvent::from(KeyCode::Char('n'))))
                    .unwrap();
                until(LIMIT, "a jump", || b.calls("-C").len(), |n| *n == 1).await;
                assert_eq!(b.calls("run").len(), 1, "no other pane opens");
                b.screen.gone(news).await; // the operator has seen it
                keys.send(Event::Key(KeyEvent::from(KeyCode::Char('q'))))
                    .unwrap();
            };
            let play = b
                .screen
                .play_installed(input, config, db, Some(updates), script);
            assert_eq!(play.await, End::Quit);
        }
        assert!(!kept.exists());
    }

    #[tokio::test]
    async fn a_board_says_why_it_cannot_update_until_it_can() {
        let (b, input) = Jumps::new().await;
        // The error of a project without a repository would cover the message.
        let git = clabby_core::runner::run_capture("git init -q", Some(&b.config.root_dir)).await;
        assert!(git.unwrap().success());
        let install = assert_fs::TempDir::new().unwrap();
        let mut updates = update::tests::offline(install.path(), How::Updated);
        updates.build = Some(b"new".to_vec());
        let project = install.path().join("clabby.toml");
        let pinned = project.clone();
        updates.reopens = Box::new(move || {
            anyhow::ensure!(pinned.exists(), "the project is gone");
            Ok(())
        });
        // An older message must not hide it.
        let mut before = board();
        before.notice = Some("an older message".to_owned());
        let kept = saved_file(&b.config).with_extension("1.json");
        save(&kept, &before.keep(Saved::default(), None)).unwrap();
        let script = async {
            b.opened().await;
            b.screen.shows(20, &["an older message"]).await;
            skip(UNTOUCHED).await;
            b.screen
                .shows(20, &["could not update: the project is gone"])
                .await;
            std::fs::write(&project, "").unwrap();
            skip(UNTOUCHED).await;
        };
        let (config, db) = (&b.config, &b.db);
        let play = b
            .screen
            .play_installed(input, config, db, Some(updates), script);
        assert_eq!(play.await, End::Restart);
        let kept: Kept = load_saved(&kept);
        assert_eq!(kept.notice, None, "that failure is over");
    }

    #[tokio::test]
    async fn an_open_idea_never_leaves_a_board_that_restarts() {
        let (b, input) = Jumps::new().await;
        b.rex(json!({"blocks": [agent(), refining(), idea("working")]}));
        let mut before = board();
        let pane = Pane {
            session: "s".into(),
            block: Some("block:9".into()),
        };
        before.idea_panes.insert("New idea".to_owned(), pane);
        let kept = saved_file(&b.config).with_extension("1.json");
        save(&kept, &before.keep(Saved::default(), None)).unwrap();
        let install = assert_fs::TempDir::new().unwrap();
        let updates = update::tests::offline(install.path(), How::Updated);
        let script = async {
            b.screen.shows(20, &["New idea"]).await;
            for _ in 0..300 {
                tokio::time::sleep(Duration::from_millis(10)).await;
                assert!(!b.screen.found(&["New idea"]).is_empty());
            }
            b.send('q');
        };
        let (config, db) = (&b.config, &b.db);
        let play = b
            .screen
            .play_installed(input, config, db, Some(updates), script);
        assert_eq!(play.await, End::Quit);
    }

    #[tokio::test]
    async fn an_update_is_shown_only_briefly_and_the_next_waits_for_a_sync() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let file = tmp.path().join("clabby.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text.replace("node tracker.mjs issues.json fetch", "node wait.cjs");
        std::fs::write(&file, text).unwrap();
        let wait = r#"
const fs = require("fs");
const answer = () => fs.existsSync("go") ? console.log(fs.readFileSync("issues.json", "utf8")) : setTimeout(answer, 20);
answer();
"#;
        std::fs::write(tmp.path().join("wait.cjs"), wait).unwrap();
        let config = Config::load(&file).unwrap();
        let _log = log::tests::capture(&config);
        let db = Db::connect(config.db_file()).await.unwrap();
        let screen = SharedScreen::new(140, 20);
        let (keys, input) = mpsc::unbounded_channel();
        let install = assert_fs::TempDir::new().unwrap();
        let updates = update::tests::offline(install.path(), How::Updated);
        let program = updates.program.clone();
        let logged = || {
            let logged = log::tests::entries(&config);
            logged
                .iter()
                .any(|e| e["check"] == "looking for a new release")
        };
        let script = async {
            screen.shows(20, &["Updated to 0.1.0", "syncing"]).await;
            skip(BRIEFLY).await;
            screen.gone("Updated").await;
            // Offline, which only the log mentions.
            until(LIMIT, "an entry in the log", logged, |found| *found).await;
            let started = program.with_extension("1.started");
            until(LIMIT, "a report", || started.exists(), |found| *found).await;
            keys.send(Event::Key(KeyEvent::from(KeyCode::Char('q'))))
                .unwrap();
        };
        let end = screen.play_installed(input, &config, &db, Some(updates), script);
        assert_eq!(end.await, End::Quit);

        let mut updates = update::tests::offline(install.path(), How::Failed);
        updates.build = Some(b"new".to_vec());
        let content = || std::fs::read(&program).unwrap();
        screen.0.lock().unwrap().clear().unwrap();
        let (_keys, input) = mpsc::unbounded_channel();
        let script = async {
            screen.shows(20, &["syncing", "Update failed"]).await;
            skip(UNTOUCHED).await;
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert_eq!(content(), b"old", "nothing changes during a sync");
            std::fs::write(tmp.path().join("go"), "").unwrap();
        };
        let end = screen.play_installed(input, &config, &db, Some(updates), script);
        assert_eq!(end.await, End::Restart);
        assert_eq!(content(), b"new");
        let kept: Kept = load_saved(&saved_file(&config).with_extension("1.json"));
        assert_eq!(kept.notice, None, "that failure is over");
    }

    #[tokio::test]
    async fn a_report_of_the_start_is_tried_again_until_the_limit() {
        for (how, recovers) in [(How::Updated, true), (How::Failed, false)] {
            let (b, input) = Jumps::new().await;
            let _log = log::tests::capture(&b.config);
            let kept = saved_file(&b.config).with_extension("1.json");
            save(&kept, &board().keep(Saved::default(), None)).unwrap();
            let install = assert_fs::TempDir::new().unwrap();
            let updates = update::tests::offline(install.path(), how);
            let waiting = recovers.then(|| update::tests::wait_for_start(&updates));
            let report = updates.program.with_extension("1.started");
            std::fs::create_dir(&report).unwrap(); // in the way
            let failures = || {
                let logged = log::tests::entries(&b.config);
                let failed = |e: &&Value| e["check"] == "reporting the start";
                logged.iter().filter(failed).count()
            };
            let script = async {
                b.opened().await;
                skip(update::STARTED).await;
                until(LIMIT, "a failed report", failures, |n| *n == 1).await;
                if !recovers {
                    skip(update::START_LIMIT).await;
                }
                tokio::time::sleep(POLL * 2).await;
                assert_eq!(failures(), 1, "the same failure is logged once");
                assert!(kept.exists());
                std::fs::remove_dir(&report).unwrap();
                if recovers {
                    until(LIMIT, "a report", || report.is_file(), |found| *found).await;
                    until(LIMIT, "no kept state", || kept.exists(), |found| !found).await;
                    b.screen.shows(5, &["PROJ-12"]).await;
                    assert!(b.screen.found(&["Update failed"]).is_empty());
                } else {
                    tokio::time::sleep(POLL * 2).await;
                    assert!(!report.exists(), "nobody waits for it anymore");
                    assert!(kept.exists());
                }
                b.send('q');
            };
            let (config, db) = (&b.config, &b.db);
            let play = b
                .screen
                .play_installed(input, config, db, Some(updates), script);
            assert_eq!(play.await, End::Quit);
            let stays = waiting.is_none_or(|waiting| waiting.join().unwrap());
            assert!(stays, "the update would be undone");
        }
    }

    #[test]
    fn a_restored_board_looks_the_same_before_rex_answers() {
        let mut before = board();
        before.refinable = vec!["To do".to_owned()];
        before.set_agents(Ok([("A-1".to_owned(), Activity::Working)].into()));
        let pane: Pane = serde_json::from_value(json!({"session": "s", "block": "b"})).unwrap();
        before.set_refining(Ok(Refining {
            ideas: vec![(
                pane,
                Activity::Working,
                Some(Report::new(Step::Drafting, None)),
            )],
            ..Default::default()
        }));
        let kept = serde_json::to_string(&before.keep(Saved::default(), None)).unwrap();
        let mut after = board();
        after.refinable.clone_from(&before.refinable);
        let rows = std::mem::take(&mut after.rows);
        after.restore(serde_json::from_str(&kept).unwrap(), rows);
        for (width, height) in [(140, 20), (57, 30)] {
            let look = |board: &mut Board| {
                board.set_narrow(width < phone::BELOW_WIDTH);
                screen(board, width, height)
            };
            let expected = look(&mut before);
            assert!(expected.contains("Writing the issue"), "{expected}");
            assert_eq!(look(&mut after), expected);
        }
    }

    #[test]
    fn news_about_clabby_covers_nothing() {
        let mut b = board();
        b.release = Some("Clabby 2.0.0 is out".to_owned());
        for (width, height) in [(140, 20), (57, 30)] {
            b.set_narrow(width < phone::BELOW_WIDTH);
            for error in [None, Some("sync failed: no answer".to_owned())] {
                b.error.clone_from(&error);
                let screen = screen(&b, width, height);
                let state = error.as_deref().unwrap_or("cached, synced");
                for text in ["Clabby 2.0.0 is out", "A-4", state] {
                    assert!(screen.contains(text), "{text} at {width}: {screen}");
                }
                b.others.open = true;
                b.syncing = true;
                let others = self::tests::screen(&b, width, height);
                for text in ["Clabby 2.0.0 is out", error.as_deref().unwrap_or("Syncing")] {
                    assert!(others.contains(text), "{text} at {width}: {others}");
                }
                b.others.open = false;
                b.syncing = false;
            }
        }
    }

    #[tokio::test]
    async fn refining_opens_the_agent_that_the_board_shows() {
        let (mut b, input) = Jumps::new().await;
        let launch = &mut b.config.start.as_mut().unwrap().launch;
        launch.extend(["one", "two"].map(|name| (name.to_owned(), vec![name.to_owned()])));
        let script = async {
            b.opened().await;
            b.screen.shows(5, &["> PROJ-12", "agent: one"]).await;
            b.rex(json!({"blocks": [agent()]}));
            b.send('t');
            b.screen.shows(5, &["agent: two"]).await;
            b.send('n');
            let missing = "[refine.idea] has no command for 'two'";
            b.screen.shows(10, &[missing]).await;
            assert!(b.calls("run").is_empty());
            b.send('f');
            b.focused(&["block:101"]).await;
            b.screen.gone("opening").await;
            b.send('t');
            b.screen.shows(5, &["agent: one"]).await;
            b.send('n');
            b.focused(&["block:101", "block:102"]).await;
            b.screen.gone("opening").await;
            // Whichever agent it uses, the open conversation is the one to return to.
            b.send('f');
            b.jumped(&[select("client:phone", "window:1")]).await;
            b.send('q');
        };
        b.play(input, script).await;
        let runs = b.calls("run");
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(runs[0].ends_with("-- two PROJ-12"), "{runs:?}");
        assert!(runs[1].ends_with("-- one"), "{runs:?}");
    }

    /// Finds an issue outside the board, refines it, and meets it on the board.
    #[tokio::test]
    async fn an_other_issue_is_refined_onto_the_board() {
        let (mut b, input) = Jumps::new().await;
        b.config.tracker.map.items = "issues".into();
        b.config.tracker.map.others = Some("others".into());
        let file = b.tmp.path().join("issues.json");
        let issues: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let write = |issues: &Value, others: Value| {
            let data = json!({"issues": issues, "others": others});
            std::fs::write(&file, data.to_string()).unwrap();
        };
        let mut lost = json!({"key": "PROJ-99", "fields": {"summary": "Lost issue"}});
        write(&issues, json!([lost]));
        let script = async {
            b.opened().await;
            b.screen.shows(20, &["Other issues (1)", "> PROJ-12"]).await;
            b.send('o');
            b.screen.shows(5, &["Lost issue", "Esc back"]).await;
            b.send('f');
            b.focused(&["block:102"]).await;
            let label = "Refine PROJ-99";
            let pane = |step: &str, state: &str| {
                json!({"block_id": "block:102", "window_id": "window:1",
                    "label": format!("{label}{step}"), "records": [{"state": state}]})
            };
            b.rex(json!({"blocks": [agent(), pane("", "blocked")]}));
            b.screen
                .shows(20, &["! Other issues (1)", "Go to refining"])
                .await;

            // A failed sync keeps the list, and says that it may be old.
            std::fs::write(&file, "broken").unwrap();
            b.send('r');
            let stale = ["Other issues (1, out of date)", "sync failed", "Lost issue"];
            b.screen.shows(20, &stale).await;

            lost["fields"]["status"] = json!({"name": "Refined"});
            let mut all = issues.clone();
            all.as_array_mut().unwrap().push(lost);
            write(&all, json!([]));
            b.send('r');
            let none = ["Other issues (0)", "Every open issue is on the board."];
            b.screen.shows(20, &none).await;
            b.keys
                .send(Event::Key(KeyEvent::from(KeyCode::Esc)))
                .unwrap();
            b.screen.shows(5, &["Refined (1)", "> PROJ-12"]).await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("run").len(), 1);
    }

    #[tokio::test]
    async fn an_agent_that_takes_a_turn_to_ask_for_the_idea_still_waits_for_it() {
        let (mut b, input) = Jumps::new().await;
        let launch = &mut b.config.start.as_mut().unwrap().launch;
        launch.extend(["one", "two"].map(|name| (name.to_owned(), vec![name.to_owned()])));
        b.config.refine.as_mut().unwrap().idea.clone_from(launch);
        let mut sent = Vec::new();
        let shows_up_as = async |state: &str| {
            let mut pane = idea(state);
            pane["block_id"] = json!("block:102");
            b.rex(json!({"blocks": [agent(), refining(), pane]}));
            // The second look starts after the first one has ended.
            let looks = || {
                b.calls("block call -s session:1 -b block:102 program_status")
                    .len()
            };
            let before = looks();
            until(LIMIT, "two looks", looks, |n| *n >= before + 2).await;
        };
        let script = async {
            b.opened().await;
            b.send('n');
            b.focused(&["block:102"]).await;
            b.screen.gone("opening").await;
            // Switching agents affects only new sessions. Keep the waiting conversation.
            b.send('t');
            b.screen.shows(5, &["agent: two"]).await;
            for state in ["working", "done"] {
                shows_up_as(state).await;
                b.send('n');
                sent.push(select("client:phone", "window:4"));
                b.jumped(&sent).await;
                b.screen.gone("opening").await;
            }
            assert_eq!(b.calls("run").len(), 1, "no other pane opens");
            // The operator described the idea, so the next one gets its own pane.
            for state in ["working", "done"] {
                shows_up_as(state).await;
            }
            b.send('n');
            until(LIMIT, "a second pane", || b.calls("run").len(), |n| *n == 2).await;
            let runs = b.calls("run");
            assert!(runs[0].ends_with("-- one"), "{runs:?}");
            assert!(runs[1].ends_with("-- two"), "{runs:?}");
            b.screen.gone("opening").await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), sent);
    }

    #[tokio::test]
    async fn a_phone_goes_to_a_new_pane_and_leaves_one_that_got_its_idea() {
        let (b, input) = Jumps::new().await;
        let sent = [select("client:phone", "window:1")];
        let script = async {
            b.narrow().await;
            b.rex(json!({"blocks": [agent(), idea("working")]}));
            b.send('n');
            b.jumped(&sent).await;
            assert_eq!(b.calls("run").len(), 1);
            b.screen.gone("opening").await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), sent);
    }

    #[tokio::test]
    async fn a_phone_goes_to_a_waiting_pane_instead_of_opening_another() {
        let (b, input) = Jumps::new().await;
        let sent = [select("client:phone", "window:5")];
        let script = async {
            b.narrow().await;
            let mut waiting = idea("idle");
            waiting["block_id"] = json!("block:10");
            waiting["window_id"] = json!("window:5");
            b.rex(json!({"blocks": [agent(), idea("working"), waiting]}));
            b.send('n');
            b.jumped(&sent).await;
            b.screen.gone("opening").await;
            b.send('q');
        };
        b.play(input, script).await;
        assert!(b.calls("run").is_empty());
        assert_eq!(b.calls("-C"), sent);
    }

    #[tokio::test]
    async fn a_new_pane_that_a_phone_cannot_show_is_reported_as_open() {
        let (b, input) = Jumps::new().await;
        let script = async {
            b.narrow().await;
            let refuse = "Error: Turn on Remote Control in its Settings.";
            b.rex(json!({"blocks": [agent(), idea("done")], "refuse": refuse}));
            b.send('n');
            b.screen.shows(10, &["opened, but not shown:"]).await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), [select("client:phone", "window:1")]);
    }

    #[tokio::test]
    async fn reports_reach_the_board_from_every_kind_of_pane() {
        let (b, input) = Jumps::new().await;
        let pane = |mut pane: Value, label: &str, state: &str| {
            pane["label"] = json!(label);
            pane["records"] = json!([{"state": state}]);
            pane
        };
        let sent = [select("client:phone", "window:4")];
        let script = async {
            b.opened().await;
            b.rex(json!({"blocks": [
                pane(agent(), "PROJ-31 #1 (Fixing failed checks)", "working"),
                pane(refining(), "Refine PROJ-12 (Writing the issue)", "working"),
                pane(idea(""), "Refine a new idea (Needs your answer)", "done"),
            ]}));
            let all = [
                "1 need attention",
                "Fixing failed checks",
                "Writing the issue",
                "! New idea",
                "Needs your answer",
            ];
            b.screen.shows(20, &all).await;
            b.send('a');
            b.screen.shows(5, &["> ! New idea"]).await;
            b.send('g');
            b.jumped(&sent).await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(b.calls("-C"), sent);
        assert!(b.calls("block rename").is_empty() && b.calls("block close").is_empty());
    }

    #[tokio::test]
    async fn only_a_pane_that_reported_completion_and_ended_its_turn_is_closed() {
        let (b, input) = Jumps::new().await;
        let complete = "Refine a new idea (complete, closes by itself)";
        let panes = |state: &str| {
            let stay = [
                (complete, "working"),
                (complete, "blocked"),
                // Never reported, or a new message withdrew the report.
                ("Refine a new idea", "done"),
                // Not opened by Clabby.
                ("Mine (complete, closes by itself)", "done"),
            ];
            let all = [(complete, state)].into_iter().chain(stay);
            let panes = all.enumerate().map(|(n, (label, state))| {
                let mut pane = idea(state);
                pane["block_id"] = json!(format!("block:{}", n + 10));
                pane["label"] = json!(label);
                pane
            });
            let all: Vec<_> = [agent(), refining()].into_iter().chain(panes).collect();
            json!({ "blocks": all })
        };
        b.rex(panes("working"));
        let script = async {
            b.opened().await;
            // The second look starts after the first one has ended.
            let looks = || {
                b.calls("block call -s session:1 -b block:10 program_status")
                    .len()
            };
            until(LIMIT, "two looks", looks, |n| *n >= 2).await;
            assert!(b.calls("block close").is_empty());

            let issues = b.tmp.path().join("issues.json");
            let text = std::fs::read_to_string(&issues).unwrap();
            std::fs::write(&issues, text.replace("PROJ-12", "PROJ-99")).unwrap();
            b.rex(panes("done"));
            // The issue saved in that pane shows without waiting for the next regular sync.
            b.screen.shows(8, &["PROJ-99"]).await;
            b.send('q');
        };
        b.play(input, script).await;
        assert_eq!(
            b.calls("block close"),
            ["block close -s session:1 block:10"]
        );
        assert!(b.calls("focus").is_empty() && b.calls("-C").is_empty());
    }

    /// The real loop: a sync looks for approved work and tries to start it.
    #[tokio::test]
    async fn an_open_board_starts_the_next_issue_only_when_no_other_is_under_way() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let file = tmp.path().join("clabby.toml");
        let mut text = std::fs::read_to_string(&file).unwrap();
        // Refused by every check, so no test can launch an agent.
        text.push_str(
            r#"
[start]
from = "none"
claim = "none"
check = "node -e process.exit(1)"
next = "node next.mjs"
next_report = true
base = "main"
branch = "{{ key }}"
agent = "one"
launch = { one = ["one"] }
"#,
        );
        std::fs::write(&file, &text).unwrap();
        let next = |script: &str| std::fs::write(tmp.path().join("next.mjs"), script).unwrap();
        next(
            r##"console.log(JSON.stringify({waiting:{"PROJ-12":{summary:"Waiting for dependencies",detail:"#390"}}}))"##,
        );
        let config = Config::load(&file).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();

        let screen = SharedScreen::new(140, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let script = async {
            screen.shows(30, &["Waiting for dependencies"]).await;
            next(r#"console.log(JSON.stringify({key:"PROJ-12",waiting:{}}))"#);
            skip(IN_USE).await;
            tx.send(Event::FocusGained).unwrap();
            screen.shows(30, &["PROJ-12 was not started"]).await;
            screen.gone("Waiting for dependencies").await;
            next("console.error('no network'); process.exit(1)");
            let key = |c| tx.send(Event::Key(KeyEvent::from(KeyCode::Char(c))));
            // Coming back to the board looks again, though nothing changed.
            skip(IN_USE).await;
            tx.send(Event::FocusGained).unwrap();
            let failed = ["could not look for an issue to start", "no network"];
            screen.shows(30, &failed).await;
            key('q').unwrap();
        };
        screen.play(rx, &config, &db, script).await;

        let reporting = config;
        let text = text.replace("next_report = true", "");
        std::fs::write(&file, &text).unwrap();
        let config = Config::load(&file).unwrap();
        let none = BTreeMap::new();
        let requeued = HashMap::new();
        next("");
        assert_eq!(
            workspace::next(&config, &db, &none, &requeued)
                .await
                .unwrap()
                .key,
            None
        );
        next("console.log('../evil')");
        assert!(workspace::next(&config, &db, &none, &requeued)
            .await
            .is_err());
        next("console.log('PROJ-12')");
        let found = Some("PROJ-12".to_owned());
        assert_eq!(
            workspace::next(&config, &db, &none, &requeued)
                .await
                .unwrap()
                .key,
            found
        );
        db.insert_run("PROJ-31", "one", "b", "w").await.unwrap();
        next(
            r#"console.log(JSON.stringify({key:"PROJ-12",waiting:{"PROJ-44":{summary:"Full",detail:"PROJ-31"}}}))"#,
        );
        let full = workspace::next(&reporting, &db, &none, &requeued)
            .await
            .unwrap();
        assert_eq!(full.key, None);
        assert_eq!(full.waiting["PROJ-44"].detail, "PROJ-31");
        next("console.log('PROJ-12')");
        assert_eq!(
            workspace::next(&config, &db, &none, &requeued)
                .await
                .unwrap()
                .key,
            None
        );
        let delivered = [("PROJ-31".to_owned(), "pane is open".to_owned())].into();
        let after = workspace::next(&config, &db, &delivered, &requeued)
            .await
            .unwrap()
            .key;
        assert_eq!(after, found);

        // With a higher limit the command decides, knowing the work under way.
        let two = text.replace(
            r#"next = "node next.mjs""#,
            r#"max_parallel = 2
next = "node next.mjs{% for r in running %} {{ r.key }} {{ r.branch }} {{ r.worktree_path }}{% endfor %}""#,
        );
        std::fs::write(&file, two).unwrap();
        let config = Config::load(&file).unwrap();
        next("if (process.argv.slice(2).join() === 'PROJ-31,b,w') console.log('PROJ-12')");
        assert_eq!(
            workspace::next(&config, &db, &none, &requeued)
                .await
                .unwrap()
                .key,
            found
        );
        db.insert_run("PROJ-44", "one", "b2", "w2").await.unwrap();
        next("console.log('PROJ-12')");
        assert_eq!(
            workspace::next(&config, &db, &none, &requeued)
                .await
                .unwrap()
                .key,
            None
        );
    }

    #[test]
    fn capacity_has_its_own_line_below_the_blocker() {
        for width in [57, 116, 160] {
            let mut b = board();
            b.set_narrow(width == 57);
            b.waiting.insert(
                "A-1".into(),
                Wait {
                    summary: "Waiting for dependencies".into(),
                    detail: "PROJ-31 (In Review)\nFull capacity · PROJ-58".into(),
                },
            );
            let check = |view: String| {
                let mut lines = view
                    .lines()
                    .skip_while(|line| !line.contains("PROJ-31 (In Review)"));
                assert!(
                    lines.next().is_some_and(|line| !line.contains("Full")),
                    "{view}"
                );
                assert!(
                    lines
                        .next()
                        .is_some_and(|line| line.contains("Full capacity · PROJ-58")),
                    "{view}"
                );
            };
            check(screen(&b, width, 30));
            if width >= 80 {
                press(&mut b, KeyCode::Enter);
                check(screen(&b, width, 30));
            }
        }
    }

    #[test]
    fn many_blockers_leave_the_selected_card_visible() {
        let mut b = board();
        b.waiting.insert(
            "A-1".into(),
            Wait {
                summary: "Waiting for dependencies".into(),
                detail: "https://github.com/example/project/issues/1234 ".repeat(20),
            },
        );
        let preview = screen(&b, 116, 24);
        assert!(
            preview.contains("A-1") && preview.contains("Enter for more"),
            "{preview}"
        );
        press(&mut b, KeyCode::Enter);
        assert!(screen(&b, 116, 24).contains("example/project/issues/1234"));
    }

    #[test]
    fn selecting_a_waiting_issue_reveals_why_on_phone_and_desktop() {
        for width in [57, 160] {
            for (summary, detail) in [
                (
                    "Waiting for #390 · overlapping files",
                    "crates/cli/src/board.rs",
                ),
                ("Waiting for dependencies", "#390 (open), #392 (open)"),
                ("Waiting · full capacity", "Running: #390, #392"),
            ] {
                let mut b = Board::new("Demo", vec!["ready".into()]);
                b.set_narrow(width == 57);
                b.set_rows(vec![row("GH-394", "ready"), row("GH-395", "ready")]);
                b.waiting.insert(
                    "GH-395".into(),
                    Wait {
                        summary: summary.into(),
                        detail: detail.into(),
                    },
                );
                let before = screen(&b, width, 30);
                assert!(before.contains(summary), "{before}");
                assert!(!before.contains(detail));
                press(&mut b, KeyCode::Down);
                let selected = screen(&b, width, 30);
                assert!(selected.contains(detail), "{selected}");
                if width == 160 {
                    press(&mut b, KeyCode::Enter);
                    assert!(screen(&b, width, 30).contains(detail));
                    let details = screen(&b, width, 30);
                    assert!(details.contains(&format!("Reason:   {summary}")));
                    assert!(details.contains(&format!("          {detail}")));
                }
                // Another pane can start the issue before the next selection poll.
                b.set_agents(Ok([("GH-395".into(), Activity::Working)].into()));
                let active = screen(&b, width, 30);
                assert!(
                    !active.contains(summary) && !active.contains(detail),
                    "{active}"
                );
                if width == 160 {
                    press(&mut b, KeyCode::Esc);
                    assert!(!screen(&b, width, 30).contains(summary));
                }
            }
        }
    }

    /// The real loop: a launch that fails can be tried again, and says so.
    #[tokio::test]
    async fn a_failed_launch_is_disconnected_and_can_be_reopened() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        std::env::set_var("REX_BLOCK", "block:board");
        let rex = |state: Value| {
            set_rex(&tmp, &state);
        };
        rex(json!({"blocks": [], "fail": "before-run"}));
        let file = tmp.path().join("clabby.toml");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str(
            r#"
[start]
from = "To Do"
claim = "In Progress"
check = "exit 0"
base = "HEAD"
branch = "{{ key }}"
agent = "one"
launch = { one = ["one"] }
"#,
        );
        std::fs::write(&file, text).unwrap();
        let config = Config::load(&file).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        refresh(&config, &db).await.unwrap();
        let mut run = db.insert_run("PROJ-12", "one", "b", "gone").await.unwrap();

        // The claim failed, so there is no agent yet.
        let activity = async || workspace::activities(&config, &db).await.unwrap();
        assert!(activity().await.is_empty());
        let intent = json!({"session": "session:1", "block": null}).to_string();
        start::launching(&db, &mut run, intent).await.unwrap();
        let only = |activity| HashMap::from([("PROJ-12".to_owned(), activity)]);
        let lock = start::lock(&config).unwrap();
        assert_eq!(activity().await, only(Activity::Unchecked), "under way");
        drop(lock);
        assert_eq!(activity().await, only(Activity::Disconnected));
        // It opened after all, but was not recorded.
        let label = run.label();
        for label in [Report::new(Step::Building, None).label(&label), label] {
            rex(json!({"blocks": [{"block_id": "block:1", "label": label}]}));
            assert_eq!(activity().await, only(Activity::Unchecked));
        }
        rex(json!({"blocks": []}));

        // The agent's state comes with the failure.
        let failed = start_job(&config, &db, "PROJ-12".to_owned(), None, None).await;
        let Done::Start(message, _, agents) = failed else {
            panic!("not a start");
        };
        assert!(
            message.starts_with("PROJ-12 was not reopened: "),
            "{message}"
        );
        assert_eq!(agents.unwrap(), only(Activity::Disconnected));

        let screen = SharedScreen::new(200, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let send = |c| {
            tx.send(Event::Key(KeyEvent::from(KeyCode::Char(c))))
                .unwrap();
        };
        let script = async {
            let failed = ["> ! PROJ-12", "agent disconnected"];
            screen.shows(20, &failed).await;
            screen.gone("syncing").await;
            send('s');
            screen
                .shows(
                    20,
                    &["PROJ-12 was not reopened: its folder is missing; `clabby release PROJ-12`"],
                )
                .await;
            send('q');
        };
        screen.play(rx, &config, &db, script).await;
    }

    /// The real loop: what the board showed for a moment can still be explained later.
    #[tokio::test]
    async fn failures_on_the_board_are_logged_once_until_they_recover() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        std::fs::write(tmp.path().join("rex.json"), r#"{"blocks":[],"fail":"all"}"#).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let mut run = db.insert_run("PROJ-12", "one", "b", "wt-12").await.unwrap();
        run.state = RunState::Active;
        run.terminal = Some(json!({"session": "session:1", "block": "block:1"}).to_string());
        db.update_run(&run).await.unwrap();
        let _log = log::tests::capture(&config);
        let logged = |check: &str| {
            let mut entries = log::tests::entries(&config);
            entries.retain(|e| e["check"] == check);
            entries
        };

        let tracker = tmp.path().join("tracker.mjs");
        let works = std::fs::read(&tracker).unwrap();
        let broken = "console.error('denied\\nlogin expired'); process.exit(1)";
        std::fs::write(&tracker, broken).unwrap();
        let screen = SharedScreen::new(140, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let send = |c| {
            tx.send(Event::Key(KeyEvent::from(KeyCode::Char(c))))
                .unwrap();
        };
        let calls = || {
            let calls = std::fs::read_to_string(tmp.path().join("rex-calls.log"));
            calls.unwrap_or_default().lines().count()
        };
        let sync = async |shows: &str| {
            send('r');
            screen.shows(20, &["syncing"]).await;
            screen.shows(20, &[shows]).await;
        };
        let script = async {
            screen.shows(20, &["sync failed"]).await;
            sync("sync failed").await;
            assert_eq!(logged("sync").len(), 1);
            std::fs::write(&tracker, works).unwrap();
            sync("3 issue(s)").await;
            std::fs::write(&tracker, broken).unwrap();
            sync("sync failed").await;
            until(LIMIT, "3 calls to Rex", calls, |n| *n >= 3).await;
            send('q');
        };
        screen.play(rx, &config, &db, script).await;

        let syncs = logged("sync");
        assert_eq!(syncs.len(), 2, "{syncs:?}");
        let cause = syncs[0]["causes"][0].as_str().unwrap();
        assert!(cause.contains("denied\nlogin expired"), "{cause}");
        let agents = logged("agent check");
        // A slow fake Rex can also time out, which is another failure.
        assert!(!agents.is_empty());
        assert_eq!(agents[0]["issue"], "PROJ-12");
        assert_eq!(agents[0]["worktree"], "wt-12");
    }

    #[tokio::test]
    async fn a_pane_that_is_not_there_is_no_failure_but_a_broken_rex_is() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        let rex_is = |state: Value| {
            std::fs::write(tmp.path().join("rex.json"), state.to_string()).unwrap();
        };
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let _log = log::tests::capture(&config);
        let go = async || {
            let work = async {
                let pane = workspace::agent_pane(&db, "PROJ-12").await?;
                rex::show(&pane, "client:phone").await.context("cannot go")
            };
            let result = workspace::logged(&db, "focus", Some("PROJ-12"), work).await;
            format!("{:#}", result.unwrap_err())
        };
        let measured = async || {
            let pane = json!({"session": "session:1", "block": "block:1"});
            let size = measure(serde_json::from_value(pane).unwrap()).await;
            log::outcome("measuring the pane", None, None, &size);
            size
        };

        rex_is(json!({"blocks": []}));
        assert!(go().await.contains("not been started"));
        let mut run = db.insert_run("PROJ-12", "one", "b", "wt").await.unwrap();
        assert!(go().await.contains("no agent pane yet"));
        run.terminal = Some(json!({"session": "session:1", "block": null}).to_string());
        db.update_run(&run).await.unwrap();
        assert!(go().await.contains("no agent pane yet"), "still launching");
        run.terminal = Some(json!({"session": "session:1", "block": "block:1"}).to_string());
        db.update_run(&run).await.unwrap();
        assert!(go().await.contains("no longer open"));
        assert!(measured().await.is_err());
        rex_is(
            json!({"blocks": [{"block_id": "block:1", "window_id": "window:1"}], "clients": []}),
        );
        assert!(go().await.contains("not connected"));
        let released = workspace::release(&config, &db, "PROJ-12").await;
        log::outcome("release", None, None, &released);
        assert!(format!("{:#}", released.unwrap_err()).contains(workspace::PANE_OPEN));
        let logged = log::tests::entries(&config);
        assert!(logged.is_empty(), "{logged:?}");

        rex_is(json!({"blocks": [{"block_id": "block:1"}]}));
        assert_eq!(measured().await.unwrap(), (20, 36));

        // An outage is news again once Rex has answered, whatever it said.
        for entries in [2, 4] {
            rex_is(json!({"blocks": [], "fail": "all"}));
            go().await;
            assert!(measured().await.is_err());
            assert_eq!(log::tests::entries(&config).len(), entries);
            rex_is(json!({"blocks": []}));
            go().await;
            assert!(measured().await.is_err());
        }
    }

    /// The real loop with a review command that fails, prints nonsense and hangs.
    #[tokio::test]
    async fn pr_progress_refreshes_in_rounds_that_never_overlap_or_block_input() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let file = tmp.path().join("clabby.toml");
        let mut text = std::fs::read_to_string(&file).unwrap();
        text.push_str(
            r#"
[start]
from = "To Do"
claim = "In Progress"
check = "exit 0"
base = "HEAD"
branch = "work/{{ key }}"
agent = "one"
review = "node review.mjs{% for run in runs %} {{ run.key }} {{ run.branch }}{% endfor %}"
[start.launch]
one = ["one"]
"#,
        );
        std::fs::write(&file, text).unwrap();
        // Each call is logged, then prints the current answer for every issue.
        let script = r#"
import { appendFileSync, readFileSync } from "node:fs";
const args = process.argv.slice(2);
appendFileSync("calls.log", `${args.join(" ")}\n`);
const answers = args.filter((_, i) => i % 2 === 0).map((key) => [key, readFileSync(`${key}.txt`, "utf8")]);
if (answers.some(([, answer]) => answer === "hang")) setTimeout(() => {}, 60_000);
else {
  const round = readFileSync("calls.log", "utf8").split("\n").length - 1;
  const found = answers.filter(([, answer]) => answer).map(([key, answer]) => `"${key}": ${answer}`);
  process.stdout.write(`{${found.join()}}`.replace("ROUND", round));
}
"#;
        std::fs::write(tmp.path().join("review.mjs"), script).unwrap();
        let answer = |key: &str, text: &str| {
            std::fs::write(tmp.path().join(format!("{key}.txt")), text).unwrap();
        };
        let calls = || count(&tmp, "calls.log");

        let config = Config::load(&file).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        refresh(&config, &db).await.unwrap();
        for key in ["PROJ-12", "PROJ-31", "PROJ-44"] {
            let branch = format!("work/{key}");
            db.insert_run(key, "one", &branch, key).await.unwrap();
        }
        answer(
            "PROJ-12",
            r##"{"text": "#1 has conflicts", "attention": true}"##,
        );
        answer(
            "PROJ-31",
            r##"{"text": "#2 round ROUND", "attention": false}"##,
        );
        answer("PROJ-44", "");

        let screen = SharedScreen::new(140, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let send = |c: char| {
            let key = KeyEvent::from(KeyCode::Char(c));
            tx.send(Event::Key(key)).unwrap();
        };
        let script = async {
            let first = ["1 need attention", "! PROJ-12", "#1 has conflicts"];
            screen.shows(20, &first).await;
            // It must be over before the clock jumps, or the jump would exceed its limit.
            screen.shows(20, &["#2 round 1"]).await;
            let shown = screen.text();
            assert!(!shown.contains("PR state unknown"), "{shown}");
            let log = std::fs::read_to_string(tmp.path().join("calls.log")).unwrap();
            let all = "PROJ-12 work/PROJ-12 PROJ-31 work/PROJ-31 PROJ-44 work/PROJ-44";
            assert_eq!(log.trim(), all, "one call for all of them");

            // Only the issue that can't be read is unknown.
            answer("PROJ-31", r#"{"error": "no access"}"#);
            skip(REVIEW).await;
            screen
                .shows(20, &["#1 has conflicts", "PR state unknown"])
                .await;
            assert_eq!(calls(), 2);

            // The third round comes from the clock alone.
            answer("PROJ-12", r#"{"text": " ", "attention": true}"#);
            answer("PROJ-31", r#"{"text": 3}"#);
            skip(REVIEW).await;
            screen.shows(20, &["0 need attention"]).await;
            let shown = screen.text();
            assert_eq!(shown.matches("PR state unknown").count(), 2, "{shown}");
            assert_eq!(calls(), 3);

            // While a round hangs, keys work and another sync starts no second round.
            answer("PROJ-12", r##"{"text": "#1 merged", "attention": false}"##);
            answer("PROJ-31", "hang");
            skip(REVIEW).await;
            until(LIMIT, "a fourth round", calls, |n| *n >= 4).await;
            send('t');
            send('r');
            screen.shows(5, &["syncing"]).await;
            screen.gone("syncing").await;
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert_eq!(calls(), 4);

            // The limit ends the round, and the one `r` asked for follows.
            answer("PROJ-31", "");
            skip(Duration::from_secs(30)).await;
            screen.shows(20, &["#1 merged"]).await;
            assert_eq!(calls(), 5);
            assert!(!screen.text().contains("unknown"));
            send('q');
        };
        screen.play(rx, &config, &db, script).await;
    }

    /// Counts the lines of a file in the project, one per call of a command.
    fn count(tmp: &assert_fs::TempDir, file: &str) -> usize {
        let log = std::fs::read_to_string(tmp.path().join(file));
        log.unwrap_or_default().lines().count()
    }

    async fn skip(time: Duration) {
        tokio::time::pause();
        tokio::time::advance(time).await;
        tokio::time::resume();
    }

    /// The real loop: issues and pull requests are checked as often as the situation asks.
    #[tokio::test]
    async fn the_board_checks_fast_only_while_it_is_used_or_an_agent_works() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        let rex = |state: &str| {
            let pane = json!({"block_id": "block:1", "window_id": "window:1",
                "records": [{"state": state}]});
            set_rex(&tmp, &json!({"blocks": [pane]}));
        };
        rex("idle");
        let script = |name: &str, end: &str| {
            let log = "require('fs').appendFileSync";
            let text =
                format!("{log}('{name}.log', 'x\\n'); {log}('order.log', '{name}\\n'); {end}");
            std::fs::write(tmp.path().join(format!("{name}.cjs")), text).unwrap();
        };
        let list = "console.log(require('fs').readFileSync('issues.json', 'utf8'))";
        script("issues", list);
        script("pulls", "console.log('{}')");
        script("look", "");
        let file = tmp.path().join("clabby.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text.replace("node tracker.mjs issues.json fetch", "node issues.cjs");
        let start = r#"
[start]
from = "none"
claim = "none"
check = "node -e process.exit(1)"
next = "node look.cjs"
max_parallel = 9
review = "node pulls.cjs"
base = "main"
branch = "{{ key }}"
agent = "one"
launch = { one = ["one"] }
"#;
        std::fs::write(&file, text + start).unwrap();
        let config = Config::load(&file).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        // A worktree that is not delivered, so its run stays open.
        let commit =
            "git init -q && git -c user.name=t -c user.email=t commit -q --allow-empty -m t";
        let git = clabby_core::runner::run_capture(commit, Some(tmp.path())).await;
        assert!(git.unwrap().success());
        let path = tmp.path().to_string_lossy();
        let mut run = db.insert_run("PROJ-12", "one", "b", &path).await.unwrap();
        run.state = RunState::Active;
        run.terminal = Some(json!({"session": "session:1", "block": "block:1"}).to_string());
        db.update_run(&run).await.unwrap();

        let screen = SharedScreen::new(140, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let key = |code| tx.send(Event::Key(KeyEvent::from(code))).unwrap();
        // Issues, pull requests and looks for an issue to start, since the board opened.
        let checks = async |wanted: [usize; 3], when: &str| {
            let now = || ["issues.log", "pulls.log", "look.log"].map(|file| count(&tmp, file));
            let expected = format!("{wanted:?} checks ({when})");
            until(LIMIT, &expected, now, |now| *now == wanted).await;
            // Long enough for the commands to end, and for one too many to begin.
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert_eq!(now(), wanted, "{when}");
        };
        let secs = Duration::from_secs;
        let script = async {
            screen.shows(20, &["agent idle"]).await;
            checks([1, 1, 1], "opened").await;
            skip(FAST).await;
            checks([2, 2, 1], "in use, and nothing changed").await;
            assert!(!screen.text().contains("syncing"));

            skip(IN_USE).await;
            checks([2, 3, 1], "no longer in use").await;
            skip(secs(30)).await;
            checks([2, 3, 1], "not in use").await;
            skip(secs(30)).await;
            checks([2, 4, 1], "a minute").await;
            skip(secs(120)).await;
            checks([3, 5, 2], "five minutes").await;

            tx.send(Event::FocusLost).unwrap();
            tx.send(Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column: 1,
                row: 1,
                modifiers: KeyModifiers::NONE,
            }))
            .unwrap();
            checks([3, 5, 2], "no input").await;
            tx.send(Event::FocusGained).unwrap();
            checks([4, 6, 3], "focus").await;
            skip(FAST).await;
            checks([5, 7, 3], "in use after focus").await;
            tx.send(Event::FocusGained).unwrap();
            checks([6, 8, 3], "focus while in use").await;

            // Without focus events, the first key does the same, but not the second.
            skip(IN_USE).await;
            checks([6, 9, 3], "not in use again").await;
            key(KeyCode::Down);
            key(KeyCode::Down);
            checks([7, 10, 4], "first key").await;

            // The next sync is due before this one ends, and still lets the look go first.
            let issues = tmp.path().join("issues.json");
            let text = std::fs::read_to_string(&issues).unwrap();
            std::fs::write(&issues, text.replace("In Review", "Later")).unwrap();
            script("issues", &format!("setTimeout(() => {list}, 1500)"));
            skip(FAST).await;
            let syncs = || count(&tmp, "issues.log");
            until(LIMIT, "an eighth sync", syncs, |n| *n >= 8).await;
            script("issues", list);
            skip(FAST).await;
            checks([9, 12, 5], "an issue changed").await;
            let order = std::fs::read_to_string(tmp.path().join("order.log")).unwrap();
            let order: Vec<_> = order.lines().filter(|name| *name != "pulls").collect();
            assert!(order.ends_with(&["issues", "look", "issues"]), "{order:?}");

            rex("working");
            skip(IN_USE).await;
            screen.shows(20, &["agent working"]).await;
            checks([9, 13, 5], "an agent works").await;
            skip(FAST).await;
            checks([9, 14, 5], "only pull requests are fast").await;

            // Failures wait for a minute, unless the operator asks.
            script("issues", "process.exit(1)");
            script("pulls", "process.exit(1)");
            key(KeyCode::Char('r'));
            screen.shows(20, &["sync failed"]).await;
            checks([10, 15, 5], "failed").await;
            tx.send(Event::FocusGained).unwrap();
            skip(secs(40)).await;
            checks([10, 15, 5], "too soon").await;
            key(KeyCode::Char('r'));
            checks([11, 16, 5], "asked").await;
            script("issues", list);
            skip(secs(60)).await;
            checks([12, 17, 6], "a minute after the failure").await;
            key(KeyCode::Char('q'));
        };
        screen.play(rx, &config, &db, script).await;
    }

    /// The real loop: a start needs no second press because a refresh was under way.
    #[tokio::test]
    async fn a_start_during_a_refresh_waits_for_it_and_runs_once() {
        let _rex = REX.lock().await;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let fake = tmp.path().join("fake-rex.mjs");
        std::env::set_var("CLABBY_REX", format!("node {}", fake.display()));
        std::env::set_var("REX_BLOCK", "block:board");
        std::fs::write(tmp.path().join("rex.json"), r#"{"blocks":[]}"#).unwrap();
        // The tracker answers only once the file `go` exists.
        let wait = r#"
const fs = require("fs");
fs.appendFileSync("fetch.log", "x\n");
const answer = () => fs.existsSync("go") ? console.log(fs.readFileSync("issues.json", "utf8")) : setTimeout(answer, 20);
answer();
"#;
        std::fs::write(tmp.path().join("fetch.cjs"), wait).unwrap();
        let refuse =
            "require('fs').appendFileSync('check.log', process.argv[2] + '\\n'); process.exit(1)";
        std::fs::write(tmp.path().join("check.cjs"), refuse).unwrap();
        let file = tmp.path().join("clabby.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        let text = text.replace("node tracker.mjs issues.json fetch", "node fetch.cjs");
        let start = r#"
[start]
from = "In Progress"
claim = "Claimed"
check = "node check.cjs {{ key }}"
base = "HEAD"
branch = "{{ key }}"
agent = "one"
launch = { one = ["one"] }
"#;
        std::fs::write(&file, text + start).unwrap();
        let config = Config::load(&file).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let go = tmp.path().join("go");
        std::fs::write(&go, "").unwrap();
        refresh(&config, &db).await.unwrap();
        std::fs::remove_file(&go).unwrap();

        let screen = SharedScreen::new(140, 24);
        let (tx, rx) = mpsc::unbounded_channel();
        let key = |code| tx.send(Event::Key(KeyEvent::from(code))).unwrap();
        let script = async {
            let fetches = || count(&tmp, "fetch.log");
            until(LIMIT, "a second fetch", fetches, |n| *n >= 2).await;
            screen.shows(20, &["> PROJ-12"]).await;
            key(KeyCode::Char('s'));
            key(KeyCode::Char('s'));
            screen.shows(5, &["starting PROJ-12…"]).await;
            key(KeyCode::Right);
            key(KeyCode::Char('s'));
            screen.shows(5, &["busy with PROJ-12"]).await;
            assert_eq!(count(&tmp, "check.log"), 0, "it waits");
            std::fs::write(&go, "").unwrap();
            screen.shows(20, &["PROJ-12 was not started"]).await;
            tokio::time::sleep(Duration::from_millis(700)).await;
            let checked = std::fs::read_to_string(tmp.path().join("check.log")).unwrap();
            assert_eq!(checked, "PROJ-12\n");
            key(KeyCode::Char('q'));
        };
        screen.play(rx, &config, &db, script).await;
    }

    #[tokio::test]
    async fn background_sync_fills_an_empty_board() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let file = saved_file(&config);
        let screen = SharedScreen::new(140, 20);
        // The first selection is saved once the sync delivers rows; then quit.
        let quit_after_sync = async {
            let selected = || load_saved::<Saved>(&file).selected;
            until(LIMIT, "a saved selection", selected, Option::is_some).await;
            tx.send(Event::Key(KeyEvent::from(KeyCode::Char('q'))))
                .unwrap();
        };
        screen.play(rx, &config, &db, quit_after_sync).await;
        assert!(screen.text().contains("PROJ-12"));
    }
}
