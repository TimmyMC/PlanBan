//! The board on a narrow screen, such as a phone: one list grouped by what needs
//! the operator, with the selected issue's facts and buttons below it. Taps, swipes
//! and arrow keys all work, so the on-screen keyboard can stay closed.

use std::io::{self, Write};
use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use ratatui::Frame;

mod chips;

pub(super) use chips::{remove_picture, Chips, Picture};

use super::{agent_name, dot, pack, Action, Activity, Board, OverviewRow, DOT, NO_AGENT};
use crate::render::git_cell;

/// Narrower screens get this layout. A phone in portrait is 57 columns.
pub(super) const BELOW_WIDTH: u16 = 80;

/// Lower screens, such as a phone with its keyboard open, get a layout with less space.
const TALL: u16 = 40;

const NEEDS_YOU: &str = "Needs you";
const IN_PROGRESS: &str = "In progress";
const READY: &str = "Ready";

/// What a tap on part of the screen does.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Target {
    Card(String),
    Button(usize),
    Idea,
    AgentMenu,
    Agent(usize),
    /// Open the other issues.
    Others,
    /// Return from them.
    Back,
}

/// Width of each header control including its outline.
pub(super) const CONTROL_WIDTH: u16 = 10;

pub(super) type Hits = Vec<(Rect, Target)>;

/// What was drawn, besides the cells.
#[derive(Default)]
pub(super) struct Drawn {
    pub(super) hits: Hits,
    /// The labels, where the terminal can show pictures.
    pub(super) chips: Option<Picture>,
    /// How far the details are scrolled, if they are open.
    pub(super) scroll: Option<u16>,
}

pub(super) type CardLines<'a> = Vec<(Line<'a>, Option<&'a str>)>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Button {
    Go,
    Start,
    Refine,
    Issue,
}

impl Board {
    /// Put what the operator can act on before the other statuses. Without a configured
    /// start the statuses mean nothing to us, so only what needs the operator moves.
    /// With one, the statuses that lead up to ready come closest first.
    pub(super) fn phone_groups<'a>(
        &self,
        mut columns: Vec<(&'a str, Vec<usize>)>,
    ) -> Vec<(&'a str, Vec<usize>)> {
        let mut groups: Vec<(&str, Vec<usize>)> = vec![(NEEDS_YOU, vec![])];
        let start = <&[String; 2]>::try_from(self.first.as_slice()).ok();
        if let Some([_, ready]) = start {
            let before = columns.iter().position(|(status, _)| status == ready);
            columns[..before.unwrap_or(0)].reverse();
            groups.extend([IN_PROGRESS, READY].map(|name| (name, vec![])));
        }
        for (status, rows) in columns {
            let (attention, rest): (Vec<_>, Vec<_>) = rows
                .into_iter()
                .partition(|&i| self.needs_attention(&self.rows[i]));
            groups[0].1.extend(attention);
            let Some([claimed, ready]) = start else {
                groups.push((status, rest));
                continue;
            };
            let mut others = vec![];
            for i in rest {
                let key = &self.rows[i].issue.key;
                let started = self.agents.contains_key(key) || self.refining.contains_key(key);
                match status {
                    _ if started || status == claimed => groups[1].1.push(i),
                    _ if status == ready => groups[2].1.push(i),
                    _ => others.push(i),
                }
            }
            groups.push((status, others));
        }
        groups.retain(|(_, rows)| !rows.is_empty());
        groups
    }

    /// The three statuses that lead up to ready have a color, by how close they are.
    fn color_before_ready(&self, status: &str) -> Option<Color> {
        let ready = self.first.get(1)?;
        let before = self.states.iter().position(|s| s == ready)?;
        let mut closest = self.states[..before].iter().rev();
        let distance = closest.position(|s| s == status)?;
        let colors = [Color::Cyan, Color::Yellow, Color::Magenta];
        colors.get(distance).copied()
    }

    /// The issue that the buttons are for.
    fn shown_row(&self) -> Option<&OverviewRow> {
        if self.others.open {
            self.selected_other()
        } else {
            self.selected_row()
        }
    }

