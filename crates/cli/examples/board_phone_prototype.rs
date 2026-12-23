//! PROTOTYPE, throwaway. Question: how should the board look and work on a phone?
//! Three layouts at 57x53 (keyboard closed) and 57x30 (open), see docs/rex/viewport.md.
//! Sample data; every action is a stub. Keys 1/2/3 or Tab switch layouts.
//! Run: cargo run -p clabby --example board_phone_prototype
//! Still frame: ... -- shot LAYOUT WIDTH HEIGHT [KEYS]   (KEYS: u d l r e(nter) b(ack))
use std::io::Write;

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton,
    MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph};
use ratatui::{Frame, Terminal};

struct Item {
    key: &'static str,
    title: &'static str,
    status: &'static str,
    agent: Option<(&'static str, &'static str)>,
}
const fn it(
    key: &'static str,
    title: &'static str,
    status: &'static str,
    agent: Option<(&'static str, &'static str)>,
) -> Item {
    Item {
        key,
        title,
        status,
        agent,
    }
}
const ITEMS: &[Item] = &[
    it(
        "GH-88",
        "Cover managed session failure and event order",
        "in-progress",
        Some(("claude", "needs permission")),
    ),
    it(
        "GH-199",
        "Show agent attention on the board and jump to the pane that needs it",
        "in-progress",
        Some(("codex", "turn finished")),
    ),
    it(
        "GH-91",
        "Report missing worktrees as unavailable in the overview",
        "in-progress",
        Some(("claude", "working")),
    ),
    it(
        "GH-89",
        "Log malformed tracker items and continue reconciliation",
        "in-progress",
        Some(("codex", "working")),
    ),
    it(
        "GH-200",
        "Resume a verified workflow after an interrupted run",
        "ready",
        None,
    ),
    it(
        "GH-202",
        "Reconcile mandatory cleanup after a merge or an explicit abandonment",
        "ready",
        None,
    ),
    it(
        "GH-27",
        "Run the terminal UI and the engine from one binary",
        "unrefined",
        None,
    ),
    it(
        "GH-213",
        "Run the Rex probe checks on Apple Silicon macOS",
        "blocked",
        None,
    ),
    it(
        "GH-232",
        "Pause the desktop app until the terminal board is settled",
        "deferred",
        None,
    ),
    it("GH-106", "Quality roadmap", "unrefined", None),
    it(
        "GH-201",
        "Limit retries when a configured check keeps failing",
        "needs-decision",
        None,
    ),
    it(
        "GH-198",
        "Start an issue from the board in its own worktree",
        "refined",
        None,
    ),
];
const GROUPS: [&str; 4] = ["Needs you", "Working", "Ready", "Later"];

fn group(i: &Item) -> usize {
    match (i.agent, i.status) {
        (Some((_, "working")), _) => 1,
        (Some(_), _) => 0,
        (_, "ready") => 2,
        _ => 3,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cmd {
    Select(usize),
    Tab(usize),
    Go,
    Start,
    Agent,
    Web,
    Open,
    Back,
    Step(i32),
}

struct App {
    layout: u8,
    sel: usize,
    page: Option<usize>, // focused action on the issue page
    starter: &'static str,
    note: Option<String>,
    hits: Vec<(Rect, Cmd)>,
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for w in text.split(' ') {
        match out.last_mut() {
            Some(l) if l.chars().count() + 1 + w.chars().count() <= width => {
                l.push(' ');
                l.push_str(w);
            }
            _ => out.push(w.into()),
        }
    }
    out
}
fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.into();
    }
    text.chars()
        .take(width.saturating_sub(1))
        .collect::<String>()
        .trim_end()
        .to_owned()
        + "…"
}

