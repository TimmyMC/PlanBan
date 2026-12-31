//! The phone board as text for its layout, and as pictures for what text cannot show:
//! the pictures imitate Rex on an iPhone in both themes. The README shows some of them, and
//! the wide board. After an intended change, run
//! `SNAPSHOTS=overwrite cargo test -p clabby snapshot` and look at `snapshots/`.

use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use clabby::{Report, Step};
use clabby_core::model::SessionStatus;
use fontdue::Font;
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use ratatui::style::Modifier;
use ratatui::Terminal;

use snapbox::{assert_data_eq, Data};

use super::super::tests::{review, row, screen, with_session};
use super::chips::{contrast, load, Canvas, Rgb};
use super::*;

static REGULAR: LazyLock<Font> =
    LazyLock::new(|| load(include_bytes!("../../../assets/DejaVuSansMono.ttf")));
static BOLD: LazyLock<Font> =
    LazyLock::new(|| load(include_bytes!("../../../assets/DejaVuSansMono-Bold.ttf")));

const CLOSED: (u16, u16) = (57, 53);
const KEYBOARD: (u16, u16) = (57, 30);
const WIDE: (u16, u16) = (116, 16);
const CELL: (u16, u16) = (20, 36);

struct Theme {
    background: Rgb,
    text: Rgb,
}

// Background and text measured on screenshots of the phone.
const LIGHT: Theme = Theme {
    background: [255, 255, 255],
    text: [32, 35, 40],
};
const DARK: Theme = Theme {
    background: [14, 17, 23],
    text: [230, 236, 242],
};

impl Theme {
    fn color(&self, color: Color, reset: Rgb) -> Rgb {
        match color {
            Color::Reset => reset,
            Color::Rgb(r, g, b) => [r, g, b],
            // Close to what themes use; the exact shades are up to the theme.
            Color::Red => [205, 49, 49],
            Color::Green => [13, 150, 80],
            Color::Yellow => [180, 130, 0],
            Color::Blue => [36, 100, 220],
            Color::Cyan => [17, 140, 170],
            other => panic!("add {other:?} to the test's themes"),
        }
    }

    /// Text and background of a cell, with Rex's "Improve text contrast".
    fn cell(&self, cell: &Cell) -> (Rgb, Rgb) {
        let mut text = self.color(cell.fg, self.text);
        let mut back = self.color(cell.bg, self.background);
        if cell.modifier.contains(Modifier::REVERSED) {
            (text, back) = (back, text);
        }
        if cell.modifier.contains(Modifier::DIM) {
            text = mix(text, back, 0.5);
        }
        // Shapes keep their color, only text is corrected.
        if shape(cell.symbol()).is_none() {
            let poles = [[0; 3], [255; 3]];
            let pole = poles.map(|p| (contrast(p, back), p));
            let pole = if pole[0].0 > pole[1].0 {
                pole[0].1
            } else {
                pole[1].1
            };
            let steps = (0..=50).map(|n| mix(text, pole, n as f32 / 50.0));
            text = steps
                .into_iter()
                .find(|c| contrast(*c, back) >= 4.5)
                .unwrap_or(pole);
        }
        (text, back)
    }
}