    pub(super) fn buttons(&self) -> Vec<(String, Button)> {
        let Some(row) = self.shown_row() else {
            return vec![];
        };
        let mut buttons = vec![];
        let key = &row.issue.key;
        let started = agent_name(row);
        let status = Some(&row.issue.local_status);
        let or_confirm = |label: String| {
            if self.armed.as_ref() == Some(key) {
                "Tap to confirm".to_owned()
            } else {
                label
            }
        };
        match (self.agents.get(key), &self.starter) {
            (Some(Activity::Disconnected), Some(_))
                if self.can_reopen(key, &row.issue.local_status) =>
            {
                buttons.push((or_confirm(format!("Reopen {started}")), Button::Start));
            }
            (Some(Activity::Disconnected), _) => {}
            (Some(_), _) => buttons.push((format!("Go to {started}"), Button::Go)),
            (None, Some(agent)) if self.first.get(1) == status => {
                buttons.push((or_confirm(format!("Start {agent}")), Button::Start));
            }
            _ => {}
        }
        let refinable = if self.others.open {
            !self.refinable.is_empty()
        } else {
            self.refinable.contains(&row.issue.local_status)
        };
        if self.refining.contains_key(key) {
            buttons.push(("Go to refining".to_owned(), Button::Refine));
        } else if !self.agents.contains_key(key) && refinable {
            match &self.starter {
                Some(agent) if buttons.is_empty() => {
                    buttons.push((format!("Refine with {agent}"), Button::Refine));
                }
                _ => buttons.push(("Refine".to_owned(), Button::Refine)),
            }
        }
        if let Some(url) = web_page(row) {
            let github = self.others.open && url.starts_with("https://github.com/");
            let site = if github { "GitHub ↗" } else { "Issue ↗" };
            buttons.push((site.to_owned(), Button::Issue));
        }
        buttons
    }

    /// `armed` is the issue whose start was waiting for this second press.
    pub(super) fn press(&mut self, button: Button, armed: Option<String>) -> Action {
        let Some(key) = self.shown_row().map(|row| row.issue.key.clone()) else {
            return Action::None;
        };
        match button {
            Button::Go => Action::Focus(key),
            // One tap: it claims nothing, and closing its pane undoes it.
            Button::Refine => Action::Refine(Some(key)),
            Button::Start if self.already_running(&key) => Action::None,
            Button::Start if self.cannot_reopen(&key) => Action::None,
            Button::Start if armed.as_ref() == Some(&key) => Action::Start(key),
            Button::Start => {
                // One stray tap must not start an agent.
                let what = if self.reopens(&key) {
                    "reopen"
                } else {
                    "start"
                };
                self.notice = Some(format!("press again to {what} {key}"));
                self.armed = Some(key);
                Action::None
            }
            Button::Issue => {
                let url = self.shown_row().and_then(web_page);
                url.map_or(Action::None, |url| Action::Open(url.to_owned()))
            }
        }
    }

    fn can_reopen(&self, key: &str, status: &str) -> bool {
        self.first.first().is_some_and(|s| s == status)
            || (self.first.get(1).is_some_and(|s| s == status) && self.requeued.contains_key(key))
    }

    /// Whether the agent is gone and its issue has moved on. Says so, because asking to press
    /// again would only lead to a refusal.
    fn cannot_reopen(&mut self, key: &str) -> bool {
        let (Some(claimed), Some(row)) = (self.first.first(), self.selected_row()) else {
            return false;
        };
        let status = &row.issue.local_status;
        let gone = self.agents.get(key) == Some(&Activity::Disconnected);
        if !gone || self.can_reopen(key, status) {
            return false;
        }
        if self.first.get(1) == Some(status) {
            self.notice = Some(format!("Sync to check whether {key} can be reclaimed"));
            return true;
        }
        self.notice = Some(format!(
            "{key} is '{status}'; only '{claimed}' issues can be reopened"
        ));
        true
    }

    /// Any input cancels a start that waits for its second press.
    pub(super) fn disarm(&mut self) -> Option<String> {
        let armed = self.armed.take();
        if armed.is_some() {
            self.notice = None;
        }
        armed
    }

