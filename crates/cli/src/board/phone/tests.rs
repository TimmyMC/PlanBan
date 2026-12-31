use std::sync::atomic::{AtomicUsize, Ordering};

use assert_fs::prelude::*;
use clabby_core::config::Config;
use clabby_core::db::Db;
use clabby_core::model::SessionStatus;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use tokio::sync::mpsc;

use super::super::tests::{board, press, review, row, screen, synced, with_session};
use super::super::{event_loop, refresh};
use super::*;

const CLOSED: (u16, u16) = (57, 53);
const KEYBOARD: (u16, u16) = (57, 30);

/// Needs you: W-2 | In progress: W-1 | Ready: R-1, R-2 | Idea: L-1
fn phone() -> Board {
    let states = ["idea", "ready", "doing"].map(String::from).to_vec();
    let mut board = Board::new("Demo", states);
    board.first = vec!["doing".into(), "ready".into()];
    board.starters = vec!["claude".into(), "codex".into()];
    board.starter = Some("codex".into());
    let mut rows = vec![
        row("L-1", "idea"),
        row("R-1", "ready"),
        row("R-2", "ready"),
        with_session(row("W-1", "doing"), SessionStatus::Running),
        with_session(row("W-2", "doing"), SessionStatus::Running),
    ];
    for row in &mut rows {
        row.issue.url = Some(format!("https://example.com/{}", row.issue.key));
    }
    board.set_narrow(true);
    let agents = [
        ("W-1".to_owned(), Activity::Working),
        ("W-2".to_owned(), Activity::NeedsPermission),
    ];
    board.set_agents(Ok(agents.into()));
    board.set_rows(rows);
    board
}

fn select(board: &mut Board, key: &str) {
    board.selected = Some(key.to_owned());
    board.focus = 0;
}

fn hits(board: &Board, (width, height): (u16, u16)) -> Hits {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut drawn = Drawn::default();
    terminal.draw(|f| drawn = board.draw(f)).unwrap();
    drawn.hits
}

fn mouse(kind: MouseEventKind, (column, row): (u16, u16)) -> MouseEvent {
    let modifiers = KeyModifiers::NONE;
    MouseEvent {
        kind,
        column,
        row,
        modifiers,
    }
}

fn tap_at(board: &mut Board, at: (u16, u16)) -> Action {
    let hits = hits(board, CLOSED);
    board.on_mouse(mouse(MouseEventKind::Down(MouseButton::Left), at), &hits)
}

/// Tap the first place on screen that shows `text`.
fn tap(board: &mut Board, text: &str) -> Action {
    let s = screen(board, CLOSED.0, CLOSED.1);
    let found = s.lines().enumerate().find_map(|(y, line)| {
        let x = line[..line.find(text)?].chars().count();
        Some((x as u16 - 1, y as u16)) // each line starts with a quote
    });
    tap_at(board, found.unwrap_or_else(|| panic!("no {text} on:\n{s}")))
}

#[test]
fn issues_are_grouped_by_what_needs_the_operator() {
    let b = phone();
    for (width, height) in [CLOSED, KEYBOARD] {
        let s = screen(&b, width, height);
        let at = |text| {
            s.find(text)
                .unwrap_or_else(|| panic!("missing {text}:\n{s}"))
        };
        let order = [
            "1 need you   1 in progress   2 ready",
            "Needs you ─",
            "▌ W-2  codex needs permission",
            "▌ Summary of W-2",
            "In progress ─",
            "  W-1  codex working",
            "Ready ─",
            "  R-1 ",
            "  Summary of R-1",
            "Idea ─",
            "  L-1 ",
            "  Summary of L-1",
            "─ W-2 doing ─",
            "Go to codex",
        ];
        assert!(order.map(at).is_sorted(), "{s}");
        assert!(s.contains("Issue ↗") && !s.contains("no agent"), "{s}");
        assert!(s.contains("cached, synced"), "{s}");
    }
}

