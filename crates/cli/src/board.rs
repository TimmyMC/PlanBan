//! `clabby board` — the overview as a keyboard-driven terminal board.
//!
//! Presentation (§7): core supplies the rows, this module lays them out, and
//! `workspace` carries out starts and releases.
//! [`event_loop`] is generic over the backend and input source so tests drive the
//! real loop headlessly (§8).

use std::future::Future;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::pin::Pin;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Local, Utc};
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::events::EventBus;
use clabby_core::model::SessionStatus;
use clabby_core::overview::{self, OverviewRow};
use clabby_core::sync;
use ratatui::backend::Backend;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Text};
use ratatui::widgets::{Block, HighlightSpacing, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::{Frame, Terminal};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::render::{git_cell, session_cell};
use crate::rex::{self, Pane};
use crate::workspace;

const COLUMN_WIDTH: u16 = 28;

/// Fail early, before touching the project, when there is no terminal to draw on.
pub fn require_terminal() -> Result<()> {
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        return Ok(());
    }
    bail!("`clabby board` needs an interactive terminal; use `clabby status` instead")
}

pub async fn run(config: &Config, db: &Db) -> Result<()> {
    let mut terminal = ratatui::try_init()?;
    let (tx, input) = mpsc::unbounded_channel();
    // Blocks in `read` until the process exits; the board is the last thing it runs.
    std::thread::spawn(move || {
        while let Ok(event) = event::read() {
            if tx.send(event).is_err() {
                break;
            }
        }
    });
    let result = event_loop(&mut terminal, input, config, db).await;
    ratatui::restore();
    result
}

async fn event_loop<B>(
    terminal: &mut Terminal<B>,
    mut input: mpsc::UnboundedReceiver<Event>,
    config: &Config,
    db: &Db,
) -> Result<()>
where
    B: Backend,
    B::Error: Send + Sync + 'static,
{
    let file = saved_file(config);
    let mut saved = Saved {
        // Outside Rex, or if Rex fails, the board still works; only focusing it does not.
        pane: rex::here().await.ok().flatten(),
        ..load_saved(&file)
    };
    let mut stored = None;
    let states = config.states.iter().map(|s| s.name.clone()).collect();
    let mut board = Board::new(&config.project.name, states);
    board.selected.clone_from(&saved.selected);
    board.set_rows(overview::build(db).await?);

    let mut job: Option<Job> = Some(Box::pin(sync_job(config, db)));
    board.syncing = true;
    loop {
        // Save as it changes: closing the pane kills the process without a quit.
        saved.selected.clone_from(&board.selected);
        if stored.as_ref() != Some(&saved) {
            if let Err(e) = save(&file, &saved) {
                board.notice = Some(format!("could not save selection: {e}"));
            }
            stored = Some(saved.clone());
        }
        terminal.draw(|frame| board.draw(frame))?;
        tokio::select! {
            event = input.recv() => {
                let Some(event) = event else { return Ok(()) };
                let Event::Key(key) = event else { continue }; // a resize just redraws
                match board.on_key(key) {
                    Action::Quit => return Ok(()),
                    Action::Refresh if job.is_none() => {
                        job = Some(Box::pin(sync_job(config, db)));
                        board.syncing = true;
                    }
                    Action::Start(key) if job.is_none() => {
                        board.notice = Some(format!("starting {key}…"));
                        job = Some(Box::pin(start_job(config, db, key)));
                    }
                    Action::Start(_) => {
                        board.notice = Some("busy; press s again when it finishes".to_owned());
                    }
                    Action::Focus(key) => {
                        let focused = workspace::focus_agent(db, &key).await;
                        board.notice = focused.err().map(|e| format!("{e:#}"));
                    }
                    Action::Refresh | Action::None => {}
                }
            }
            done = async {
                match job.as_mut() {
                    Some(job) => job.await,
                    None => std::future::pending().await,
                }
            } => {
                job = None;
                match done {
                    Done::Sync(result) => board.finish_sync(result),
                    Done::Start(message, rows) => {
                        board.notice = Some(message);
                        if let Ok(rows) = rows {
                            board.set_rows(rows);
                        }
                    }
                }
            }
        }
    }
}

/// Background work. One job runs at a time, so a start never races a sync.
type Job<'a> = Pin<Box<dyn Future<Output = Done> + 'a>>;