    /// `None` leaves the key to the board's common keys.
    pub(super) fn on_phone_key(&mut self, code: KeyCode) -> Option<Action> {
        if let Some(i) = self.agent_menu.take() {
            match code {
                KeyCode::Up => self.agent_menu = Some(i.saturating_sub(1)),
                KeyCode::Down => self.agent_menu = Some((i + 1).min(self.starters.len() - 1)),
                KeyCode::Enter => self.starter = Some(self.starters[i].clone()),
                KeyCode::Esc => {}
                KeyCode::Char('t' | 'q' | 'c') => return None,
                _ => self.agent_menu = Some(i),
            }
            return Some(Action::None);
        }
        let armed = self.disarm();
        let buttons = self.buttons();
        let last = buttons.len().saturating_sub(1);
        self.focus = self.focus.min(last);
        match code {
            // These never press a button: a held arrow key repeats.
            KeyCode::Left => self.focus = self.focus.saturating_sub(1),
            KeyCode::Right => self.focus = (self.focus + 1).min(last),
            KeyCode::Enter => {
                let (_, button) = buttons.get(self.focus)?;
                return Some(self.press(*button, armed));
            }
            KeyCode::Char('s') => return Some(self.press(Button::Start, armed)),
            KeyCode::Up | KeyCode::Down | KeyCode::Char('a') => {
                self.focus = 0;
                return None;
            }
            _ => return None,
        }
        Some(Action::None)
    }

    pub(super) fn on_mouse(&mut self, event: MouseEvent, hits: &Hits) -> Action {
        if event.kind != MouseEventKind::Moved {
            self.forget_opened();
        }
        let step = match event.kind {
            MouseEventKind::ScrollUp => KeyCode::Up,
            MouseEventKind::ScrollDown => KeyCode::Down,
            MouseEventKind::Down(MouseButton::Left) => {
                let armed = self.disarm();
                let at = (event.column, event.row).into();
                match hits.iter().find(|(area, _)| area.contains(at)) {
                    Some((_, Target::Card(key))) if self.others.open => self.select_other(key),
                    Some((_, Target::Card(key))) => {
                        if self.rows.iter().any(|row| row.issue.key == *key) {
                            self.selected = Some(key.clone());
                            self.focus = 0;
                        } else {
                            self.open_others();
                            self.select_other(key);
                        }
                    }
                    Some((_, Target::Others)) => self.open_others(),
                    Some((_, Target::Back)) => self.close_others(),
                    Some((_, Target::Button(n))) => {
                        self.focus = *n;
                        if let Some(&(_, button)) = self.buttons().get(*n) {
                            return self.press(button, armed);
                        }
                    }
                    Some((_, Target::Idea)) => return Action::Refine(None),
                    Some((_, Target::AgentMenu)) => {
                        self.agent_menu = Some(self.starter_index().unwrap_or(0));
                    }
                    Some((_, Target::Agent(i))) => {
                        self.starter = Some(self.starters[*i].clone());
                        self.agent_menu = None;
                    }
                    None => self.agent_menu = None,
                }
                return Action::None;
            }
            _ => return Action::None,
        };
        if self.agent_menu.is_some() {
            return self.on_phone_key(step).unwrap_or(Action::None);
        }
        if self.others.open {
            return self.on_others_key(step).unwrap_or(Action::None);
        }
        self.disarm();
        self.focus = 0;
        self.move_selection(step);
        Action::None
    }

