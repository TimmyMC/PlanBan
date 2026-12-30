//! The open issues that are not on the board, such as those created with the wrong labels.
//! They fill the screen, on a phone and on a computer alike.

use std::ops::Range;

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Paragraph, Wrap};
use ratatui::Frame;

use super::phone::{draw_list, CardLines, Chips, Drawn, Target, CONTROL_WIDTH};
use super::{pack, Action, Board, OverviewRow};

/// On a wide screen the buttons stay together.
const BUTTONS_WIDTH: u16 = 60;

#[derive(Default)]
pub(super) struct Others {
    /// Whether the tracker reports such issues.
    pub(super) configured: bool,
    /// Those of the last sync that succeeded, newest first. Some may be on the board after all,
    /// because of work on this machine.
    pub(super) rows: Option<Vec<OverviewRow>>,
    pub(super) open: bool,
    /// The selected issue, and where it was. Once it is gone, the one in its place is selected.
    pub(super) selected: Option<(String, usize)>,
}

impl Board {
    /// The open issues without a card.
    pub(super) fn others(&self) -> Vec<&OverviewRow> {
        let has_card = |key: &str| self.rows.iter().any(|row| row.issue.key == key);
        let others = self.others.rows.iter().flatten();
        others.filter(|row| !has_card(&row.issue.key)).collect()
    }

    pub(super) fn is_other(&self, key: &str) -> bool {
        self.others().iter().any(|row| row.issue.key == key)
    }

    fn other_index(&self, others: &[&OverviewRow]) -> usize {
        let Some((key, before)) = &self.others.selected else {
            return 0;
        };
        let now = others.iter().position(|row| row.issue.key == *key);
        now.unwrap_or(*before).min(others.len().saturating_sub(1))
    }

    pub(super) fn selected_other(&self) -> Option<&OverviewRow> {
        let others = self.others();
        others.get(self.other_index(&others)).copied()
    }

    pub(super) fn select_other(&mut self, key: &str) {
        let index = self.others().iter().position(|row| row.issue.key == key);
        self.others.selected = index.map(|index| (key.to_owned(), index));
        self.focus = 0;
    }

    /// Hold on to the issue that is shown, so that newer ones above it can't take its place.
    pub(super) fn pin_other(&mut self) {
        let others = self.others();
        let index = self.other_index(&others);
        self.others.selected = others.get(index).map(|row| (row.issue.key.clone(), index));
    }

    /// How many have a refining session that needs the operator.
    pub(super) fn others_waiting(&self) -> usize {
        let others = self.others().into_iter();
        others.filter(|row| self.needs_attention(row)).count()
    }

    /// Starts at one that needs the operator, if any, because its `!` led here. The board keeps
    /// its own selection, so closing them returns to it.
    pub(super) fn open_others(&mut self) {
        self.disarm();
        self.agent_menu = None;
        self.focus = 0;
        self.others.open = true;
        self.pin_other();
        let shown = self.selected_other();
        if !shown.is_some_and(|row| self.needs_attention(row)) {
            let others = self.others();
            let waiting = others.iter().find(|row| self.needs_attention(row));
            if let Some(key) = waiting.map(|row| row.issue.key.clone()) {
                self.select_other(&key);
            }
        }
    }

    pub(super) fn close_others(&mut self) {
        self.focus = 0;
        self.others.open = false;
    }

    /// `None` leaves the key to the board. Those that act on its selected issue do nothing here.
    pub(super) fn on_others_key(&mut self, code: KeyCode) -> Option<Action> {
        let buttons = self.buttons();
        let last = buttons.len().saturating_sub(1);
        self.focus = self.focus.min(last);
        match code {
            KeyCode::Esc | KeyCode::Backspace | KeyCode::Char('o') => self.close_others(),
            KeyCode::Up | KeyCode::Down => {
                let others = self.others();
                let index = self.other_index(&others);
                let to = if code == KeyCode::Up {
                    index.saturating_sub(1)
                } else {
                    index + 1
                };
                let key = others.get(to).map(|row| row.issue.key.clone());
                if let Some(key) = key {
                    self.select_other(&key);
                }
            }
            KeyCode::Left => self.focus = self.focus.saturating_sub(1),
            KeyCode::Right => self.focus = (self.focus + 1).min(last),
            KeyCode::Enter => {
                let &(_, button) = buttons.get(self.focus)?;
                return Some(self.press(button, None));
            }
            KeyCode::Char('f' | 'g') => {
                let key = self.selected_other()?.issue.key.clone();
                if code == KeyCode::Char('f') || self.refining.contains_key(&key) {
                    return Some(Action::Refine(Some(key)));
                }
            }
            // The button names the agent, unless the issue is being refined already.
            KeyCode::Char('t')
                if self
                    .selected_other()
                    .is_none_or(|row| self.refining.contains_key(&row.issue.key)) => {}
            KeyCode::Char('a' | 'c' | 'q' | 'r' | 't') => return None,
            _ => {}
        }
        Some(Action::None)
    }