#[test]
fn statuses_closest_to_ready_come_first_and_have_a_color() {
    let states = ["raw", "new", "decide", "refined", "ready", "doing", "later"];
    let mut b = Board::new("Demo", states.map(String::from).to_vec());
    b.first = vec!["doing".into(), "ready".into()];
    b.set_rows(states.map(|status| row(status, status)).to_vec());
    let names = |b: &Board| -> Vec<String> {
        let columns = b.columns();
        columns.iter().map(|(name, _)| (*name).to_owned()).collect()
    };
    assert_eq!(names(&b), states, "columns keep their order");

    b.set_narrow(true);
    let order = [
        IN_PROGRESS,
        READY,
        "refined",
        "decide",
        "new",
        "raw",
        "later",
    ];
    assert_eq!(names(&b), order);
    let (lines, _) = b.group_lines(57);
    let color = |title: &str| {
        let mut spans = lines.iter().filter_map(|(line, _)| line.spans.first());
        spans.find(|s| s.content == title).unwrap().style.fg
    };
    assert_eq!(color("Refined"), Some(Color::Cyan));
    assert_eq!(color("Decide"), Some(Color::Yellow));
    assert_eq!(color("New"), Some(Color::Magenta));
    assert_eq!(color("Raw"), Some(Color::Reset));
    assert_eq!(color("Later"), Some(Color::Reset));

    b.first.clear();
    assert_eq!(names(&b), states, "without a start, no status is special");
}

#[test]
fn the_git_status_is_only_shown_when_there_is_something_to_do() {
    let mut b = phone();
    b.cell = Some((20, 36));
    let selected = b.selected.clone().unwrap();
    let row = b.rows.iter_mut().find(|r| r.issue.key == selected).unwrap();
    row.issue.labels = vec!["label".into()];
    let chips_below_rule = |b: &Board, (width, height): (u16, u16)| {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut picture = None;
        terminal.draw(|f| picture = b.draw(f).chips).unwrap();
        let lines = terminal.backend().to_string();
        let rule = lines
            .lines()
            .position(|l| l.contains("─ W-2 doing ─"))
            .unwrap();
        (
            picture.unwrap().area.y - rule as u16,
            lines.contains("dirty"),
        )
    };
    assert_eq!(chips_below_rule(&b, CLOSED), (1, false));
    assert_eq!(chips_below_rule(&b, KEYBOARD), (1, false));
    b.rows
        .iter_mut()
        .for_each(|r| r.git = Some(Default::default()));
    assert_eq!(chips_below_rule(&b, CLOSED), (1, false), "clean");
    for row in &mut b.rows {
        row.git.as_mut().unwrap().dirty = true;
    }
    assert_eq!(chips_below_rule(&b, CLOSED), (2, true));
    assert_eq!(chips_below_rule(&b, KEYBOARD), (1, true));
}

#[test]
fn without_configured_starts_the_statuses_stay_and_nothing_can_be_started() {
    let mut b = board();
    b.set_narrow(true);
    b.rows[2].issue.diverged = true;
    let s = screen(&b, 57, 30);
    for text in [
        "1 need you   4 issue(s)",
        "A-3  diverged",
        "To do ─",
        "Odd ─",
    ] {
        assert!(s.contains(text), "missing {text}:\n{s}");
    }
    for text in ["Empty", "Done ─", "Later", "Start", "Go to", "Issue"] {
        assert!(!s.contains(text), "unexpected {text}:\n{s}");
    }
    assert_eq!(press(&mut b, KeyCode::Enter), Action::None);
    assert!(b.details.is_none(), "there is no details view to open");
}

#[test]
fn up_and_down_run_through_every_group_and_any_size_can_be_drawn() {
    let mut b = phone();
    let mut visit = |code, expected: &[&str]| {
        for key in expected {
            press(&mut b, code);
            assert_eq!(b.selected.as_deref(), Some(*key), "{code:?}");
        }
    };
    visit(KeyCode::Down, &["W-1", "R-1", "R-2", "L-1", "L-1"]);
    visit(KeyCode::Up, &["R-2", "R-1", "W-1", "W-2", "W-2"]);
    b.rows[1].issue.summary = "A title too long for one line keeps its ending".into();
    assert!(screen(&b, 30, 40).contains("ending"));
    b.rows[1].issue.labels = vec!["a-label".into(); 9];
    for key in ["W-2", "R-1", "L-1"] {
        select(&mut b, key);
        for height in 0..45 {
            for width in [1, 2, 10, 57] {
                for cell in [None, Some((20, 36))] {
                    b.cell = cell;
                    screen(&b, width, height); // must not panic
                }
            }
        }
        let s = screen(&b, 57, 16);
        assert!(s.contains(&format!("▌ {key}")), "{s}");
    }
}