    pub(super) fn draw_phone(&self, frame: &mut Frame) -> Drawn {
        let mut drawn = self.phone_content(frame);
        if let Some(cursor) = self.agent_menu {
            let Some(&(button, _)) = drawn.hits.iter().find(|(_, t)| *t == Target::AgentMenu)
            else {
                return drawn;
            };
            // Only choices receive taps while the menu covers the board.
            drawn.hits.clear();
            let area = frame.area();
            let rows = usize::from(area.bottom().saturating_sub(button.bottom()));
            let first = (cursor + 1).saturating_sub(rows);
            let width = self
                .starters
                .iter()
                .map(|a| Line::from(a.as_str()).width() + 4)
                .max()
                .unwrap_or_default();
            let width = width.max(12).min(area.width.into()) as u16;
            let x = button.right().saturating_sub(width);
            for (y, i) in (button.bottom()..area.bottom()).zip(first..self.starters.len()) {
                let agent = &self.starters[i];
                let rect = Rect::new(x, y, width, 1);
                let mark = if Some(agent) == self.starter.as_ref() {
                    "✓"
                } else {
                    " "
                };
                let line = Paragraph::new(format!(" {mark} {agent}"));
                let line = if cursor == i {
                    line.bold().reversed()
                } else {
                    line.white().on_dark_gray()
                };
                frame.render_widget(ratatui::widgets::Clear, rect);
                frame.render_widget(line, rect);
                drawn.hits.push((rect, Target::Agent(i)));
            }
        }
        drawn
    }

    fn phone_content(&self, frame: &mut Frame) -> Drawn {
        let area = frame.area();
        let width = usize::from(area.width);
        let mut controls = vec![];
        if let Some(agent) = self.starter.as_ref().filter(|_| !self.starters.is_empty()) {
            let menu = self.starters.len() > 1 || self.starter_index().is_none();
            let suffix = if menu { " ▾" } else { "" };
            let limit = (width / 3).max(CONTROL_WIDTH.into()) - 2;
            let label = format!(
                "{}{suffix}",
                clip(agent, limit - Line::from(suffix).width())
            );
            let size = CONTROL_WIDTH.max(Line::from(label.as_str()).width() as u16 + 2);
            controls.push((label, menu.then_some(Target::AgentMenu), size));
        }
        if self.ideas {
            controls.push(("+ Idea".to_owned(), Some(Target::Idea), CONTROL_WIDTH));
        }
        let beside = area.width.saturating_sub(
            controls.iter().map(|c| c.2).sum::<u16>() + u16::from(!controls.is_empty()),
        );
        let mut lines = vec![self.counts()];
        if let Some(m) = self.error.as_ref().or(self.notice.as_ref()) {
            let color = if self.error.is_some() {
                Color::Red
            } else {
                Color::Reset
            };
            lines.extend(
                pack(&m.replace('\n', " "), " ", beside.into())
                    .into_iter()
                    .map(|l| Line::from(l).bold().fg(color)),
            );
        } else {
            lines.push(Line::from(self.sync_state()).dim());
        }
        lines.extend(self.news().map(|news| Line::from(news.to_owned()).dim()));
        let lines = Paragraph::new(lines).wrap(Wrap { trim: true });
        let header = lines.line_count(beside.max(1)).min(8) as u16;
        let tall = area.height >= TALL;
        let chips = match self.selected_row() {
            Some(row) if tall => Some(Chips::new(row, width, 2)),
            _ => None,
        };
        let git = self.selected_row().filter(|row| row.git.is_some());
        let git = git.map(|row| git_cell(&row.git));
        let git = git.filter(|git| git != "clean");
        let button = if area.height >= 20 { 3 } else { 1 };
        // A rule and the facts. Tall buttons start half a row down, which is their margin.
        let facts = chips
            .as_ref()
            .map_or(1, |chips| chips.rows() + u16::from(git.is_some()));
        let margin = u16::from(button == 1);
        let bar = 1 + facts + margin + button;
        let header = header.max(if controls.is_empty() { 0 } else { button });
        let others = match (self.others.configured, tall) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 3,
        };
        let [header, list, others, bar] = Layout::vertical([
            Constraint::Length(header),
            Constraint::Min(0),
            Constraint::Length(others),
            Constraint::Length(bar),
        ])
        .areas(area);

        let mut hits = vec![];
        frame.render_widget(
            lines,
            Rect {
                width: beside,
                ..header
            },
        );
        let mut x = header.right();
        for (label, target, size) in controls.into_iter().rev() {
            x = x.saturating_sub(size);
            let rect = Rect::new(
                x,
                header.y,
                size.min(header.width),
                button.min(header.height),
            );
            let mut text = Paragraph::new(label).centered();
            if rect.height == 3 {
                text = text.block(Block::bordered().border_type(BorderType::Rounded));
            }
            frame.render_widget(text, rect);
            hits.extend(target.map(|t| (rect, t)));
        }
        if self.rows.is_empty() {
            self.draw_columns(frame, list);
        }