fn mix(a: Rgb, b: Rgb, part: f32) -> Rgb {
    let mix = |a: u8, b: u8| (f32::from(a) * (1.0 - part) + f32::from(b) * part).round() as u8;
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

/// Characters terminals draw themselves: how much of the pixel at `x`, `y` is covered.
fn shape(symbol: &str) -> Option<fn(f32, f32) -> bool> {
    const W: f32 = CELL.0 as f32;
    const H: f32 = CELL.1 as f32;
    fn line(d: f32) -> bool {
        d.abs() <= 1.0
    }
    /// A quarter circle between the middles of two sides, seen from its center.
    fn corner(dx: f32, dy: f32) -> bool {
        dx >= 0.0 && dy >= 0.0 && line(dx.hypot(dy) - W / 2.0)
    }
    /// Two lines that meet in the middle and go on where `dx` and `dy` are positive.
    fn edge(dx: f32, dy: f32) -> bool {
        (line(dx) && dy >= -1.0) || (line(dy) && dx >= -1.0)
    }
    Some(match symbol {
        "─" => |_, y| line(y - H / 2.0),
        "│" => |x, _| line(x - W / 2.0),
        "┌" => |x, y| edge(x - W / 2.0, y - H / 2.0),
        "┐" => |x, y| edge(W / 2.0 - x, y - H / 2.0),
        "└" => |x, y| edge(x - W / 2.0, H / 2.0 - y),
        "┘" => |x, y| edge(W / 2.0 - x, H / 2.0 - y),
        "╭" => |x, y| {
            corner(W - x, H / 2.0 + W / 2.0 - y) || (line(x - W / 2.0) && y > H / 2.0 + W / 2.0)
        },
        "╮" => {
            |x, y| corner(x, H / 2.0 + W / 2.0 - y) || (line(x - W / 2.0) && y > H / 2.0 + W / 2.0)
        }
        "╰" => |x, y| {
            corner(W - x, y - H / 2.0 + W / 2.0) || (line(x - W / 2.0) && y < H / 2.0 - W / 2.0)
        },
        "╯" => {
            |x, y| corner(x, y - H / 2.0 + W / 2.0) || (line(x - W / 2.0) && y < H / 2.0 - W / 2.0)
        }
        "●" => |x, y| (x - W / 2.0).hypot(y - H / 2.0) <= W * 0.4,
        "▾" => |x, y| y >= H / 2.0 - W / 6.0 && (x - W / 2.0).abs() <= H / 2.0 + W / 5.0 - y,
        "▄" => |_, y| y > H / 2.0,
        "▀" => |_, y| y < H / 2.0,
        "▌" => |x, _| x < W / 2.0,
        "▐" => |x, _| x > W / 2.0,
        "▗" => |x, y| x > W / 2.0 && y > H / 2.0,
        "▖" => |x, y| x < W / 2.0 && y > H / 2.0,
        "▝" => |x, y| x > W / 2.0 && y < H / 2.0,
        "▘" => |x, y| x < W / 2.0 && y < H / 2.0,
        "\u{e0b6}" => |x, y| ((W - x) / W).hypot((y - H / 2.0) / (H / 2.0)) <= 1.0,
        "\u{e0b4}" => |x, y| (x / W).hypot((y - H / 2.0) / (H / 2.0)) <= 1.0,
        _ => return None,
    })
}

fn paint(board: &Board, (width, height): (u16, u16), theme: &Theme) -> Canvas {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut drawn = Drawn::default();
    terminal.draw(|frame| drawn = board.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let (w, h) = (usize::from(CELL.0), usize::from(CELL.1));
    let mut canvas = Canvas::new(usize::from(width) * w, usize::from(height) * h);
    let cells = || {
        let at = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        at.map(|(x, y)| ((usize::from(x) * w, usize::from(y) * h), &buffer[(x, y)]))
    };
    let pixels = || (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
    for ((x, y), cell) in cells() {
        let (_, back) = theme.cell(cell);
        pixels().for_each(|(px, py)| canvas.blend(x + px, y + py, back, 1.0));
    }
    // Above the backgrounds and below the text, as Rex places it.
    if let Some(picture) = drawn.chips {
        let chips = picture.draw();
        let (left, top) = (
            usize::from(picture.area.x) * w,
            usize::from(picture.area.y) * h,
        );
        for (i, [r, g, b, a]) in chips.pixels.iter().enumerate() {
            let (x, y) = (i % chips.width, i / chips.width);
            canvas.blend(left + x, top + y, [*r, *g, *b], f32::from(*a) / 255.0);
        }
    }
    for ((x, y), cell) in cells() {
        let (text, _) = theme.cell(cell);
        if let Some(inside) = shape(cell.symbol()) {
            for (px, py) in pixels() {
                if inside(px as f32 + 0.5, py as f32 + 0.5) {
                    canvas.blend(x + px, y + py, text, 1.0);
                }
            }
            continue;
        }
        let bold = cell.modifier.contains(Modifier::BOLD);
        let font = if bold { &BOLD } else { &REGULAR };
        for c in cell.symbol().chars() {
            assert!(font.has_glyph(c), "no {c:?} in the bundled font");
            canvas.glyph(font, c, (x, y), (w, h), text);
        }
    }
    canvas
}

/// The picture in the file, as width and pixels.
fn read(path: &Path) -> Option<(usize, Vec<[u8; 4]>)> {
    let file = BufReader::new(File::open(path).ok()?);
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    Some((info.width as usize, data.as_chunks().0.to_vec()))
}

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src/board/phone/snapshots")
}

fn check(name: &str, canvas: &Canvas) {
    let path = folder().join(format!("{name}.png"));
    if std::env::var("SNAPSHOTS").is_ok_and(|v| v == "overwrite") {
        fs::write(&path, canvas.png().unwrap()).unwrap();
        return;
    }
    // Other processors may round the edge of a letter differently.
    let same = |(a, b): (&[u8; 4], &[u8; 4])| a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 4);
    let expected = read(&path);
    let equal = expected.is_some_and(|(width, pixels)| {
        width == canvas.width
            && pixels.len() == canvas.pixels.len()
            && pixels.iter().zip(&canvas.pixels).all(same)
    });
    if !equal {
        let new: PathBuf = std::env::temp_dir().join(format!("clabby-{name}.png"));
        fs::write(&new, canvas.png().unwrap()).unwrap();
        panic!(
            "the board looks different from {}\nnow: {}\nIf intended: SNAPSHOTS=overwrite cargo test -p clabby snapshot",
            path.display(),
            new.display()
        );
    }
}

/// A board with every kind of row, and labels on two lines.
fn board() -> Board {
    let states = ["refined", "ready", "in-progress"]
        .map(String::from)
        .to_vec();
    let mut board = Board::new("Demo", states);
    board.first = vec!["in-progress".into(), "ready".into()];
    board.starters = vec!["claude".into(), "codex".into()];
    board.starter = Some("codex".into());
    let mut rows = vec![
        with_session(row("GH-12", "in-progress"), SessionStatus::Running),
        with_session(row("GH-15", "in-progress"), SessionStatus::Running),
        row("GH-21", "ready"),
        row("GH-27", "refined"),
    ];
    let titles = [
        "Keep the focused button inside its outline",
        "Reconcile mandatory cleanup after a merge that somebody finished by hand",
        "Resume a verified workflow",
        "Run the terminal board on a phone",
    ];
    let labels = [
        ("area:phone-layout", "90caf9"),
        ("priority:high", "e53935"),
        ("type:feature", "a2eeef"),
        ("area:engine", "ededed"),
        ("status:refined", "c5def5"),
        ("dark", "0e2a16"),
    ];
    for (row, title) in rows.iter_mut().zip(titles) {
        row.issue.summary = title.into();
        row.issue.last_synced = None; // a time would change the picture
        row.issue.url = Some(format!("https://example.com/{}", row.issue.key));
        row.issue.labels = labels.map(|(name, _)| name.to_owned()).to_vec();
        row.issue.label_colors = labels.map(|(n, c)| (n.to_owned(), c.to_owned())).into();
    }
    board.ideas = true;
    board.set_narrow(true);
    let agents = [
        ("GH-12".to_owned(), Activity::NeedsPermission),
        ("GH-15".to_owned(), Activity::Working),
    ];
    board.set_agents(Ok(agents.into()));
    board.set_steps([("GH-15".to_owned(), Report::new(Step::Verifying, None))].into());
    board.set_rows(rows);
    board.others.configured = true;
    board.refinable = vec!["refined".into()];
    board.fresh = true;
    let blocked = ("status:blocked", "b60205");
    let others = [
        (
            "GH-33",
            "Phone crashes when the list is empty",
            vec![("status:ready", "0e8a16"), blocked],
        ),
        (
            "GH-30",
            "Let the operator search all issues by title, label and status without opening GitHub",
            [&labels[1..5], &[blocked]].concat(),
        ),
        (
            "GH-18",
            "Idea: a timeline of what every agent did today",
            vec![("roadmap", "d4c5f9")],
        ),
    ];
    let others = others.map(|(key, title, labels)| {
        let mut row = row(key, "");
        row.issue.summary = title.into();
        row.issue.url = Some(format!("https://github.com/o/r/issues/{key}"));
        row.issue.labels = labels.iter().map(|(name, _)| (*name).to_owned()).collect();
        let colors = labels
            .iter()
            .map(|(n, c)| ((*n).to_owned(), (*c).to_owned()));
        row.issue.label_colors = colors.collect();
        row
    });
    board.others.rows = Some(others.into());
    board.cell = Some(CELL);
    board
}

#[test]
fn snapshot_of_a_requeued_run() {
    let mut b = board();
    let key = "GH-21".to_owned();
    let mut rows = std::mem::take(&mut b.rows);
    let ready = rows.iter_mut().find(|r| r.issue.key == key).unwrap();
    *ready = with_session(ready.clone(), SessionStatus::Exited);
    ready.issue.diverged = true;
    ready.issue.labels = vec!["status:ready".into()];
    ready.issue.label_colors = [("status:ready".into(), "0e8a16".into())].into();
    b.agents.insert(key.clone(), Activity::Disconnected);
    b.requeued.insert(key.clone(), 7);
    b.set_rows(rows);
    b.selected = Some(key);
    check("requeued", &paint(&b, KEYBOARD, &LIGHT));
}

#[test]
fn snapshot_of_a_waiting_start() {
    let mut b = board();
    b.set_steps([("GH-15".to_owned(), Report::new(Step::Building, None))].into());
    b.selected = Some("GH-21".into());
    b.waiting.insert(
        "GH-21".into(),
        clabby_core::start::Wait {
            summary: "Waiting for #15 · overlapping files".into(),
            detail: "crates/core/src/start.rs\nFull capacity · #12, #15".into(),
        },
    );
    check("waiting", &paint(&b, KEYBOARD, &DARK));
    check("waiting-tall", &paint(&b, CLOSED, &LIGHT));
    b.set_narrow(false);
    check("waiting-wide", &paint(&b, WIDE, &DARK));
    b.details = Some(0);
    check("waiting-details", &paint(&b, (116, 24), &DARK));
}

/// The board on a computer, as the README shows it.
fn wide_board() -> Board {
    let states = ["refined", "ready", "in-progress", "in-review"];
    let mut board = Board::new("Demo", states.map(String::from).to_vec());
    let mut rows = vec![
        row("GH-41", "refined"),
        row("GH-43", "refined"),
        row("GH-38", "ready"),
        row("GH-40", "ready"),
        with_session(row("GH-31", "in-progress"), SessionStatus::Running),
        with_session(row("GH-35", "in-progress"), SessionStatus::Running),
        with_session(row("GH-27", "in-review"), SessionStatus::Running),
        with_session(row("GH-29", "in-review"), SessionStatus::Running),
    ];
    let titles = [
        "Search the issues",
        "Undo the last move",
        "Remember the column",
        "Shorten long labels",
        "Retry a failed sync",
        "Show the branch name",
        "Resume after a crash",
        "Warn about old data",
    ];
    // The board shows local time, so this looks the same in every time zone.
    let synced = "2026-01-15T09:30:00".parse::<chrono::NaiveDateTime>();
    let synced = synced.unwrap().and_local_timezone(chrono::Local).unwrap();
    for (n, (row, title)) in rows.iter_mut().zip(titles).enumerate() {
        row.issue.summary = title.into();
        row.issue.last_synced = Some(synced.to_utc());
        for session in &mut row.sessions {
            session.agent = Some(if n % 2 == 0 { "claude" } else { "codex" }.into());
        }
    }
    board.starter = Some("claude".into());
    board.ideas = true;
    board.fresh = true;
    board.synced_from = Some(synced.to_utc());
    let agents = [
        ("GH-31", Activity::Working),
        ("GH-35", Activity::NeedsPermission),
        ("GH-27", Activity::TurnFinished),
        ("GH-29", Activity::Working),
    ];
    board.set_agents(Ok(agents.map(|(key, a)| (key.to_owned(), a)).into()));
    let steps = [("GH-31", Step::Building), ("GH-29", Step::WaitingChecks)];
    board.set_steps(
        steps
            .map(|(key, step)| (key.to_owned(), Report::new(step, None)))
            .into(),
    );
    let reviews = [("GH-27", "#44 approved"), ("GH-29", "#45 checks running")];
    let reviews = reviews.map(|(key, text)| {
        let mut review = review(text, false);
        review.color = Some("1a7f37".into());
        (key.to_owned(), review)
    });
    board.set_reviews(Ok(reviews.into()));
    board.set_rows(rows);
    board.selected = Some("GH-35".into());
    board
}

/// Not snapbox's `file!`: in a nested git worktree that finds the outer checkout.
fn saved(name: &str) -> Data {
    let path = folder().join(format!("{name}.txt"));
    Data::read_from(&path, None).raw()
}

#[test]
fn snapshot_of_the_layout_as_text() {
    let mut board = board();
    board.cell = None;
    let text = |(width, height)| screen(&board, width, height);
    assert_data_eq!(text(CLOSED), saved("closed"));
    assert_data_eq!(text(KEYBOARD), saved("keyboard"));
    assert_data_eq!(text((40, 30)), saved("narrow"));
}

#[test]
fn snapshot_of_the_phone_board_in_both_themes_and_sizes() {
    let board = board();
    check("light", &paint(&board, CLOSED, &LIGHT));
    check("dark", &paint(&board, CLOSED, &DARK));
    check("light-keyboard", &paint(&board, KEYBOARD, &LIGHT));
    check("dark-keyboard", &paint(&board, KEYBOARD, &DARK));
}

#[test]
fn snapshot_of_the_other_issues() {
    let mut board = board();
    board.open_others();
    board.select_other("GH-30");
    check("others-light", &paint(&board, KEYBOARD, &LIGHT));
    check("others-dark", &paint(&board, KEYBOARD, &DARK));
    assert_data_eq!(screen(&board, KEYBOARD.0, KEYBOARD.1), saved("others"));
    board.set_narrow(false);
    assert_data_eq!(screen(&board, WIDE.0, 24), saved("others-wide"));
}

#[test]
fn an_update_or_a_failed_one_moves_nothing() {
    let mut board = board();
    let below = |board: &Board| {
        let screen = screen(board, KEYBOARD.0, KEYBOARD.1);
        screen.lines().skip(3).collect::<Vec<_>>().join("\n")
    };
    let expected = below(&board);
    board.updated = Some("Updated to 10.10.10".to_owned());
    assert_eq!(below(&board), expected);
    board.updated = None;
    board.notice = Some("Update failed, so 10.10.10 is back".to_owned());
    assert_eq!(below(&board), expected);
}

#[test]
fn snapshot_of_a_newer_major_version() {
    let mut board = board();
    board.release = Some(crate::update::newer_major("2.0.0"));
    check("release-light", &paint(&board, KEYBOARD, &LIGHT));
    check("release-dark", &paint(&board, KEYBOARD, &DARK));
}

#[test]
fn snapshot_of_the_wide_board_in_both_themes() {
    let board = wide_board();
    check("wide-light", &paint(&board, WIDE, &LIGHT));
    check("wide-dark", &paint(&board, WIDE, &DARK));
}

#[test]
fn snapshot_without_pictures_in_the_terminal() {
    let mut board = board();
    board.cell = None;
    check("dark-text-chips", &paint(&board, KEYBOARD, &DARK));
}

#[test]
fn chips_have_a_clear_gap_and_black_text_on_a_readable_color() {
    let board = board();
    let picture = Chips::new(&board.rows[0], 57, 2)
        .picture(0, 0, CELL, false)
        .unwrap();
    assert_eq!(picture.area.height, 2);
    let canvas = picture.draw();
    let row = |y: usize| &canvas.pixels[y * canvas.width..(y + 1) * canvas.width];
    // Only the tails of letters such as g reach into it.
    for y in 34..38 {
        assert!(
            row(y).iter().all(|p| p[3] == 0 || p[..3] == [0; 3]),
            "color in row {y}"
        );
    }
    assert!(canvas.pixels.contains(&[0, 0, 0, 255]));
    let mut out = vec![];
    picture.write(&mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.starts_with("\x1b7\x1b[1;1H\x1b_Ga=T,") && out.ends_with("\x1b\\\x1b8"));
    let sent: String = out
        .split("\x1b\\")
        .filter_map(|part| part.contains("\x1b_G").then_some(part.rsplit_once(";")?.1))
        .collect();
    use base64::prelude::{Engine, BASE64_STANDARD};
    assert_eq!(BASE64_STANDARD.decode(sent).unwrap(), canvas.png().unwrap());
}

/// Windows can put a new window title between two writes. Inside a picture's data, that
/// makes the terminal print the rest as text.
#[test]
fn each_piece_of_a_picture_is_one_console_write() {
    struct Writes(Vec<Vec<u8>>);
    impl std::io::Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.push(bytes.to_vec());
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let board = board();
    let picture = Chips::new(&board.rows[0], 57, 2)
        .picture(0, 0, CELL, false)
        .unwrap();
    let mut writes = Writes(vec![]);
    picture.write(&mut writes).unwrap();
    let pieces: Vec<_> = writes
        .0
        .iter()
        .filter(|w| w.windows(3).any(|w| w == b"\x1b_G"))
        .collect();
    assert!(pieces.len() > 1, "the picture needs several pieces");
    for piece in pieces {
        assert!(piece.ends_with(b"\x1b\\"), "a piece was split");
        // Rust splits longer writes to a Windows console.
        assert!(piece.len() <= 4096, "{} bytes", piece.len());
    }
}