enum Done {
    Sync(Result<Synced>),
    Start(String, clabby_core::Result<Vec<OverviewRow>>),
}

struct Synced {
    started: DateTime<Utc>,
    rows: Vec<OverviewRow>,
    /// Outcomes of releasing delivered workspaces.
    released: Vec<String>,
}

async fn sync_job(config: &Config, db: &Db) -> Done {
    Done::Sync(refresh(config, db).await)
}

async fn start_job(config: &Config, db: &Db, key: String) -> Done {
    let result = workspace::start(config, db, &key, None).await;
    let message = result.unwrap_or_else(|e| format!("{e:#}"));
    Done::Start(message, overview::build(db).await)
}

async fn refresh(config: &Config, db: &Db) -> Result<Synced> {
    let started = Utc::now();
    sync::sync(db, config, &EventBus::new()).await?;
    let released = workspace::release_delivered(config, db).await?;
    let rows = overview::build(db).await?;
    Ok(Synced {
        started,
        rows,
        released,
    })
}

/// What survives closing the board.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Saved {
    selected: Option<String>,
    pane: Option<Pane>,
}

fn saved_file(config: &Config) -> PathBuf {
    config.db_file().with_extension("board.json")
}

fn load_saved(path: &Path) -> Saved {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn save(path: &Path, saved: &Saved) -> Result<()> {
    Ok(std::fs::write(path, serde_json::to_string(saved)?)?)
}

/// Focus the pane the board was last opened in.
pub async fn focus(config: &Config) -> Result<()> {
    let pane = load_saved(&saved_file(config)).pane;
    let pane = pane.context("the board has not been opened in Rex")?;
    rex::focus(&pane).await.context("cannot focus the board")
}

#[derive(Debug, PartialEq)]
enum Action {
    None,
    Refresh,
    Start(String),
    Focus(String),
    Quit,
}

struct Board {
    project: String,
    states: Vec<String>,
    rows: Vec<OverviewRow>,
    selected: Option<String>,
    /// Scroll offset of the open details view.
    details: Option<u16>,
    syncing: bool,
    /// Whether the most recent sync succeeded; otherwise the rows are cached.
    fresh: bool,
    /// Start of the last successful sync. Rows last seen before it were not returned.
    synced_from: Option<DateTime<Utc>>,
    error: Option<String>,
    /// Outcome of the last action, shown until the next one.
    notice: Option<String>,
}

impl Board {
    fn new(project: &str, states: Vec<String>) -> Self {
        Board {
            project: project.to_owned(),
            states,
            rows: Vec::new(),
            selected: None,
            details: None,
            syncing: false,
            fresh: false,
            synced_from: None,
            error: None,
            notice: None,
        }
    }

    /// Row indexes per column: configured states in order, then any other status.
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
        if self.selected_row().is_none() {
            self.details = None;
            let first = self.columns().iter().find_map(|(_, r)| r.first().copied());
            self.selected = first.map(|i| self.rows[i].issue.key.clone());
        }
    }

    fn finish_sync(&mut self, result: Result<Synced>) {
        self.syncing = false;
        self.fresh = result.is_ok();
        match result {
            Ok(synced) => {
                self.error = None;
                self.synced_from = Some(synced.started);
                self.set_rows(synced.rows);
                if !synced.released.is_empty() {
                    self.notice = Some(synced.released.join("; "));
                }
            }
            Err(e) => self.error = Some(format!("sync failed: {e}")),
        }
    }

    fn on_key(&mut self, key: KeyEvent) -> Action {
        // Windows also reports key releases.
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Action::Quit;
            }
            KeyCode::Char('q') => return Action::Quit,
            KeyCode::Char('r') => return Action::Refresh,
            KeyCode::Char(c @ ('s' | 'g')) => {
                let Some(key) = self.selected.clone() else {
                    return Action::None;
                };
                return if c == 's' {
                    Action::Start(key)
                } else {
                    Action::Focus(key)
                };
            }
            KeyCode::Esc => self.details = None,
            KeyCode::Enter if self.details.is_none() && self.selected.is_some() => {
                self.details = Some(0);
            }
            code => match self.details {
                Some(scroll) => self.scroll_details(code, scroll),
                None => self.move_selection(code),
            },
        }
        Action::None
    }

    fn scroll_details(&mut self, code: KeyCode, scroll: u16) {
        let last = self
            .selected_row()
            .map_or(0, |r| self.details_lines(r).len());
        self.details = Some(match code {
            KeyCode::Up => scroll.saturating_sub(1),
            KeyCode::Down if usize::from(scroll) + 1 < last => scroll + 1,
            _ => scroll,
        });
    }

    fn move_selection(&mut self, code: KeyCode) {
        let Some((col, pos)) = self.position() else {
            return;
        };
        let columns = self.columns();
        // Sideways moves skip empty columns, since a selection is always an issue.
        let filled = |c: &usize| !columns[*c].1.is_empty();
        let target = match code {
            KeyCode::Up => pos.checked_sub(1).map(|p| (col, p)),
            KeyCode::Down => Some((col, pos + 1)),
            KeyCode::Left => (0..col).rfind(filled).map(|c| (c, pos)),
            KeyCode::Right => (col + 1..columns.len()).find(filled).map(|c| (c, pos)),
            _ => None,
        };
        let Some((c, p)) = target else { return };
        let rows = &columns[c].1;
        let key = self.rows[rows[p.min(rows.len() - 1)]].issue.key.clone();
        self.selected = Some(key);
    }

    fn missing_from_sync(&self, row: &OverviewRow) -> bool {
        self.synced_from
            .is_some_and(|start| row.issue.last_synced.is_none_or(|seen| seen < start))
    }

    fn draw(&self, frame: &mut Frame) {
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .areas(frame.area());

        frame.render_widget(Paragraph::new(self.header()), header);
        match (self.details, self.selected_row()) {
            (Some(scroll), Some(row)) => {
                let details = Paragraph::new(self.details_lines(row))
                    .wrap(Wrap { trim: false })
                    .scroll((scroll, 0));
                frame.render_widget(details, body);
                frame.render_widget(
                    "Esc back  ↑↓ scroll  s start  g go to agent  r refresh  q quit",
                    footer,
                );
            }
            _ => {
                self.draw_columns(frame, body);
                frame.render_widget(
                    "←↑↓→ move  Enter details  s start  g go to agent  r refresh  q quit",
                    footer,
                );
            }
        }
    }

    fn header(&self) -> Vec<Line<'_>> {
        let last = self.rows.iter().filter_map(|r| r.issue.last_synced).max();
        let last = last.map_or_else(
            || "never synced".to_owned(),
            |t| {
                format!(
                    "synced {}",
                    t.with_timezone(&Local).format("%Y-%m-%d %H:%M")
                )
            },
        );
        let mut state = if self.fresh {
            last
        } else {
            format!("cached, {last}")
        };
        if self.syncing {
            state.push_str(", syncing…");
        }
        let attention = self.rows.iter().filter(|r| needs_attention(r)).count();
        let second = match (&self.error, &self.notice) {
            (Some(e), _) => Line::from(e.lines().next().unwrap_or_default()).fg(Color::Red),
            (None, Some(n)) => Line::from(n.lines().next().unwrap_or_default()).fg(Color::Yellow),
            (None, None) => Line::from(format!(
                "{} issue(s), {attention} need attention",
                self.rows.len()
            )),
        };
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
            let cards = rows.iter().map(|&i| self.card(&self.rows[i]));
            let list = List::new(cards)
                .block(Block::bordered().title(title))
                .highlight_symbol("> ")
                .highlight_spacing(HighlightSpacing::Always)
                .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
            let mut state = ListState::default().with_selected((index == col).then_some(pos));
            frame.render_stateful_widget(list, *area, &mut state);
        }
    }

    fn card<'a>(&self, row: &'a OverviewRow) -> ListItem<'a> {
        let key = if needs_attention(row) {
            Line::from(format!("! {}", row.issue.key)).fg(Color::Yellow)
        } else {
            Line::from(row.issue.key.as_str())
        };
        let mut lines = vec![
            key.bold(),
            Line::from(row.issue.summary.as_str()),
            Line::from(agent_state(row)).dim(),
        ];
        lines.extend(self.warnings(row).into_iter().map(Line::from));
        ListItem::new(Text::from(lines))
    }

    fn warnings(&self, row: &OverviewRow) -> Vec<&'static str> {
        let mut warnings = Vec::new();
        if row.issue.diverged {
            warnings.push("diverged");
        }
        if self.missing_from_sync(row) {
            warnings.push("not in last sync");
        }
        warnings
    }

    fn details_lines<'a>(&self, row: &'a OverviewRow) -> Vec<Line<'a>> {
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
        for warning in self.warnings(row) {
            lines.push(Line::from(format!("Warning:  {warning}")).fg(Color::Yellow));
        }
        lines.push(Line::from(format!("Agent:    {}", agent_state(row))));
        for s in row.sessions.iter().rev() {
            let agent = s.agent.as_deref().unwrap_or("external");
            lines.push(Line::from(format!("  #{} {agent}: {}", s.id, s.status)));
        }
        lines
    }
}