        let (lines, selected) = self.group_lines(width);
        hits.extend(draw_list(frame, list, lines, selected));
        if self.others.configured {
            let mut text = Paragraph::new(Line::from_iter([self.others_label(), " ›".into()]));
            if others.height == 3 {
                let block = Block::bordered().border_type(BorderType::Rounded);
                text = text.centered().block(block);
            }
            frame.render_widget(text, others);
            hits.push((others, Target::Others));
        }
        let Some(row) = self.selected_row() else {
            return Drawn {
                hits,
                ..Default::default()
            };
        };
        let title = format!("─ {} {} ", row.issue.key, row.issue.local_status);
        let rule = "─".repeat(width.saturating_sub(title.chars().count()));
        let mut lines = vec![Line::from(title + &rule).dim()];
        // On a tall screen the chips have their own rows, else they follow the git status.
        let (chips, at) = match chips {
            Some(chips) => (chips, (0, 1 + u16::from(git.is_some()))),
            None => {
                let left = git.as_ref().map_or(0, |git| Line::raw(git).width() + 2);
                let left = left.min(width);
                (Chips::new(row, width - left, 1), (left as u16, 1))
            }
        };
        let picture = self.chips_picture(&chips, (bar.x + at.0, bar.y + at.1), area);
        let mut chips = chips.lines(picture.is_some());
        if let Some(git) = git {
            if tall {
                lines.push(git.into());
            } else {
                chips[0].spans.insert(0, (git + "  ").into());
            }
        }
        lines.extend(chips);
        frame.render_widget(Paragraph::new(lines), bar);

