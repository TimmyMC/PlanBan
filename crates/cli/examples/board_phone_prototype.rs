//! PROTOTYPE, throwaway. Question: how should the board look and work on a phone?
//! Inbox won. Tabs, Deck and Preview were dropped; see the earlier commits.
//! Real issue text with invented status, agents and git. Only the Issue button is real.
//! Run: cargo run -p clabby --example board_phone_prototype
//! Still frame: ... -- shot WIDTH HEIGHT [KEYS]   (KEYS: u d l r e(nter) b(ack))
use std::collections::HashMap;
use std::io::Write;
use std::sync::{mpsc, LazyLock};
use std::time::Duration;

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
        "Test overview::build() in isolation (drives `clabby status`, currently no unit test)",
        "in-progress",
        Some(("claude", "needs permission")),
    ),
    it(
        "GH-199",
        "Surface agent attention without guessing",
        "in-progress",
        Some(("codex", "turn finished")),
    ),
    it(
        "GH-91",
        "Add sync resilience edge-case tests (empty tracker response, per-item parse failure)",
        "in-progress",
        Some(("claude", "working")),
    ),
    it(
        "GH-89",
        "Unit-test session.rs streaming/lifecycle (log capture, exit-status mapping)",
        "in-progress",
        Some(("codex", "working")),
    ),
    it(
        "GH-200",
        "Resume a verified workflow after interruption",
        "ready",
        None,
    ),
    it(
        "GH-202",
        "Reconcile mandatory cleanup on every exit path",
        "ready",
        None,
    ),
    it(
        "GH-27",
        "Run the terminal UI and engine tests on macOS in CI",
        "unrefined",
        None,
    ),
    it(
        "GH-213",
        "Verify the Rex transport checks on Apple Silicon macOS",
        "blocked",
        None,
    ),
    it(
        "GH-232",
        "Decide the future of the desktop app",
        "deferred",
        None,
    ),
    it(
        "GH-106",
        "Adopt GitHub merge queue to end the O(N^2) rebase cascade",
        "unrefined",
        None,
    ),
    it(
        "GH-201",
        "Show PR progress on the board",
        "needs-decision",
        None,
    ),
    it(
        "GH-198",
        "Start one real issue in a managed worktree",
        "refined",
        None,
    ),
];
const COLORS: [Color; 4] = [Color::Red, Color::Blue, Color::Green, Color::Reset];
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
    Go,
    Start,
    Agent,
    Web,
    Open,
    Back,
    Step(i32),
}

struct App {
    sel: usize,
    page: Option<usize>, // focused button on the issue page
    scroll: u16,
    links: mpsc::Sender<String>,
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

#[derive(serde::Deserialize)]
struct Info {
    url: String,
    body: String,
    /// Name and GitHub color.
    labels: Vec<(String, String)>,
}
static INFO: LazyLock<HashMap<String, Info>> =
    LazyLock::new(|| serde_json::from_str(include_str!("board_phone_prototype.json")).unwrap());

/// Git status of the worktree, if there is one.
fn git(i: &Item) -> Option<&'static str> {
    match i.key {
        "GH-88" => Some("+2 ahead, dirty"),
        "GH-199" => Some("+3 ahead"),
        "GH-91" => Some("dirty"),
        "GH-89" => Some("clean"),
        _ => None,
    }
}

/// Labels as GitHub's chips, at most `rows` lines; the rest become a count.
fn chips(i: &Item, width: usize, rows: usize) -> Vec<Line<'static>> {
    let labels = &INFO[i.key].labels;
    let mut lines: Vec<Vec<Span>> = vec![vec![]];
    let mut used = 0;
    for (n, (name, hex)) in labels.iter().enumerate() {
        let left = labels.len() - n;
        let need = name.chars().count() + 3; // two round ends and a gap
                                             // On the last line, keep room for the count unless this is the last label.
        let room = width
            - if lines.len() == rows && left > 1 {
                4
            } else {
                0
            };
        if used + need > room {
            if lines.len() == rows {
                lines.last_mut().unwrap().push(format!("+{left}").dim());
                break;
            }
            lines.push(vec![]);
            used = 0;
        }
        let rgb = u32::from_str_radix(hex, 16).unwrap_or(0xededed);
        let [_, r, g, b] = rgb.to_be_bytes();
        let color = Color::Rgb(r, g, b);
        // GitHub's rule for readable text on a label.
        let light = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
        let ink = if light / 255.0 > 0.453 {
            Color::Rgb(0, 0, 0)
        } else {
            Color::Rgb(255, 255, 255)
        };
        lines.last_mut().unwrap().extend([
            "\u{e0b6}".fg(color),
            Span::styled(name.clone(), Style::new().bg(color).fg(ink)),
            "\u{e0b4}".fg(color),
            " ".into(),
        ]);
        used += need;
    }
    lines.into_iter().map(Line::from).collect()
}