impl App {
    fn new(layout: u8) -> Self {
        App {
            layout,
            sel: 0,
            page: None,
            starter: "codex",
            note: None,
            hits: vec![],
        }
    }
    fn actions(&self) -> Vec<(String, Cmd)> {
        let i = &ITEMS[self.sel];
        let mut a = vec![];
        if let Some((name, _)) = i.agent {
            a.push((format!("Go to {name}"), Cmd::Go));
        } else if i.status == "ready" {
            let other = if self.starter == "codex" {
                "claude"
            } else {
                "codex"
            };
            a.push((format!("Start {}", self.starter), Cmd::Start));
            a.push((format!("Use {other} instead"), Cmd::Agent));
        }
        a.push(("Open on web".into(), Cmd::Web));
        a
    }
    fn members(g: usize) -> Vec<usize> {
        (0..ITEMS.len())
            .filter(|&i| group(&ITEMS[i]) == g)
            .collect()
    }
    fn step(&mut self, by: i32) {
        let pool = if self.layout == 2 {
            Self::members(group(&ITEMS[self.sel]))
        } else {
            (0..4).flat_map(Self::members).collect()
        };
        let at = pool.iter().position(|&i| i == self.sel).unwrap_or(0) as i32;
        self.sel = pool[(at + by).clamp(0, pool.len() as i32 - 1) as usize];
    }
    fn tab(&mut self, by: i32) {
        let g = (group(&ITEMS[self.sel]) as i32 + by).clamp(0, 3) as usize;
        self.sel = Self::members(g)[0];
    }
    fn run(&mut self, c: Cmd) {
        let k = ITEMS[self.sel].key;
        self.note = None;
        match c {
            Cmd::Select(i) if self.sel == i => self.page = Some(0),
            Cmd::Select(i) => self.sel = i,
            Cmd::Tab(g) => self.sel = Self::members(g)[0],
            Cmd::Open => self.page = Some(0),
            Cmd::Back => self.page = None,
            Cmd::Step(n) => self.step(n),
            Cmd::Agent => {
                self.starter = if self.starter == "codex" {
                    "claude"
                } else {
                    "codex"
                }
            }
            Cmd::Go => self.note = Some(format!("Prototype: would go to the agent on {k}")),
            Cmd::Start => {
                self.note = Some(format!("Prototype: would start {} on {k}", self.starter))
            }
            Cmd::Web => self.note = Some(format!("Prototype: would open {k} on this phone")),
        }
    }
    /// True to quit.
    fn key(&mut self, k: KeyCode) -> bool {
        let n = self.actions().len();
        match (k, self.page) {
            (KeyCode::Char('q'), _) => return true,
            (KeyCode::Char(c @ '1'..='3'), _) => {
                self.layout = c as u8 - b'0';
                self.page = None;
            }
            (KeyCode::Tab, _) => {
                self.layout = self.layout % 3 + 1;
                self.page = None;
            }
            (KeyCode::Char('g'), _) if self.actions()[0].1 == Cmd::Go => self.run(Cmd::Go),
            (KeyCode::Char('s'), None) => self.run(Cmd::Open),
            (KeyCode::Char('t'), _) => self.run(Cmd::Agent),
            (KeyCode::Up, Some(p)) => self.page = Some(p.saturating_sub(1)),
            (KeyCode::Down, Some(p)) => self.page = Some((p + 1).min(n - 1)),
            (KeyCode::Left | KeyCode::Esc | KeyCode::Backspace, Some(_)) => self.run(Cmd::Back),
            (KeyCode::Enter | KeyCode::Right, Some(p)) => {
                let c = self.actions()[p].1;
                self.run(c)
            }
            (KeyCode::Left, None) if self.layout == 2 => self.tab(-1),
            (KeyCode::Right, None) if self.layout == 2 => self.tab(1),
            (KeyCode::Up, None) => self.run(Cmd::Step(-1)),
            (KeyCode::Down, None) => self.run(Cmd::Step(1)),
            (KeyCode::Enter | KeyCode::Right, None) => self.run(Cmd::Open),
            _ => {}
        }
        false
    }