        let row = Rect {
            y: bar.bottom().saturating_sub(button),
            height: button.min(bar.height),
            ..bar
        };
        hits.extend(self.draw_buttons(frame, row));
        Drawn {
            hits,
            chips: picture,
            scroll: None,
        }
    }

    /// The chips as a picture at a position on the screen, if the terminal can show it.
    pub(super) fn chips_picture(
        &self,
        chips: &Chips,
        (x, y): (u16, u16),
        screen: Rect,
    ) -> Option<Picture> {
        let picture = chips
            .clone()
            .picture(x, y, self.cell?, screen.height >= TALL)?;
        // Never draw outside a screen too small for all of this.
        (screen.intersection(picture.area) == picture.area).then_some(picture)
    }

    /// The buttons of the shown issue side by side. They have an outline in three rows.
    pub(super) fn draw_buttons(&self, frame: &mut Frame, row: Rect) -> Hits {
        let mut hits = vec![];
        let button = row.height;
        let buttons = self.buttons();
        // The same width whatever is beside it, so the link always covers the same cells.
        let widths = buttons.iter().map(|(_, button)| match button {
            Button::Issue if buttons.len() > 1 => Constraint::Length(15),
            _ => Constraint::Fill(1),
        });
        let cells = Layout::horizontal(widths).split(row);
        for (n, (label, action)) in buttons.iter().enumerate() {
            let focused = n == self.focus.min(buttons.len() - 1);
            let room = cells[n]
                .width
                .saturating_sub(if button == 3 { 2 } else { 0 });
            let label = if *action == Button::Start
                && Line::from(label.as_str()).width() > usize::from(room)
            {
                if self.armed == self.selected {
                    "Confirm"
                } else {
                    // Keep the verb (Start or Reopen) when the agent name won't fit.
                    label
                        .split_once(' ')
                        .map_or(label.as_str(), |(verb, _)| verb)
                }
            } else {
                label.as_str()
            };
            let mut text = Paragraph::new(label).centered();
            if focused {
                text = text.style(Style::new().bold().reversed());
            }
            if button == 3 {
                // The focused button is as large as the outline of the others.
                let block = if focused {
                    let edge = Style::new().not_reversed();
                    Block::bordered()
                        .border_type(BorderType::QuadrantInside)
                        .border_style(edge)
                } else {
                    Block::bordered().border_type(BorderType::Rounded)
                };
                text = text.block(block);
            }
            frame.render_widget(text, cells[n]);
            hits.push((cells[n], Target::Button(n)));
        }
        hits
    }

    fn counts(&self) -> Line<'static> {
        let columns = self.columns();
        let count = |name| {
            let group = columns.iter().find(|(n, _)| *n == name);
            group.map_or(0, |(_, rows)| rows.len())
        };
        let waiting = count(NEEDS_YOU) + self.others_waiting();
        let needs_you = format!("{waiting} need you");
        let rest = if self.first.is_empty() {
            format!("   {} issue(s)", self.issues())
        } else {
            let (busy, ready) = (count(IN_PROGRESS), count(READY));
            format!("   {busy} in progress   {ready} ready")
        };
        let needs_you = match waiting {
            0 => needs_you.into(),
            _ => needs_you.bold().fg(Color::Red),
        };
        vec![needs_you, rest.into()].into()
    }

    /// The whole list, with the issue each line belongs to, and the selected lines.
    fn group_lines(&self, width: usize) -> (CardLines<'_>, Range<usize>) {
        let mut lines: CardLines = vec![];
        let mut selected = 0..0;
        let mut columns = self.columns();
        // Those without a card wait here too. A tap shows them in their own list.
        let mut waiting = self.others();
        waiting.retain(|row| self.needs_attention(row));
        if !waiting.is_empty() && columns.first().is_none_or(|(name, _)| *name != NEEDS_YOU) {
            columns.insert(0, (NEEDS_YOU, vec![]));
        }
        for (name, rows) in columns {
            let color = match name {
                NEEDS_YOU => Color::Red,
                IN_PROGRESS => Color::Blue,
                READY => Color::Green,
                _ => self.color_before_ready(name).unwrap_or(Color::Reset),
            };
            let title = heading(name);
            let rule = "─".repeat(width.saturating_sub(title.chars().count() + 1));
            let heading = vec![title.bold().fg(color), format!(" {rule}").dim()];
            lines.push((heading.into(), None));
            for row in rows.into_iter().map(|i| &self.rows[i]) {
                let key = row.issue.key.as_str();
                let current = self.selected.as_deref() == Some(key);
                let edge = || Span::from(if current { "▌ " } else { "  " }).fg(color);
                let from = lines.len();
                let mut first = vec![edge(), key.bold()];
                let agent = self.agent_state(row);
                let agent = Some(agent.as_str()).filter(|a| *a != NO_AGENT);
                let notes: Vec<&str> = agent.into_iter().chain(self.warnings(row)).collect();
                let notes = format!("  {}", notes.join(", "));
                first.push(if name == NEEDS_YOU {
                    notes.fg(color)
                } else {
                    notes.dim()
                });
                lines.push((first.into(), Some(key)));
                if let Some(review) = self.reviews.get(key) {
                    let mut dot = dot(review);
                    let text = match dot {
                        Some(_) => format!("{DOT} {}", review.text),
                        None => review.text.clone(),
                    };
                    for text in pack(&text, " ", width.saturating_sub(2)) {
                        // Only the first line starts with the dot.
                        let dot = dot.take().map(|color| DOT.fg(color));
                        let text = match dot {
                            Some(_) => text.trim_start_matches(DOT).to_owned(),
                            None => text,
                        };
                        let text = Span::from(text);
                        let text = if self.review_needs_operator(key) {
                            text.fg(color)
                        } else {
                            text.dim()
                        };
                        let line = [edge()].into_iter().chain(dot).chain([text]);
                        lines.push((Line::from_iter(line), Some(key)));
                    }
                }
                if let Some(blocked) = self.cleanup_blocked(key) {
                    for text in pack(&blocked, " ", width.saturating_sub(2)) {
                        lines.push((vec![edge(), text.fg(color)].into(), Some(key)));
                    }
                }
                for text in pack(&row.issue.summary, " ", width.saturating_sub(2)) {
                    lines.push((vec![edge(), text.into()].into(), Some(key)));
                }
                for text in self.wait_lines(row, width.saturating_sub(2)) {
                    lines.push((vec![edge(), text.dim()].into(), Some(key)));
                }
                if current {
                    selected = from..lines.len();
                    for (line, _) in &mut lines[from..] {
                        line.style = line.style.bold();
                    }
                }
                lines.push((Line::default(), None));
            }
            if name == NEEDS_YOU {
                for row in std::mem::take(&mut waiting) {
                    let key = Some(row.issue.key.as_str());
                    let state = format!("  {}", self.agent_state(row));
                    let first = vec!["  ".into(), row.issue.key.as_str().bold(), state.fg(color)];
                    lines.push((first.into(), key));
                    for text in pack(&row.issue.summary, " ", width.saturating_sub(2)) {
                        lines.push((format!("  {text}").into(), key));
                    }
                    lines.push((Line::default(), None));
                }
            }
        }
        (lines, selected)
    }

    /// The Issue button's place on screen and the page it leads to.
    pub(super) fn issue_link(&self, hits: &Hits) -> Option<(Rect, &str)> {
        let buttons = self.buttons();
        let n = buttons.iter().position(|(_, b)| *b == Button::Issue)?;
        let (area, _) = hits.iter().find(|(_, t)| *t == Target::Button(n))?;
        Some((*area, web_page(self.shown_row()?)?))
    }
}