/// Inline Markdown as plain text: links keep their label, emphasis and code lose their marks.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let link = rest[open..].find("](").and_then(|m| {
            let end = rest[open + m..].find(')')?;
            Some((&rest[open + 1..open + m], open + m + end + 1))
        });
        let Some((label, end)) = link else { break };
        out.push_str(&rest[..open]);
        out.push_str(label);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out.replace("**", "").replace('`', "")
}

/// Enough Markdown for an issue: headings, lists, checkboxes and rewrapped paragraphs.
fn markdown(body: &str, width: usize) -> Vec<Line<'static>> {
    // Join hard-wrapped lines first: (first prefix, later prefix, text, heading).
    let mut blocks: Vec<(String, String, String, bool)> = vec![];
    let mut open = false;
    for line in body.lines() {
        let t = line.trim();
        let pad = " ".repeat((line.len() - line.trim_start().len()).min(4) / 2 * 2);
        if t.is_empty() {
            open = false;
        } else if t.starts_with('#') {
            blocks.push((
                String::new(),
                String::new(),
                t.trim_matches(['#', ' ']).into(),
                true,
            ));
            open = false;
        } else if let Some(item) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            let item = item.trim_start();
            let (mark, item) = match (item.strip_prefix("[ ] "), item.strip_prefix("[x] ")) {
                (Some(i), _) => ("☐ ", i),
                (_, Some(i)) => ("☑ ", i),
                _ => ("• ", item),
            };
            blocks.push((
                format!("{pad}{mark}"),
                format!("{pad}  "),
                item.into(),
                false,
            ));
            open = true;
        } else if open {
            let text = &mut blocks.last_mut().unwrap().2;
            text.push(' ');
            text.push_str(t);
        } else {
            blocks.push((String::new(), String::new(), t.into(), false));
            open = true;
        }
    }
    let mut lines = vec![];
    let mut was_item = false;
    for (first, later, text, heading) in blocks {
        let item = !first.is_empty();
        if !(item && was_item) && !lines.is_empty() {
            lines.push(Line::default());
        }
        was_item = item;
        for (n, l) in wrap(&plain(&text), width - later.len())
            .into_iter()
            .enumerate()
        {
            let l = Line::from(format!("{}{l}", if n == 0 { &first } else { &later }));
            lines.push(if heading { l.bold() } else { l });
        }
    }
    lines
}