fn needs_attention(row: &OverviewRow) -> bool {
    let latest = row.sessions.last().map(|s| s.status);
    row.issue.diverged || matches!(latest, Some(SessionStatus::Failed | SessionStatus::Waiting))
}

fn agent_state(row: &OverviewRow) -> String {
    if row.sessions.is_empty() {
        "no agent".to_owned()
    } else {
        format!("agent {}", session_cell(&row.sessions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assert_fs::prelude::*;
    use chrono::Duration;
    use clabby_core::model::{Issue, Session, SessionKind};
    use ratatui::backend::TestBackend;

    fn row(key: &str, status: &str) -> OverviewRow {
        let mut issue = Issue::new(key, format!("Summary of {key}"), status);
        issue.last_synced = Some(Utc::now());
        OverviewRow {
            issue,
            sessions: vec![],
            worktree_path: None,
            git: None,
        }
    }

    fn with_session(mut row: OverviewRow, status: SessionStatus) -> OverviewRow {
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
    fn board() -> Board {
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

    fn press(board: &mut Board, code: KeyCode) -> Action {
        board.on_key(KeyEvent::from(code))
    }

    fn screen(board: &Board, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| board.draw(f)).unwrap();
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
        gone.issue.last_synced = Some(started - Duration::seconds(1));
        let mut seen = row("A-2", "Done");
        seen.issue.last_synced = Some(started);
        b.finish_sync(Ok(Synced {
            started,
            rows: vec![gone, seen],
            released: vec![],
        }));
        let s = screen(&b, 130, 20);
        assert!(!s.contains("cached") && !s.contains("offline"), "{s}");
        assert_eq!(s.matches("not in last sync").count(), 1, "{s}");
        assert!(s.contains("> A-2"), "selection follows the issue: {s}");
    }

    #[test]
    fn unusable_selection_files_are_ignored() {
        let tmp = assert_fs::TempDir::new().unwrap();
        let file = tmp.child("board.json");
        assert_eq!(load_saved(file.path()), Saved::default());
        for bad in ["", "not json", "[]", r#"{"selected":3}"#] {
            file.write_str(bad).unwrap();
            assert_eq!(load_saved(file.path()), Saved::default());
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
            let mut terminal = Terminal::new(TestBackend::new(140, 20)).unwrap();
            let (tx, rx) = mpsc::unbounded_channel();
            for &code in keys {
                tx.send(Event::Key(KeyEvent::from(code))).unwrap();
            }
            event_loop(&mut terminal, rx, &config, &db).await.unwrap();
            terminal.backend().to_string()
        };
        let quit = KeyCode::Char('q');
        open(&[KeyCode::Right, KeyCode::Char('r'), quit]).await;
        let chosen = load_saved(&saved_file(&config)).selected.unwrap();
        let reopened = open(&[quit]).await;
        assert!(reopened.contains(&format!("> {chosen}")), "{reopened}");
        assert_ne!(chosen, "PROJ-12", "the test must move off the first card");
    }

    #[tokio::test]
    async fn background_sync_fills_an_empty_board() {
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        let db = Db::connect(config.db_file()).await.unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let file = saved_file(&config);
        let mut terminal = Terminal::new(TestBackend::new(140, 20)).unwrap();
        // The first selection is saved once the sync delivers rows; then quit.
        let quit_after_sync = async {
            while load_saved(&file).selected.is_none() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            tx.send(Event::Key(KeyEvent::from(KeyCode::Char('q'))))
                .unwrap();
        };
        let run = event_loop(&mut terminal, rx, &config, &db);
        let both = async { tokio::join!(run, quit_after_sync).0 };
        tokio::time::timeout(std::time::Duration::from_secs(30), both)
            .await
            .expect("sync should populate the board")
            .unwrap();
        assert!(terminal.backend().to_string().contains("PROJ-12"));
    }
}