/// Draw the part of a list that has the selected lines.
pub(super) fn draw_list(
    frame: &mut Frame,
    area: Rect,
    mut lines: CardLines,
    selected: Range<usize>,
) -> Hits {
    let height = usize::from(area.height);
    // Keep the start of the next issue in view while scrolling.
    let top = (selected.end + 2)
        .min(lines.len())
        .saturating_sub(height)
        .min(selected.start);
    let mut hits = vec![];
    for (y, (line, key)) in (area.top()..).zip(lines.drain(top..).take(height)) {
        let row = Rect {
            y,
            height: 1,
            ..area
        };
        frame.render_widget(line, row);
        hits.extend(key.map(|key| (row, Target::Card(key.to_owned()))));
    }
    hits
}

/// The issue's page. It ends up in an escape sequence, so nothing but a plain web
/// address may pass.
fn web_page(row: &OverviewRow) -> Option<&str> {
    let url = row.issue.url.as_deref()?;
    let web = url.starts_with("https://") || url.starts_with("http://");
    (web && url.chars().all(|c| c.is_ascii_graphic())).then_some(url)
}

/// Write the cells of `area` again as a native terminal link (OSC 8), which Ratatui
/// does not support. A phone opens it itself, in the app that handles the address.
pub(super) fn write_link(
    out: &mut impl Write,
    buffer: &Buffer,
    area: Rect,
    url: &str,
) -> io::Result<()> {
    write!(out, "\x1b7")?;
    for y in area.top()..area.bottom() {
        let (row, column) = (y + 1, area.x + 1);
        write!(out, "\x1b[{row};{column}H\x1b]8;;{url}\x1b\\")?;
        for x in area.left()..area.right() {
            let cell = &buffer[(x, y)];
            let focused = cell.modifier.contains(Modifier::REVERSED);
            let style = if focused { "0;1;7" } else { "0" };
            write!(out, "\x1b[{style}m{}", cell.symbol())?;
        }
        write!(out, "\x1b]8;;\x1b\\\x1b[0m")?;
    }
    write!(out, "\x1b8")?;
    out.flush()
}

fn clip(text: &str, width: usize) -> String {
    if Line::from(text).width() <= width {
        return text.to_owned();
    }
    let mut start: String = text.chars().take(width.saturating_sub(1)).collect();
    while !start.is_empty() && Line::from(start.as_str()).width() >= width {
        start.pop();
    }
    format!("{}…", start.trim_end())
}

/// A group's name as a heading: `needs-decision` becomes `Needs decision`.
fn heading(name: &str) -> String {
    let mut letters = name.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect::<String>().replace('-', " ")
}

#[cfg(test)]
mod snapshots;
#[cfg(test)]
mod tests;