    fn draw(&mut self, f: &mut Frame) {
        self.hits.clear();
        let tall = f.area().height >= 40;
        let [head, body, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(if self.page.is_some() || self.layout == 3 {
                self.actions().len() as u16 * if tall { 3 } else { 1 } + 2
            } else if tall {
                4
            } else {
                2
            }),
        ])
        .areas(f.area());
        self.header(f, head);
        match (self.page, self.layout) {
            (Some(_), _) | (_, 3) => self.issue(f, body, foot, tall),
            (_, 2) => {
                self.list(f, body, Some(group(&ITEMS[self.sel])));
                self.tabs(f, foot, tall);
            }
            _ => {
                self.list(f, body, None);
                self.bar(f, foot, tall);
            }
        }
    }
    fn header(&self, f: &mut Frame, r: Rect) {
        let n = |g| Self::members(g).len();
        let line = match &self.note {
            Some(n) => Line::from(clip(n, r.width.into())).bold(),
            None => Line::from(vec![
                format!("{} need you", n(0)).bold().fg(Color::Red),
                format!("   {} working   {} ready", n(1), n(2)).into(),
            ]),
        };
        f.render_widget(line, r);
        if self.note.is_none() {
            f.render_widget(Line::from("11:20").dim().right_aligned(), r);
        }
    }
    fn list(&mut self, f: &mut Frame, r: Rect, only: Option<usize>) {
        let w = usize::from(r.width);
        let mut lines: Vec<(Line, Option<usize>)> = vec![];
        let mut at = (0, 0);
        for g in 0..4 {
            if only.is_some_and(|o| o != g) {
                continue;
            }
            let color = [Color::Red, Color::Blue, Color::Green, Color::Reset][g];
            if only.is_none() {
                let name = GROUPS[g];
                let rule = "─".repeat(w - name.len() - 1);
                lines.push((
                    Line::from(vec![name.bold().fg(color), format!(" {rule}").dim()]),
                    None,
                ));
            }
            for i in Self::members(g) {
                let item = &ITEMS[i];
                let on = i == self.sel;
                let from = lines.len();
                let bar = || {
                    if on {
                        "▌ ".fg(color)
                    } else {
                        Span::raw("  ")
                    }
                };
                let brief = g == 3 && only.is_none();
                if brief {
                    let title = clip(item.title, w - 3 - item.key.len());
                    let spans = vec![bar(), item.key.bold(), format!(" {title}").into()];
                    lines.push((Line::from(spans), Some(i)));
                } else {
                    let mut spans = vec![bar(), item.key.bold()];
                    if let Some((a, s)) = item.agent {
                        let s = if g == 0 { s.fg(color) } else { s.dim() };
                        spans.extend(["  ".into(), a.dim(), " ".into(), s]);
                    }
                    lines.push((Line::from(spans), Some(i)));
                    for t in wrap(item.title, w - 2) {
                        lines.push((Line::from(vec![bar(), t.into()]), Some(i)));
                    }
                }
                if on {
                    at = (from, lines.len());
                    for (l, _) in &mut lines[from..] {
                        *l = std::mem::take(l)
                            .patch_style(Style::new().add_modifier(Modifier::BOLD));
                    }
                }
                if !brief {
                    lines.push((Line::default(), None));
                }
            }
        }
        let h = usize::from(r.height);
        let top = (at.1 + 2)
            .saturating_sub(h)
            .min(at.0)
            .min(lines.len().saturating_sub(h));
        for (y, (l, hit)) in lines.into_iter().skip(top).take(h).enumerate() {
            let row = Rect {
                y: r.y + y as u16,
                height: 1,
                ..r
            };
            f.render_widget(l, row);
            if let Some(i) = hit {
                self.hits.push((row, Cmd::Select(i)));
            }
        }
    }
    fn button(&mut self, f: &mut Frame, r: Rect, label: &str, main: bool, c: Cmd) {
        self.hits.push((r, c));
        let style = if main {
            Style::new().reversed().bold()
        } else {
            Style::new()
        };
        let p = Paragraph::new(label.to_owned()).centered().style(style);
        if r.height >= 3 {
            f.render_widget(
                p.block(Block::bordered().border_type(BorderType::Rounded)),
                r,
            );
        } else {
            f.render_widget(p, r);
        }
    }
    fn bar(&mut self, f: &mut Frame, r: Rect, tall: bool) {
        let mut a: Vec<(String, Cmd)> = match self.actions().swap_remove(0) {
            (l, Cmd::Go) => vec![(format!("{l} (g)"), Cmd::Go)],
            // Starting takes a second step, so a stray tap cannot launch an agent.
            (l, Cmd::Start) => vec![(format!("{l}… (s)"), Cmd::Open)],
            _ => vec![],
        };
        a.push(("Details (→)".into(), Cmd::Open));
        let label = format!("─ {} ", ITEMS[self.sel].key);
        let rule = "─".repeat(usize::from(r.width) - label.chars().count());
        f.render_widget(Line::from(format!("{label}{rule}")).dim(), r);
        let row = Rect {
            y: r.y + 1,
            height: if tall { 3 } else { 1 },
            ..r
        };
        let cells = Layout::horizontal(vec![Constraint::Fill(1); a.len()]).split(row);
        for (n, (label, c)) in a.into_iter().enumerate() {
            self.button(f, cells[n], &label, n == 0, c);
        }
    }
    fn tabs(&mut self, f: &mut Frame, r: Rect, tall: bool) {
        f.render_widget(Line::from("─".repeat(r.width.into())).dim(), r);
        let row = Rect {
            y: r.y + 1,
            height: if tall { 3 } else { 1 },
            ..r
        };
        let cells = Layout::horizontal([Constraint::Fill(1); 4]).split(row);
        for g in 0..4 {
            let label = format!("{} {}", GROUPS[g], Self::members(g).len());
            self.button(
                f,
                cells[g],
                &label,
                g == group(&ITEMS[self.sel]),
                Cmd::Tab(g),
            );
        }
    }
    fn issue(&mut self, f: &mut Frame, body: Rect, foot: Rect, tall: bool) {
        let i = &ITEMS[self.sel];
        let mut lines = vec![Line::from(i.key).bold().fg(Color::Blue)];
        lines.extend(
            wrap(i.title, body.width.into())
                .into_iter()
                .map(|l| Line::from(l).bold()),
        );
        lines.push(Line::default());
        lines.push(Line::from(format!("Status  {}", i.status)));
        if let Some((a, s)) = i.agent {
            lines.push(Line::from(format!("Agent   {a} {s}")));
            lines.push(Line::from("Git     3 changed files"));
        }
        lines.push(Line::from("Labels  area:tui, roadmap"));
        f.render_widget(Paragraph::new(lines), body);
        let focus = self.page.unwrap_or(0);
        let h = if tall { 3 } else { 1 };
        for (n, (label, c)) in self.actions().into_iter().enumerate() {
            let r = Rect {
                y: foot.y + n as u16 * h,
                height: h,
                ..foot
            };
            self.button(f, r, &label, n == focus, c);
        }
        let last = Rect {
            y: foot.bottom() - 1,
            height: 1,
            ..foot
        };
        if self.page.is_some() {
            f.render_widget(Line::from("‹ Back (←)"), last);
            self.hits.push((last, Cmd::Back));
        } else {
            let [a, b] = Layout::horizontal([Constraint::Fill(1); 2]).areas(last);
            f.render_widget(Line::from("‹ Previous"), a);
            f.render_widget(Line::from("Next ›").right_aligned(), b);
            self.hits.push((a, Cmd::Step(-1)));
            self.hits.push((b, Cmd::Step(1)));
        }
    }
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "shot") {
        let n = |i: usize| args[i].parse::<u16>().unwrap();
        let mut app = App::new(n(1) as u8);
        let mut t = Terminal::new(TestBackend::new(n(2), n(3))).unwrap();
        for c in args.get(4).map_or("", |s| s).chars() {
            app.key(match c {
                'u' => KeyCode::Up,
                'd' => KeyCode::Down,
                'l' => KeyCode::Left,
                'r' => KeyCode::Right,
                'e' => KeyCode::Enter,
                _ => KeyCode::Esc,
            });
        }
        t.draw(|f| app.draw(f)).unwrap();
        println!("{}", t.backend());
        return Ok(());
    }
    let start = args.first().and_then(|a| a.parse().ok()).unwrap_or(1);
    let mut log = std::fs::File::create(std::env::temp_dir().join("board-phone-prototype.log"))?;
    let mut term = ratatui::try_init()?;
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let mut app = App::new(start);
    loop {
        term.draw(|f| app.draw(f))?;
        let e = event::read()?;
        if !matches!(&e, Event::Mouse(m) if m.kind == MouseEventKind::Moved) {
            writeln!(log, "{e:?}")?;
        }
        match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                if app.key(k.code) {
                    break;
                }
            }
            Event::Mouse(m) => match m.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let hit = app
                        .hits
                        .iter()
                        .rfind(|(r, _)| r.contains((m.column, m.row).into()));
                    if let Some(&(_, c)) = hit {
                        app.run(c);
                    }
                }
                MouseEventKind::ScrollUp => app.run(Cmd::Step(-1)),
                MouseEventKind::ScrollDown => app.run(Cmd::Step(1)),
                _ => {}
            },
            _ => {}
        }
    }
    execute!(std::io::stdout(), DisableMouseCapture)?;
    ratatui::restore();
    Ok(())
}