    /// The name of the view with how many issues it has. It never passes a guess for a count.
    pub(super) fn others_label(&self) -> Span<'static> {
        let others = self.others();
        let count = others.len();
        let count = match &self.others.rows {
            None if self.syncing => "…".to_owned(),
            None => "unknown".to_owned(),
            Some(_) if !self.fresh => format!("{count}, out of date"),
            Some(_) if self.skipped > 0 => format!("{count}, incomplete"),
            Some(_) => count.to_string(),
        };
        let label = format!("Other issues ({count})");
        // A phone lists them under "Needs you" instead.
        if self.others_waiting() > 0 && !self.narrow {
            return format!("! {label}").fg(Color::Yellow);
        }
        label.into()
    }

    /// What to say above the list, with news about Clabby last.
    fn others_message(&self) -> Line<'static> {
        let news = self.news().map(|news| news.to_owned().dim());
        match (self.others_state(), news) {
            (Some(state), Some(news)) => {
                let mut line = state;
                line.extend([" | ".dim(), news]);
                line
            }
            (Some(state), None) => state,
            (None, Some(news)) => news.into(),
            (None, None) => Line::from("Open, but not on the board").dim(),
        }
    }

    /// What there is to say about the list as a whole, with an error first.
    fn others_state(&self) -> Option<Line<'static>> {
        if let Some(error) = &self.error {
            return Some(Line::from(error.replace('\n', " ")).fg(Color::Red));
        }
        if let Some(notice) = &self.notice {
            return Some(Line::from(notice.replace('\n', " ")).bold());
        }
        if self.syncing {
            return Some(Line::from("Syncing…").dim());
        }
        if self.skipped > 0 {
            let skipped = format!("{} could not be read, so some may be missing", self.skipped);
            return Some(Line::from(skipped).fg(Color::Yellow));
        }
        None
    }

    fn no_others(&self) -> &'static str {
        match &self.others.rows {
            None if self.syncing => "Loading…",
            None => "They could not be loaded. Press r to try again.",
            Some(_) if self.fresh && self.skipped == 0 => "Every open issue is on the board.",
            Some(_) => "None are known, but some may be missing. Press r to try again.",
        }
    }

    pub(super) fn draw_others(&self, frame: &mut Frame) -> Drawn {
        let area = frame.area();
        let button = if area.height >= 20 { 3 } else { 1 };
        let row = self.selected_other();
        let help = if self.narrow {
            vec![]
        } else {
            let help = "Esc back  ↑↓ move  ←→ Enter choose  f refine  t agent  r refresh  q quit";
            pack(help, "  ", area.width.into())
        };
        // Only the phone layout reads the mouse, and the help shows the key.
        let back = if self.narrow { CONTROL_WIDTH + 1 } else { 0 };
        let title = Paragraph::new(vec![
            Line::from(self.others_label()).bold(),
            self.others_message(),
        ]);
        let title = title.wrap(Wrap { trim: true });
        let lines = title.line_count(area.width.saturating_sub(back).max(1));
        // Like below the board, the labels of the selected issue are above its buttons. They get
        // more room than there, because wrong ones are why it is here.
        let chips = row.map(|row| Chips::new(row, area.width.into(), (area.height / 3).max(1)));
        let facts = chips.as_ref().map_or(0, Chips::rows);
        let margin = u16::from(button == 1);
        let bar = if row.is_some() {
            1 + facts + margin + button
        } else {
            0
        };
        let [header, _, list, bar, footer] = Layout::vertical([
            Constraint::Length(button.max(lines.min(8) as u16)),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(bar),
            Constraint::Length(help.len() as u16),
        ])
        .areas(area);
        frame.render_widget(Text::from_iter(help), footer);

        let [left, right] =
            Layout::horizontal([Constraint::Length(back), Constraint::Min(0)]).areas(header);
        let left = Rect {
            width: left.width.min(CONTROL_WIDTH),
            height: left.height.min(button),
            ..left
        };
        let mut text = Paragraph::new("‹ Back").centered();
        if button == 3 {
            text = text.block(Block::bordered().border_type(BorderType::Rounded));
        }
        frame.render_widget(text, left);
        frame.render_widget(title, right);
        let mut hits = vec![(left, Target::Back)];

        let (Some(row), Some(chips)) = (row, chips) else {
            let text = Paragraph::new(self.no_others()).wrap(Wrap { trim: true });
            frame.render_widget(text, list);
            return Drawn {
                hits,
                ..Default::default()
            };
        };
        let (lines, selected) = self.other_lines(&row.issue.key, list.width.into());
        hits.extend(draw_list(frame, list, lines, selected));
        let [rule, labels, _, buttons] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(facts),
            Constraint::Length(margin),
            Constraint::Min(0),
        ])
        .areas(bar);
        let picture = self.chips_picture(&chips, (labels.x, labels.y), area);
        let text = if row.issue.labels.is_empty() {
            Text::from("no labels".dim())
        } else {
            chips.lines(picture.is_some()).into()
        };
        frame.render_widget(text, labels);
        let title = format!("─ {} ", row.issue.key);
        let rest = usize::from(rule.width).saturating_sub(title.chars().count());
        frame.render_widget(Line::from(title + &"─".repeat(rest)).dim(), rule);
        let buttons = Rect {
            width: buttons.width.min(BUTTONS_WIDTH),
            ..buttons
        };
        hits.extend(self.draw_buttons(frame, buttons));
        Drawn {
            hits,
            chips: picture,
            ..Default::default()
        }
    }

    /// The whole list, with the issue each line belongs to, and the lines of the `selected` one.
    fn other_lines(&self, selected: &str, width: usize) -> (CardLines<'_>, Range<usize>) {
        let mut lines: CardLines = vec![];
        let mut range = 0..0;
        let room = width.saturating_sub(2);
        for row in self.others() {
            let key = row.issue.key.as_str();
            let current = key == selected;
            let edge = || Span::from(if current { "▌ " } else { "  " });
            let from = lines.len();
            let mut first = vec![edge(), key.bold()];
            // Marked like on the board of this width.
            let waits = self.needs_attention(row);
            if waits && !self.narrow {
                first[1] = format!("! {key}").bold().fg(Color::Yellow);
            }
            if self.refining.contains_key(key) {
                let state = format!("  {}", self.agent_state(row));
                first.push(if waits && self.narrow {
                    state.fg(Color::Red)
                } else {
                    state.dim()
                });
            }
            lines.push((first.into(), Some(key)));
            for text in pack(&row.issue.summary, " ", room) {
                lines.push((vec![edge(), text.into()].into(), Some(key)));
            }
            if current {
                range = from..lines.len();
                for (line, _) in &mut lines[from..] {
                    line.style = Style::new().bold();
                }
            }
            lines.push((Line::default(), None));
        }
        (lines, range)
    }
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::Terminal;

    use super::super::tests::{board, press, row, screen};
    use super::super::{Activity, Synced, OPENED};
    use super::*;

    const PHONE: (u16, u16) = (57, 53);
    const SIZES: [(u16, u16); 3] = [PHONE, (57, 30), (130, 24)];

    /// The board with `count` others, B-1 to B-`count`, and one that also has a card.
    fn with_others(count: usize, narrow: bool) -> Board {
        let mut b = board();
        b.others.configured = true;
        b.refinable = vec!["To do".into()];
        b.starter = Some("codex".into());
        b.fresh = true;
        let mut others: Vec<_> = (1..=count).map(|n| row(&format!("B-{n}"), "")).collect();
        for other in &mut others {
            let key = &other.issue.key;
            other.issue.url = Some(format!("https://github.com/o/r/issues/{key}"));
            other.issue.labels = vec!["status:ready".into(), "status:blocked".into()];
        }
        others.push(row("A-2", ""));
        b.others.rows = Some(others);
        b.set_narrow(narrow);
        press(&mut b, KeyCode::Down); // to A-2
        b
    }

    fn mouse(b: &mut Board, kind: MouseEventKind, target: &Target) -> Action {
        let mut terminal = Terminal::new(TestBackend::new(PHONE.0, PHONE.1)).unwrap();
        let mut drawn = Drawn::default();
        terminal.draw(|f| drawn = b.draw(f)).unwrap();
        let hit = drawn.hits.iter().find(|(_, t)| t == target);
        let (area, _) = hit.unwrap_or_else(|| panic!("no {target:?}"));
        let event = MouseEvent {
            kind,
            column: area.x,
            row: area.y,
            modifiers: KeyModifiers::NONE,
        };
        b.on_mouse(event, &drawn.hits)
    }

    fn tap(b: &mut Board, target: &Target) -> Action {
        mouse(b, MouseEventKind::Down(MouseButton::Left), target)
    }

    #[test]
    fn they_open_from_below_the_board_and_leave_its_position_alone() {
        for (width, height) in SIZES {
            let mut b = with_others(2, width < 80);
            let s = screen(&b, width, height);
            let line = s.lines().position(|l| l.contains("Other issues (2)"));
            let last_card = s.lines().position(|l| l.contains("A-4")).unwrap();
            assert!(line.unwrap() > last_card, "{s}");
            for back in [KeyCode::Esc, KeyCode::Backspace, KeyCode::Char('o')] {
                press(&mut b, KeyCode::Char('o'));
                let open = screen(&b, width, height);
                assert_eq!(open.contains("‹ Back"), width < 80, "{open}");
                for text in [
                    "Other issues (2)",
                    "B-1",
                    "Summary of B-2",
                    "\u{e0b6}status:ready\u{e0b4} \u{e0b6}status:blocked\u{e0b4}",
                    "Refine with codex",
                    "GitHub ↗",
                ] {
                    assert!(open.contains(text), "missing {text}:\n{open}");
                }
                assert!(!open.contains("A-2"), "it has a card:\n{open}");
                press(&mut b, KeyCode::Down);
                press(&mut b, back);
                assert_eq!(screen(&b, width, height), s);
            }
        }
        // Without a source for them there is nothing to open.
        let mut b = board();
        press(&mut b, KeyCode::Char('o'));
        let s = screen(&b, 130, 20);
        assert!(!b.others.open && !s.contains("Other issues"), "{s}");
    }

    #[test]
    fn keys_act_on_the_selected_other_and_never_on_the_board_behind_it() {
        let mut b = with_others(3, false);
        press(&mut b, KeyCode::Char('o'));
        press(&mut b, KeyCode::Down);
        let refine = || Action::Refine(Some("B-2".into()));
        let open = || Action::Open("https://github.com/o/r/issues/B-2".into());
        assert_eq!(press(&mut b, KeyCode::Char('f')), refine());
        assert_eq!(press(&mut b, KeyCode::Enter), refine());
        press(&mut b, KeyCode::Right);
        assert_eq!(press(&mut b, KeyCode::Enter), open());
        for key in ['s', 'g', 'a'] {
            assert_eq!(press(&mut b, KeyCode::Char(key)), Action::None);
        }
        assert_eq!(b.selected.as_deref(), Some("A-2"));
        // Another agent shows in the button, so without one there the key does nothing.
        b.starters = vec!["codex".to_owned(), "claude".to_owned()];
        let shown = |b: &Board| screen(b, 130, 24).contains("Refine with claude");
        let before = shown(&b);
        press(&mut b, KeyCode::Char('t'));
        assert_ne!(shown(&b), before);
        let starter = b.starter.clone();
        b.refining = [("B-2".to_owned(), Activity::Working)].into();
        press(&mut b, KeyCode::Char('t'));
        assert_eq!(b.starter, starter);
        b.refining.clear();
        assert_eq!(press(&mut b, KeyCode::Char('r')), Action::Refresh);
        assert_eq!(press(&mut b, KeyCode::Char('q')), Action::Quit);

        // Once it moved to the board, the next one takes its place.
        assert!(b.is_other("B-2"));
        let mut rows = b.rows.clone();
        rows.push(row("B-2", "Refined"));
        b.set_rows(rows);
        assert!(!b.is_other("B-2"));
        assert_eq!(b.selected_other().unwrap().issue.key, "B-3");

        // A profile that can't refine still shows them.
        b.refinable.clear();
        let s = screen(&b, 130, 24);
        assert!(!s.contains("Refine with") && s.contains("GitHub ↗"), "{s}");
    }

    #[test]
    fn a_sync_never_changes_which_issue_is_shown() {
        let mut b = with_others(2, false);
        press(&mut b, KeyCode::Char('o'));
        press(&mut b, KeyCode::Right);
        let sync = |b: &mut Board, keys: &[&str]| {
            press(b, KeyCode::Char('r'));
            b.refresh(false);
            assert!(screen(b, 130, 24).contains("Syncing…"));
            b.finish_sync(Ok(Synced {
                synced_from: None,
                skipped: 0,
                rows: b.rows.clone(),
                others: keys.iter().map(|key| row(key, "").issue).collect(),
                open: Default::default(),
                released: Default::default(),
            }));
        };
        let shown = |b: &Board| b.selected_other().unwrap().issue.key.clone();
        sync(&mut b, &["B-9", "B-8", "B-1", "B-2"]);
        assert_eq!((shown(&b).as_str(), b.focus), ("B-1", 1));
        // Its place counts from the last sync.
        sync(&mut b, &["B-9", "B-8", "B-2"]);
        assert_eq!(shown(&b), "B-2");
        sync(&mut b, &[]);
        assert!(b.selected_other().is_none());
        assert_eq!(press(&mut b, KeyCode::Enter), Action::None);
    }

    #[test]
    fn a_phone_needs_only_taps_and_swipes() {
        let mut b = with_others(40, true);
        assert_eq!(tap(&mut b, &Target::Others), Action::None);
        tap(&mut b, &Target::Card("B-3".into()));
        let refine = Action::Refine(Some("B-3".into()));
        assert_eq!(tap(&mut b, &Target::Button(0)), refine);
        let open = Action::Open("https://github.com/o/r/issues/B-3".into());
        assert_eq!(tap(&mut b, &Target::Button(1)), open);
        for _ in 0..50 {
            mouse(&mut b, MouseEventKind::ScrollDown, &Target::Back);
        }
        let s = screen(&b, PHONE.0, PHONE.1);
        assert!(s.contains("▌ B-40") && !s.contains("B-3 "), "{s}");
        mouse(&mut b, MouseEventKind::ScrollUp, &Target::Back);
        assert_eq!(b.selected_other().unwrap().issue.key, "B-39");
        tap(&mut b, &Target::Back);
        assert!(!b.others.open);
        assert_eq!(b.selected.as_deref(), Some("A-2"));
    }

    #[test]
    fn only_a_complete_list_passes_for_one() {
        type Change = fn(&mut Board);
        let every = "Every open issue is on the board.";
        let cases: [(Change, &str, &str); 6] = [
            (|_| {}, "(0)", every),
            (|b| b.skipped = 2, "(0, incomplete)", "2 could not be read"),
            (|b| b.fresh = false, "(0, out of date)", "None are known"),
            (
                |b| b.finish_sync(Err(anyhow::anyhow!("offline"))),
                "(0, out of date)",
                "sync failed: offline",
            ),
            (
                |b| (b.others.rows, b.fresh, b.syncing) = (None, false, true),
                "(…)",
                "Loading…",
            ),
            (
                |b| (b.others.rows, b.fresh) = (None, false),
                "(unknown)",
                "They could not be loaded. Press r",
            ),
        ];
        for (change, count, text) in cases {
            for (width, height) in SIZES {
                let mut b = with_others(0, width < 80);
                change(&mut b);
                let label = format!("Other issues {count}");
                assert!(screen(&b, width, height).contains(&label), "{label}");
                press(&mut b, KeyCode::Char('o'));
                let s = screen(&b, width, height);
                assert!(s.contains(&label) && s.contains(text), "{label}:\n{s}");
                assert_eq!(s.contains(every), count == "(0)", "{s}");
            }
        }
    }

    #[test]
    fn a_question_from_refining_one_is_not_missed() {
        let mut b = with_others(2, false);
        press(&mut b, KeyCode::Char('a'));
        assert!(!b.others.open, "nothing needs attention");
        b.refining = [("B-2".to_owned(), Activity::NeedsPermission)].into();
        let s = screen(&b, 130, 24);
        assert!(s.contains("! Other issues (2)"), "{s}");
        assert!(s.contains("1 need attention"), "{s}");
        b.set_narrow(true);
        let s = screen(&b, 57, 30);
        assert!(s.contains("1 need you") && !s.contains("! Other"), "{s}");
        let line = |text| s.lines().position(|line| line.contains(text)).unwrap();
        assert_eq!(line("Needs you ─") + 1, line("B-2  refining, needs"), "{s}");
        // A tap there shows it with its buttons.
        tap(&mut b, &Target::Card("B-2".to_owned()));
        assert_eq!(b.selected_other().unwrap().issue.key, "B-2");
        press(&mut b, KeyCode::Up);
        tap(&mut b, &Target::Back);
        // The list opens at the issue that waits, wherever it was.
        tap(&mut b, &Target::Others);
        assert_eq!(b.selected_other().unwrap().issue.key, "B-2");
        press(&mut b, KeyCode::Up);
        tap(&mut b, &Target::Back);
        tap(&mut b, &Target::Others);
        assert_eq!(b.selected_other().unwrap().issue.key, "B-2");
        tap(&mut b, &Target::Back);
        b.set_narrow(false);
        press(&mut b, KeyCode::Char('a'));
        let s = screen(&b, 130, 24);
        assert!(s.contains("▌ ! B-2  refining, needs permission"), "{s}");
        assert!(s.contains("Go to refining"), "{s}");
        let go = Action::Refine(Some("B-2".into()));
        assert_eq!(press(&mut b, KeyCode::Char('g')), go);
        b.refining.insert("B-1".to_owned(), Activity::TurnFinished);
        for next in ["B-1", "B-2", "B-1"] {
            press(&mut b, KeyCode::Char('a'));
            assert_eq!(b.selected_other().unwrap().issue.key, next);
        }
        // One on the board and those without a card are one round, from either view.
        let agent = ("A-2".to_owned(), Activity::NeedsPermission);
        b.set_agents(Ok([agent].into()));
        b.close_others();
        b.selected = Some("A-1".into());
        assert!(screen(&b, 130, 24).contains("3 need attention"));
        for next in ["A-2", "B-1", "B-2", "A-2", "B-1"] {
            press(&mut b, KeyCode::Char('a'));
            let shown = if b.others.open {
                b.selected_other().map(|row| row.issue.key.as_str())
            } else {
                b.selected.as_deref()
            };
            assert_eq!(shown, Some(next));
        }
    }

    #[test]
    fn the_hint_to_swipe_ends_with_the_next_input_or_the_pane() {
        let opened = |b: &mut Board| {
            b.notice = Some(OPENED.to_owned());
            assert!(screen(b, 57, 30).contains(OPENED));
        };
        let mut b = with_others(2, true);
        opened(&mut b);
        tap(&mut b, &Target::Others);
        assert_eq!(b.notice, None);
        opened(&mut b);
        press(&mut b, KeyCode::Down);
        assert_eq!(b.notice, None);
        b.refining = [("B-1".to_owned(), Activity::Working)].into();
        opened(&mut b);
        b.set_refining(Ok(Default::default()));
        assert_eq!(b.notice, None);
        // Other messages stay until the next one.
        b.notice = Some("could not save".to_owned());
        press(&mut b, KeyCode::Down);
        assert!(b.notice.is_some());
    }

    #[test]
    fn the_labels_of_the_selected_issue_are_above_the_buttons_like_on_the_board() {
        let mut b = with_others(20, true);
        press(&mut b, KeyCode::Char('o'));
        for (width, height) in SIZES {
            b.cell = None;
            let text = screen(&b, width, height);
            let at = |text: &str, what| text.lines().position(|line| line.contains(what)).unwrap();
            assert_eq!(text.matches("status:ready").count(), 1, "{text}");
            let labels = at(&text, "status:ready");
            assert_eq!(labels, at(&text, "─ B-") + 1, "{text}");
            // In Rex a picture takes the place of the text.
            b.cell = Some((20, 36));
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let mut drawn = Drawn::default();
            terminal.draw(|f| drawn = b.draw(f)).unwrap();
            assert_eq!(usize::from(drawn.chips.unwrap().area.y), labels);
            assert!(!screen(&b, width, height).contains("status:ready"));
        }
    }

    #[test]
    fn all_labels_fit_at_any_size() {
        let mut b = with_others(1, true);
        let other = &mut b.others.rows.as_mut().unwrap()[0];
        other.issue.labels = (0..20).map(|n| format!("area:label-{n}")).collect();
        press(&mut b, KeyCode::Char('o'));
        let s = screen(&b, PHONE.0, PHONE.1);
        for n in 0..20 {
            assert!(
                s.contains(&format!("\u{e0b6}area:label-{n}\u{e0b4}")),
                "{n}:\n{s}"
            );
        }
        for narrow in [true, false] {
            b.set_narrow(narrow);
            for size in [(1, 1), (5, 3), (12, 6), (40, 19)] {
                screen(&b, size.0, size.1); // must not panic
            }
        }
    }
}