#[test]
fn issues_that_can_wait_are_grouped_by_status_and_shown_in_full() {
    let mut b = phone();
    b.states.extend(["needs-decision".into(), "empty".into()]);
    b.rows.push(row("L-2", "needs-decision"));
    b.rows.push(row("L-3", "unknown"));
    let title = "A title that is much too long to fit on a single line of a phone";
    for row in &mut b.rows {
        row.issue.summary = title.into();
    }
    let s = screen(&b, 57, 53);
    assert_eq!(s.matches("of a phone").count(), 7, "{s}");
    let order = [
        "Idea ─",
        "  L-1 ",
        "Needs decision ─",
        "  L-2 ",
        "Unknown ─",
        "  L-3 ",
    ];
    assert!(
        order.map(|text| s.find(text).expect(text)).is_sorted(),
        "{s}"
    );
    assert!(!s.contains("Later") && !s.contains("Empty"), "{s}");
    // A short screen scrolls instead of cutting titles.
    select(&mut b, "L-3");
    let s = screen(&b, 57, 30);
    assert!(s.contains("▌ L-3 ") && s.contains("▌ of a phone"), "{s}");
    assert!(!s.contains('…'), "{s}");
}

#[test]
fn choose_the_agent_for_an_idea_during_a_message() {
    let mut b = phone();
    b.ideas = true;
    b.notice = Some("still syncing".into());
    for (w, h) in [CLOSED, KEYBOARD, (40, 30)] {
        let s = screen(&b, w, h);
        assert!(
            s.contains("still syncing") && s.contains("codex ▾") && s.contains("+ Idea"),
            "{s}"
        );
    }
    assert_eq!(tap(&mut b, "codex ▾"), Action::None);
    assert!(screen(&b, 57, 53).contains("✓ codex"));
    assert_eq!(tap(&mut b, "claude"), Action::None);
    let s = screen(&b, 57, 53);
    assert!(s.contains("claude ▾") && !s.contains("✓"));
    assert_eq!(tap(&mut b, "+ Idea"), Action::Refine(None));
    assert_eq!(b.starter.as_deref(), Some("claude"));
}