impl App {
    fn new(links: mpsc::Sender<String>) -> Self {
        App {
            sel: 0,
            page: None,
            scroll: 0,
            links,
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
            a.push((format!("Use {other}"), Cmd::Agent));
        }
        a.push(("Issue ↗".into(), Cmd::Web));
        a
    }
    fn members(g: usize) -> Vec<usize> {
        (0..ITEMS.len())
            .filter(|&i| group(&ITEMS[i]) == g)
            .collect()
    }
    fn step(&mut self, by: i32) {
        let pool: Vec<usize> = (0..4).flat_map(Self::members).collect();
        let at = pool.iter().position(|&i| i == self.sel).unwrap_or(0) as i32;
        self.sel = pool[(at + by).clamp(0, pool.len() as i32 - 1) as usize];
    }
    fn open(&mut self) {
        self.page = Some(0);
        self.scroll = 0;
    }
    fn run(&mut self, c: Cmd) {
        let k = ITEMS[self.sel].key;
        self.note = None;
        match c {
            Cmd::Select(i) if self.sel == i => self.open(),
            Cmd::Select(i) => self.sel = i,
            Cmd::Open => self.open(),
            Cmd::Back => self.page = None,
            Cmd::Step(n) if self.page.is_some() => {
                self.scroll = self.scroll.saturating_add_signed(n as i16);
            }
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
            Cmd::Web => {
                self.note = Some(format!("Opening {k}…"));
                let links = self.links.clone();
                let url = INFO[k].url.clone();
                // Rex opens it on the device that shows this pane.
                std::thread::spawn(move || {
                    let out = std::process::Command::new("rex")
                        .args(["open", &url])
                        .output();
                    let _ = links.send(match out {
                        Ok(o) if o.status.success() => format!("Opened {k}"),
                        Ok(o) => String::from_utf8_lossy(&o.stderr)
                            .trim()
                            .trim_start_matches("Error: ")
                            .replace('\n', " "),
                        Err(e) => format!("rex open failed: {e}"),
                    });
                });
            }
        }
    }
    /// True to quit.
    fn key(&mut self, k: KeyCode) -> bool {
        let n = self.actions().len();
        match (k, self.page) {
            (KeyCode::Char('q'), _) => return true,
            (KeyCode::Char('g'), _) if self.actions()[0].1 == Cmd::Go => self.run(Cmd::Go),
            (KeyCode::Char('s'), None) => self.run(Cmd::Open),
            (KeyCode::Char('t'), _) => self.run(Cmd::Agent),
            (KeyCode::Up, Some(_)) => self.run(Cmd::Step(-1)),
            (KeyCode::Down, Some(_)) => self.run(Cmd::Step(1)),
            // Right never acts: a held knob repeats, and could start an agent.
            (KeyCode::Right, Some(p)) => self.page = Some((p + 1) % n),
            (KeyCode::Char('o'), _) => self.run(Cmd::Web),
            (KeyCode::Left | KeyCode::Esc | KeyCode::Backspace, Some(_)) => self.run(Cmd::Back),
            (KeyCode::Enter, Some(p)) => {
                let c = self.actions()[p].1;
                self.run(c)
            }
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
        let foot = match self.page {
            Some(_) => 4,
            None if tall => 6,
            None => 3,
        };
        let [head, body, foot] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(0),
            Constraint::Length(foot),
        ])
        .areas(f.area());
        self.header(f, head);
        if self.page.is_some() {
            self.issue(f, body, foot);
        } else {
            self.list(f, body);
            self.bar(f, foot, tall);
        }
    }
    fn header(&self, f: &mut Frame, r: Rect) {
        let n = |g| Self::members(g).len();
        if let Some(note) = &self.note {
            let lines = wrap(note, r.width.into()).into_iter().map(Line::from);
            f.render_widget(Paragraph::new(lines.collect::<Vec<_>>()).bold(), r);
            return;
        }
        let line = match &self.note {
            Some(n) => Line::from(clip(n, r.width.into())).bold(),
            None => Line::from(vec![
                format!("{} need you", n(0)).bold().fg(Color::Red),
                format!("   {} working   {} ready", n(1), n(2)).into(),
            ]),
        };
        f.render_widget(line, r);
        if self.note.is_none() {
            let clock = Rect {
                x: r.right() - 5,
                width: 5,
                ..r
            };
            f.render_widget(Line::from("11:20").dim(), clock);
        }
    }
    fn list(&mut self, f: &mut Frame, r: Rect) {
        let w = usize::from(r.width);
        let mut lines: Vec<(Line, Option<usize>)> = vec![];
        let mut at = (0, 0);
        for g in 0..4 {
            let color = COLORS[g];
            let name = GROUPS[g];
            let rule = "─".repeat(w - name.len() - 1);
            lines.push((
                Line::from(vec![name.bold().fg(color), format!(" {rule}").dim()]),
                None,
            ));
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
                let brief = g == 3;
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
        let item = &ITEMS[self.sel];
        let w = usize::from(r.width);
        let git = git(item).unwrap_or("no worktree");
        let h = if tall { 3 } else { 1 };
        let facts = if tall {
            vec![Line::from(git), chips(item, w, 1).remove(0)]
        } else {
            let mut line = Line::from(format!("{git}  "));
            let room = w - line.width();
            line.spans.extend(chips(item, room, 1).remove(0).spans);
            vec![line]
        };
        let under = Rect {
            y: r.y + 1,
            height: facts.len() as u16,
            ..r
        };
        f.render_widget(Paragraph::new(facts), under);
        let row = Rect {
            y: r.bottom() - h,
            height: h,
            ..r
        };
        let cells = Layout::horizontal(vec![Constraint::Fill(1); a.len()]).split(row);
        for (n, (label, c)) in a.into_iter().enumerate() {
            self.button(f, cells[n], &label, n == 0, c);
        }
    }
    fn issue(&mut self, f: &mut Frame, body: Rect, foot: Rect) {
        let i = &ITEMS[self.sel];
        let w = usize::from(body.width);
        let mut lines = vec![Line::from(i.key).bold().fg(COLORS[group(i)])];
        lines.extend(wrap(i.title, w).into_iter().map(|l| Line::from(l).bold()));
        lines.push(Line::default());
        let agent = i.agent.map(|(a, s)| format!("{a} {s}"));
        for (name, value) in [
            ("Status", Some(i.status)),
            ("Agent", agent.as_deref()),
            ("Git", git(i)),
        ] {
            for (n, l) in wrap(value.unwrap_or_default(), w - 8)
                .into_iter()
                .enumerate()
            {
                if value.is_some() {
                    let name = if n == 0 { name } else { "" };
                    lines.push(vec![format!("{name:<8}").dim(), l.into()].into());
                }
            }
        }
        lines.push(Line::default());
        for line in chips(i, w, usize::MAX) {
            lines.push(line);
            lines.push(Line::default());
        }
        lines.extend(markdown(&INFO[i.key].body, w));
        let below = (lines.len() as u16).saturating_sub(body.height);
        self.scroll = self.scroll.min(below);
        f.render_widget(Paragraph::new(lines).scroll((self.scroll, 0)), body);
        let more = if self.scroll < below {
            " more ↓ "
        } else {
            ""
        };
        let rule = "─".repeat(w - more.chars().count());
        f.render_widget(Line::from(format!("{rule}{more}")).dim(), foot);
        let row = Rect {
            y: foot.y + 1,
            height: 3,
            ..foot
        };
        let actions = self.actions();
        let cells = Layout::horizontal(vec![Constraint::Fill(1); actions.len() + 1]).split(row);
        self.button(f, cells[0], "‹ Back", false, Cmd::Back);
        for (n, (label, c)) in actions.into_iter().enumerate() {
            self.button(f, cells[n + 1], &label, self.page == Some(n), c);
        }
    }
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "shot") {
        let n = |i: usize| args[i].parse::<u16>().unwrap();
        let (links, _) = mpsc::channel();
        let mut app = App::new(links);
        let mut t = Terminal::new(TestBackend::new(n(1), n(2))).unwrap();
        for c in args.get(3).map_or("", |s| s).chars() {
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
        if args.get(4).is_some() {
            let b = t.backend().buffer();
            for y in 0..n(2) {
                for x in 0..n(1) {
                    let c = &b[(x, y)];
                    println!(
                        "{x}\t{y}\t{:?}\t{:?}\t{:?}\t{}",
                        c.fg,
                        c.bg,
                        c.modifier,
                        c.symbol()
                    );
                }
            }
            return Ok(());
        }
        println!("{}", t.backend());
        return Ok(());
    }
    let mut log = std::fs::File::create(std::env::temp_dir().join("board-phone-prototype.log"))?;
    let mut term = ratatui::try_init()?;
    execute!(std::io::stdout(), EnableMouseCapture)?;
    let (links, opened) = mpsc::channel();
    let mut app = App::new(links);
    let mut shown = None;
    loop {
        // Repaint fully when the page changes, or unchanged cells would stay links.
        let page = app.page.map(|_| app.sel);
        if page != shown {
            term.clear()?;
            shown = page;
        }
        let done = term.draw(|f| app.draw(f))?;
        // Mark the Issue button as a native link (OSC 8), which the phone can open itself.
        // Ratatui has no links, so the drawn cells are written again inside one.
        let web = app.hits.iter().find(|(_, c)| *c == Cmd::Web).map(|h| h.0);
        if let Some(area) = web {
            let url = &INFO[ITEMS[app.sel].key].url;
            let mut out = String::from("\x1b7");
            for y in area.top()..area.bottom() {
                let main = done.buffer[(area.x, y)]
                    .modifier
                    .contains(Modifier::REVERSED);
                let style = if main { "1;7" } else { "0" };
                let cells = (area.left()..area.right()).map(|x| done.buffer[(x, y)].symbol());
                let text: String = cells.collect();
                let (row, col) = (y + 1, area.x + 1);
                out += &format!(
                    "\x1b[{row};{col}H\x1b[{style}m\x1b]8;;{url}\x1b\\{text}\x1b]8;;\x1b\\\x1b[0m"
                );
            }
            out += "\x1b8";
            print!("{out}");
            std::io::stdout().flush()?;
        }
        if let Ok(note) = opened.try_recv() {
            app.note = Some(note);
            continue;
        }
        if !event::poll(Duration::from_millis(200))? {
            continue;
        }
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