#[test]
fn highlighted_agent_uses_the_same_contrast_as_the_focused_button() {
    let mut b = phone();
    tap(&mut b, "codex ▾");
    let mut terminal = Terminal::new(TestBackend::new(57, 30)).unwrap();
    for symbol in ["✓", "l"] {
        terminal
            .draw(|f| {
                b.draw(f);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let cell = |text: &str| {
            buf.content()
                .iter()
                .find(|c| c.symbol() == text && c.modifier.contains(Modifier::REVERSED))
                .unwrap()
        };
        assert_eq!(cell(symbol).style(), cell("G").style());
        press(&mut b, KeyCode::Up);
    }
}

#[test]
fn agent_menu_consumes_outside_taps_and_keys() {
    let mut b = phone();
    b.ideas = true;
    for outside in ["+ Idea", "Summary of R-2", "Go to codex"] {
        tap(&mut b, "codex ▾");
        assert_eq!(tap(&mut b, outside), Action::None);
        assert_eq!(b.selected.as_deref(), Some("W-2"));
        assert!(!screen(&b, 57, 53).contains("✓"));
    }
    tap(&mut b, "codex ▾");
    press(&mut b, KeyCode::Up);
    press(&mut b, KeyCode::Esc);
    assert!(!screen(&b, 57, 53).contains("✓"));
    assert_eq!(b.starter.as_deref(), Some("codex"));
    tap(&mut b, "codex ▾");
    press(&mut b, KeyCode::Up);
    assert_eq!(press(&mut b, KeyCode::Enter), Action::None);
    tap(&mut b, "claude ▾");
    press(&mut b, KeyCode::Down);
    assert_eq!(press(&mut b, KeyCode::Enter), Action::None);
    assert_eq!(b.starter.as_deref(), Some("codex"));
    assert_eq!(b.selected.as_deref(), Some("W-2"));
}

#[test]
fn empty_phone_board_only_offers_a_menu_for_multiple_agents() {
    let mut b = phone();
    b.set_rows(vec![]);
    assert!(screen(&b, 40, 30).contains("codex ▾"));
    b.starters.remove(0);
    let s = screen(&b, 40, 30);
    assert!(s.contains("codex") && !s.contains('▾'));
    b.starters.clear();
    assert!(!screen(&b, 40, 30).contains("codex"));
}

#[test]
fn menu_can_replace_an_unavailable_default_and_show_long_names() {
    let mut b = phone();
    b.ideas = true;
    b.starters = vec!["claude-work".into(), "智能助手".into()];
    tap(&mut b, "codex ▾");
    press(&mut b, KeyCode::Enter);
    tap(&mut b, "claude-work ▾");
    tap(&mut b, "智能助手");
    assert!(screen(&b, 57, 30).contains("智能助手 ▾"));
}

#[test]
fn taps_select_issues_and_press_buttons() {
    let mut b = phone();
    assert_eq!(tap(&mut b, "Go to codex"), Action::Focus("W-2".into()));
    assert_eq!(tap(&mut b, "Summary of R-2"), Action::None);
    assert_eq!(b.selected.as_deref(), Some("R-2"));
    let page = Action::Open("https://example.com/R-2".into());
    assert_eq!(tap(&mut b, "Issue ↗"), page);
    assert_eq!(tap(&mut b, "codex ▾"), Action::None);
    assert_eq!(tap(&mut b, "claude"), Action::None);
    assert!(screen(&b, 57, 53).contains("Start claude"));
    assert_eq!(b.starter.as_deref(), Some("claude"));
    // Headings and other events do nothing.
    assert_eq!(tap(&mut b, "Needs you"), Action::None);
    let moved = mouse(MouseEventKind::Moved, (1, 4));
    assert_eq!(b.on_mouse(moved, &hits(&b, CLOSED)), Action::None);
    assert_eq!(b.selected.as_deref(), Some("R-2"));
}

#[test]
fn swipes_move_one_issue_per_event() {
    let mut b = phone();
    let mut swipe = |kind| {
        b.on_mouse(mouse(kind, (5, 5)), &vec![]);
        b.selected.clone().unwrap()
    };
    assert_eq!(swipe(MouseEventKind::ScrollDown), "W-1");
    assert_eq!(swipe(MouseEventKind::ScrollDown), "R-1");
    assert_eq!(swipe(MouseEventKind::ScrollUp), "W-1");
}

#[test]
fn arrow_keys_choose_a_button_and_only_enter_presses_it() {
    let mut b = phone();
    select(&mut b, "R-1");
    for focus in [1, 1, 1, 1] {
        assert_eq!(press(&mut b, KeyCode::Right), Action::None);
        assert_eq!(b.focus, focus);
    }
    let page = Action::Open("https://example.com/R-1".into());
    assert_eq!(press(&mut b, KeyCode::Enter), page);
    press(&mut b, KeyCode::Left);
    assert_eq!(b.focus, 0);
    press(&mut b, KeyCode::Char('t'));
    assert_eq!(b.starter.as_deref(), Some("claude"));
    press(&mut b, KeyCode::Down);
    assert_eq!(b.focus, 0, "another issue starts at its main button");
}

#[test]
fn narrow_start_and_confirmation_fit_beside_refine_and_issue() {
    let mut b = phone();
    b.refinable = vec!["ready".into()];
    select(&mut b, "R-1");
    tap(&mut b, "codex ▾");
    tap(&mut b, "claude");
    let s = screen(&b, 40, 30);
    assert!(
        s.contains("Start ")
            && !s.contains("Start c")
            && s.contains("Refine")
            && s.contains("Issue ↗"),
        "{s}"
    );
    assert_eq!(press(&mut b, KeyCode::Enter), Action::None);
    assert!(screen(&b, 40, 30).contains("Confirm"));
    assert_eq!(press(&mut b, KeyCode::Enter), Action::Start("R-1".into()));
}

#[test]
fn starting_an_agent_takes_two_presses_in_a_row() {
    let start = || Action::Start("R-1".into());
    let mut b = phone();
    select(&mut b, "R-1");
    assert_eq!(tap(&mut b, "Start codex"), Action::None);
    let s = screen(&b, 57, 53);
    assert!(s.contains("Tap to confirm") && s.contains("press again to start R-1"));
    assert_eq!(tap(&mut b, "Tap to confirm"), start());
    assert!(b.notice.is_none() && b.armed.is_none());

    for code in [KeyCode::Enter, KeyCode::Char('s')] {
        assert_eq!(press(&mut b, code), Action::None);
        assert_eq!(press(&mut b, code), start());
    }

    // Anything in between cancels it.
    for code in [KeyCode::Right, KeyCode::Esc, KeyCode::Char('t')] {
        press(&mut b, KeyCode::Char('s'));
        press(&mut b, code);
        assert_eq!(press(&mut b, KeyCode::Char('s')), Action::None, "{code:?}");
        press(&mut b, KeyCode::Esc);
    }
    press(&mut b, KeyCode::Char('s'));
    tap(&mut b, "Summary of R-2");
    assert_eq!(press(&mut b, KeyCode::Char('s')), Action::None);
    b.on_mouse(mouse(MouseEventKind::ScrollUp, (5, 5)), &vec![]);
    assert_eq!(b.selected.as_deref(), Some("R-1"));
    assert_eq!(press(&mut b, KeyCode::Char('s')), Action::None);
}

#[test]
fn a_closed_pane_cannot_be_visited() {
    let mut b = phone();
    b.set_agents(Ok([("W-2".to_owned(), Activity::Disconnected)].into()));
    let s = screen(&b, 57, 30);
    assert!(
        s.contains("codex disconnected") && !s.contains("Go to"),
        "{s}"
    );
}

#[test]
fn messages_are_shown_in_full() {
    let mut b = phone();
    b.notice =
        Some("Rex is not accepting actions. Turn on Remote Control\nin its Settings.".into());
    let s = screen(&b, 57, 30);
    assert!(
        s.contains("Rex is not accepting actions. Turn on Remote")
            && s.contains("Control in its Settings."),
        "{s}"
    );
    b.error = Some("sync failed: offline".into());
    assert!(screen(&b, 57, 30).contains("sync failed: offline"));
}

#[test]
fn labels_are_chips_in_their_own_color_half_a_row_above_the_buttons() {
    let mut b = phone();
    let issue = &mut b.rows[4].issue;
    issue.labels = ["dark", "light", "plain"].map(String::from).to_vec();
    let colors = [("dark", "0e2a16"), ("light", "ffcc00")];
    issue.label_colors = colors.map(|(n, c)| (n.to_owned(), c.to_owned())).into();
    let line = Chips::new(&b.rows[4], 57, 1).lines(false).remove(0);
    let style = |text: &str| {
        let span = line.spans.iter().find(|s| s.content == text).unwrap();
        (span.style.bg.unwrap(), span.style.fg.unwrap())
    };
    let black = Color::Rgb(0, 0, 0);
    // Lightened until black can be read on it.
    assert_eq!(style("dark"), (Color::Rgb(0x6e, 0x7f, 0x73), black));
    assert_eq!(style("light"), (Color::Rgb(0xff, 0xcc, 0), black));
    assert_eq!(style("plain"), (Color::Rgb(0xed, 0xed, 0xed), black));

    for (width, height) in [CLOSED, KEYBOARD] {
        let s = screen(&b, width, height);
        let lines: Vec<&str> = s.lines().collect();
        let at = lines.iter().position(|l| l.contains("dark")).unwrap();
        // The focused button fills only the lower half of the row below.
        assert!(
            lines[at + 1].contains("▗▄▄") && lines[at + 1].contains("╭──"),
            "{s}"
        );
        assert!(lines[at + 2].contains("▐") && lines[at + 2].contains("Go to codex"));
    }
}

#[test]
fn labels_that_do_not_fit_are_counted() {
    let mut row = row("A-1", "To do");
    let text = |row: &OverviewRow, width, rows| -> Vec<String> {
        let lines = Chips::new(row, width, rows).lines(false);
        lines.iter().map(|l| l.to_string()).collect()
    };
    assert_eq!(text(&row, 57, 2), [""]);
    row.issue.labels = vec!["12345678".into(); 5]; // 11 cells each, 10 without the gap
    let shown = |line: &str| line.matches("12345678").count();
    let one = text(&row, 30, 1);
    assert!(one.len() == 1 && shown(&one[0]) == 2 && one[0].ends_with("+3"));
    let two = text(&row, 40, 2);
    assert!(
        two.len() == 2 && shown(&two[0]) == 3 && shown(&two[1]) == 2,
        "{two:?}"
    );
    assert!(!two[1].contains('+'));
    assert_eq!(text(&row, 5, 1), ["+5"]);
    row.issue.labels = vec!["x".repeat(80)];
    assert!(text(&row, 57, 1)[0].contains('…'));
}

#[test]
fn only_plain_web_addresses_become_links() {
    let mut b = phone();
    let area = hits(&b, CLOSED).pop().unwrap().0;
    let link = b.issue_link(&hits(&b, CLOSED));
    assert_eq!(link, Some((area, "https://example.com/W-2")));
    for bad in [
        "file:///etc/passwd",
        "https://a/\x1b\\\x1b[2J",
        "https://a b",
    ] {
        b.rows[4].issue.url = Some(bad.into());
        assert_eq!(b.issue_link(&hits(&b, CLOSED)), None, "{bad:?}");
        assert!(!screen(&b, 57, 53).contains("Issue"));
    }
}

/// The real loop: it asks for taps, writes the link, and scrolls.
#[tokio::test]
async fn the_event_loop_links_the_issue_and_handles_the_mouse() {
    static CAPTURED: AtomicUsize = AtomicUsize::new(0);
    let tmp = assert_fs::TempDir::new().unwrap();
    tmp.copy_from("tests/fixtures", &["*"]).unwrap();
    let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
    let db = Db::connect(config.db_file()).await.unwrap();
    refresh(&config, &db).await.unwrap();
    for mut issue in db.list_issues().await.unwrap() {
        issue.url = Some(format!("https://example.com/{}", issue.key));
        db.upsert_issue(&issue).await.unwrap();
    }
    let (tx, rx) = mpsc::unbounded_channel();
    let scroll = mouse(MouseEventKind::ScrollDown, (5, 5));
    tx.send(Event::Mouse(scroll)).unwrap();
    let quit = KeyEvent::from(KeyCode::Char('q'));
    tx.send(Event::Key(quit)).unwrap();
    let mut terminal = Terminal::new(TestBackend::new(57, 30)).unwrap();
    let mut out = vec![];
    let capture = |on: bool| {
        assert!(on);
        CAPTURED.fetch_add(1, Ordering::Relaxed);
        Ok(())
    };
    event_loop(&mut terminal, rx, &config, &db, &mut out, capture, None)
        .await
        .unwrap();
    assert_eq!(CAPTURED.load(Ordering::Relaxed), 1);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("\x1b]8;;https://example.com/PROJ-"), "{out:?}");
    // The focused button keeps its look inside the link.
    assert!(out.contains("\x1b[0m▐\x1b[0;1;7m "), "{out:?}");
    assert!(out.contains("\x1b[0;1;7m↗"), "{out:?}");
}

#[test]
fn pr_progress_follows_the_agent_state_and_moves_issues_that_need_help() {
    let mut b = phone();
    let show = |b: &mut Board, r| b.set_reviews(Ok([("W-1".to_owned(), r)].into()));
    let below_agent = |b: &Board, text: &str| {
        let s = screen(b, CLOSED.0, CLOSED.1);
        let lines: Vec<&str> = s.lines().collect();
        let agent = lines.iter().position(|l| l.contains("W-1  codex working"));
        assert!(lines[agent.unwrap() + 1].contains(text), "{s}");
        s
    };
    show(&mut b, review("#7 waiting for review", false));
    let s = below_agent(&b, "#7 waiting for review");
    assert!(s.contains("1 need you   1 in progress"), "{s}");
    show(&mut b, review("#7 failed: Lint & test", true));
    let s = below_agent(&b, "#7 failed: Lint & test");
    assert!(s.contains("2 need you   0 in progress"), "{s}");
}

#[test]
fn blocked_cleanup_is_shown_in_full_and_moves_the_issue() {
    let mut b = phone();
    let blocked = synced(
        &b,
        &[(
            "W-1",
            "3 file(s) would be lost, including notes/a-long-name.txt",
        )],
    );
    b.finish_sync(Ok(blocked));
    let s = screen(&b, CLOSED.0, CLOSED.1);
    for text in [
        "2 need you",
        "cleanup blocked: 3 file(s)",
        "a-long-name.txt",
    ] {
        assert!(s.contains(text), "missing {text}:\n{s}");
    }
}

#[test]
fn a_refresh_replaces_an_old_message_with_the_sync_status() {
    let mut b = phone();
    let show = |b: &Board| screen(b, CLOSED.0, CLOSED.1);
    assert_eq!(press(&mut b, KeyCode::Char('r')), Action::Refresh);

    b.notice = Some("Released W-9".to_owned());
    assert!(!show(&b).contains("synced"));
    b.refresh(false);
    assert!(b.syncing);
    let s = show(&b);
    assert!(s.contains("syncing…") && !s.contains("Released"), "{s}");

    // A sync is already running.
    b.notice = Some("Released W-9".to_owned());
    b.refresh(false);
    let s = show(&b);
    assert!(s.contains("syncing…") && !s.contains("Released"), "{s}");
    let done = synced(&b, &[]);
    b.finish_sync(Ok(done));
    let s = show(&b);
    assert!(s.contains("synced") && !s.contains("syncing"), "{s}");

    b.finish_sync(Err(anyhow::anyhow!("offline")));
    assert!(show(&b).contains("sync failed: offline"));
    b.refresh(false);
    let s = show(&b);
    assert!(s.contains("syncing…") && !s.contains("offline"), "{s}");
    b.finish_sync(Err(anyhow::anyhow!("still offline")));
    assert!(show(&b).contains("still offline"));

    // An agent is being started.
    b.error = None;
    b.notice = Some("starting W-1…".to_owned());
    b.refresh(true);
    assert!(b.syncing, "it follows the start");
    assert!(show(&b).contains("starting W-1…"));
}

#[test]
fn a_disconnected_agent_is_reopened_with_two_presses() {
    let mut b = phone();
    b.set_agents(Ok([("W-1".to_owned(), Activity::Disconnected)].into()));
    b.selected = Some("W-1".to_owned());
    b.starter = Some("claude".into());
    // The issue keeps its own agent, whatever `t` chose.
    assert!(screen(&b, CLOSED.0, CLOSED.1).contains("Reopen codex"));
    assert_eq!(press(&mut b, KeyCode::Enter), Action::None);
    let s = screen(&b, CLOSED.0, CLOSED.1);
    assert!(s.contains("Tap to confirm") && s.contains("press again to reopen W-1"));
    let start = Action::Start("W-1".to_owned());
    assert_eq!(press(&mut b, KeyCode::Enter), start);

    b.starter = None;
    assert!(!screen(&b, CLOSED.0, CLOSED.1).contains("Reopen"));
}

#[test]
fn a_confirmed_requeue_can_be_reopened_with_two_taps() {
    let mut b = phone();
    let mut sync = synced(&b, &[]);
    sync.released.requeued.insert("R-1".into(), 12);
    b.finish_sync(Ok(sync));
    b.set_agents(Ok([("R-1".to_owned(), Activity::Disconnected)].into()));
    select(&mut b, "R-1");
    assert!(screen(&b, CLOSED.0, CLOSED.1).contains("Reopen"));
    assert_eq!(press(&mut b, KeyCode::Enter), Action::None);
    assert_eq!(press(&mut b, KeyCode::Enter), Action::Start("R-1".into()));
}

#[test]
fn an_unverified_requeue_does_not_offer_reopen() {
    let mut b = phone();
    let gone = ["W-1", "R-1", "L-1"].map(|key| (key.to_owned(), Activity::Disconnected));
    b.set_agents(Ok(gone.into()));
    let mut offers = |key| {
        select(&mut b, key);
        b.buttons().iter().any(|(_, b)| *b == Button::Start)
    };
    assert_eq!(["W-1", "R-1", "L-1"].map(&mut offers), [true, false, false]);
    // L-1 is still selected.
    assert_eq!(press(&mut b, KeyCode::Char('s')), Action::None);
    assert!(b.armed.is_none(), "a second press would only be refused");
    let s = screen(&b, CLOSED.0, CLOSED.1);
    assert!(
        s.contains("L-1 is 'idea'; only 'doing' issues can be"),
        "{s}"
    );
}

#[test]
fn an_open_agent_is_not_started_again() {
    for narrow in [true, false] {
        let mut b = phone();
        b.set_narrow(narrow);
        select(&mut b, "W-1");
        for open in [Activity::Working, Activity::Idle, Activity::Unknown] {
            b.notice = None;
            b.set_agents(Ok([("W-1".to_owned(), open)].into()));
            assert_eq!(press(&mut b, KeyCode::Char('s')), Action::None);
            let s = screen(&b, 57, 30);
            assert!(s.contains("W-1 is already running codex"), "{s}");
            assert!(b.armed.is_none());
        }
        // Rex could not be read, so only a start can find out.
        b.set_agents(Err(anyhow::anyhow!("no answer")));
        press(&mut b, KeyCode::Char('s'));
        let notice = b.notice.unwrap_or_default();
        assert_eq!(
            notice.contains("press again to reopen W-1"),
            narrow,
            "{notice}"
        );
    }
}

#[test]
fn an_agent_started_outside_clabby_is_explained_instead_of_offered() {
    let mut b = phone();
    let mut claimed = row("W-3", "doing");
    claimed.issue.url = Some("https://example.com/W-3".into());
    b.rows.push(claimed);
    select(&mut b, "W-3");
    for (width, height) in [CLOSED, KEYBOARD] {
        let s = screen(&b, width, height);
        assert!(s.contains("▌ W-3  started outside Clabby"), "{s}");
        assert_eq!(s.matches("outside").count(), 1, "{s}");
    }
    let buttons: Vec<_> = b.buttons().into_iter().map(|(_, b)| b).collect();
    assert_eq!(buttons, [Button::Issue]);
    assert_eq!(press(&mut b, KeyCode::Char('g')), Action::None);
    let s = screen(&b, CLOSED.0, CLOSED.1);
    assert!(s.contains("W-3 was started outside Clabby"), "{s}");
}

#[test]
fn the_pr_dot_is_colored_and_only_on_the_first_line() {
    let mut b = phone();
    let mut failed = review("#7 failed: Lint & test, Coverage, Desktop app, Docs", true);
    failed.color = Some("3fb950".to_owned());
    b.set_reviews(Ok([("W-1".to_owned(), failed)].into()));
    // The text alone would fit in 51 columns after the edge, but not with the dot.
    let mut terminal = Terminal::new(TestBackend::new(53, 53)).unwrap();
    terminal.draw(|f| drop(b.draw(f))).unwrap();
    let s = terminal.backend().to_string();
    assert!(s.contains("● #7 failed:") && !s.contains("Desktop app, Docs"));
    assert_eq!(s.matches('●').count(), 1, "{s}");
    let cells = terminal.backend().buffer().content();
    let dot = cells.iter().find(|c| c.symbol() == "●").unwrap();
    assert_eq!(dot.fg, Color::Rgb(0x3f, 0xb9, 0x50));

    // Issues that can wait show it too, once a short screen has scrolled to them.
    let mut open = review("#8 waiting for review", false);
    open.color = Some("3fb950".to_owned());
    b.set_reviews(Ok([("L-1".to_owned(), open)].into()));
    assert!(screen(&b, 57, 53).contains('●'));
    assert!(!screen(&b, 57, 18).contains('●'));
    select(&mut b, "L-1");
    assert!(screen(&b, 57, 18).contains('●'));
}

#[test]
fn a_new_idea_is_one_tap_or_key_away_whatever_is_selected() {
    let mut b = phone();
    assert!(!screen(&b, CLOSED.0, CLOSED.1).contains("+ Idea"));
    assert_eq!(press(&mut b, KeyCode::Char('n')), Action::None);
    b.ideas = true;
    for size in [CLOSED, KEYBOARD, (40, 30), (57, 18), (10, 6)] {
        screen(&b, size.0, size.1); // must not panic
    }
    // The counts keep their place on a phone, and wrap on anything narrower.
    assert!(screen(&b, 57, 30).contains("1 need you   1 in progress   2 ready"));
    b.syncing = true;
    let s = screen(&b, 40, 30);
    assert!(s.contains("2 ready") && s.contains("syncing…"), "{s}");
    assert_eq!(tap(&mut b, "+ Idea"), Action::Refine(None));
    assert_eq!(press(&mut b, KeyCode::Char('n')), Action::Refine(None));

    // The button takes no part of a message, even with a path wider than the space beside it.
    b.notice = Some(format!("no workspace {} so stop here", "path/".repeat(12)));
    assert!(screen(&b, 57, 30).contains("so stop here"));
    b.set_rows(vec![]);
    b.notice = Some("opening a pane for your idea…".into());
    assert!(screen(&b, 57, 30).contains("idea…"));
    assert_eq!(tap(&mut b, "+ Idea"), Action::Refine(None));
    b.set_narrow(false);
    b.notice = Some("x".repeat(100) + "end");
    let s = screen(&b, 123, 20);
    assert!(s.lines().next().unwrap().ends_with("n new idea\""));
    assert!(s.contains("xend"), "{s}");
}

#[test]
fn an_issue_is_refined_with_one_tap_and_its_open_conversation_can_be_visited() {
    let mut b = phone();
    b.refinable = vec!["idea".into()];
    for key in ["R-1", "W-1"] {
        select(&mut b, key);
        assert!(!b.buttons().iter().any(|(_, b)| *b == Button::Refine));
    }
    select(&mut b, "L-1");
    let refine = || Action::Refine(Some("L-1".into()));
    assert_eq!(tap(&mut b, "Refine"), refine());
    assert_eq!(press(&mut b, KeyCode::Char('f')), refine());
    // The agent is shown and can be switched, also when no issue is ready to start.
    assert!(screen(&b, CLOSED.0, CLOSED.1).contains("Refine with codex"));
    assert_eq!(tap(&mut b, "codex ▾"), Action::None);
    assert_eq!(tap(&mut b, "claude"), Action::None);
    assert!(screen(&b, CLOSED.0, CLOSED.1).contains("Refine with claude"));
    b.ideas = true;
    assert!(screen(&b, CLOSED.0, CLOSED.1).contains("claude ▾"));

    b.refining = [("L-1".to_owned(), Activity::Working)].into();
    let s = screen(&b, CLOSED.0, CLOSED.1);
    assert!(
        s.contains("2 in progress") && s.contains("L-1  refining, working"),
        "{s}"
    );
    assert_eq!(tap(&mut b, "Go to refining"), refine());

    // A question ends the agent's turn, so the operator is told.
    b.refining = [("L-1".to_owned(), Activity::TurnFinished)].into();
    assert!(screen(&b, CLOSED.0, CLOSED.1).contains("2 need you"));
    assert_eq!(press(&mut b, KeyCode::Char('g')), refine());
}
