//! The compiled board in a real terminal (tmux), for what a fake one can't show: a real
//! terminal answers the program through the same input as the keys.
//!
//! Requires `tmux` 3.4 or newer, which also captures links, and `node`.
#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use assert_fs::prelude::*;
use assert_fs::TempDir;

type Size = (u16, u16);

const PHONE: Size = (57, 30);
const PHONE_WITHOUT_KEYBOARD: Size = (57, 53);
const NARROWEST_DESKTOP: Size = (80, 30);
const DESKTOP: Size = (160, 45);

/// A board in its own project and its own tmux server.
struct Board(TempDir);

impl Board {
    fn open(size: Size) -> Self {
        Self::of(Path::new(env!("CARGO_BIN_EXE_clabby")), "board", size)
    }

    /// Opened in a folder below the project.
    fn of(program: &Path, args: &str, size: Size) -> Self {
        let tmp = TempDir::new().unwrap();
        tmp.copy_from("../../docs/examples", &["tracker.mjs", "jira/*"])
            .unwrap();
        let project = tmp.child("jira");
        // Down only selects another issue on a desktop if there is one in the same column.
        let issues = project.child("issues.json");
        let text = std::fs::read_to_string(issues.path()).unwrap();
        issues
            .write_str(&text.replace("To Do", "In Progress"))
            .unwrap();
        let below = project.child("below");
        below.create_dir_all().unwrap();
        let board = Self(tmp);
        let (width, height) = (size.0.to_string(), size.1.to_string());
        board.tmux(&[
            "new-session",
            "-d",
            "-x",
            &width,
            "-y",
            &height,
            "-c",
            below.path().to_str().unwrap(),
            // Keeps the message on the screen if the board ends.
            &format!("'{}' {args}; echo closed; cat", program.display()),
        ]);
        board
    }

    /// Another project, closer to the folder that the board was opened in.
    fn add_nearer_project(&self) {
        let text = std::fs::read_to_string(self.0.child("jira/clabby.toml")).unwrap();
        let nearer = text.replace("Acme / Jira", "Nearer");
        assert_ne!(nearer, text);
        let file = self.0.child("jira/below/clabby.toml");
        file.write_str(&nearer).unwrap();
    }

    /// A project that was opened has a database.
    fn assert_nearer_project_is_closed(&self) {
        let data = self.0.child("jira/below/.clabby");
        assert!(!data.exists(), "a board opened the nearer project");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut tmux = Command::new("tmux");
        tmux.args(["-u", "-f", "/dev/null", "-S"])
            .arg(self.0.path().join("tmux"))
            .args(args)
            .env_remove("TMUX")
            // The board must not find the Rex pane that runs the tests.
            .env_remove("REX_BLOCK")
            // An installed board must not find real releases.
            .env("HTTPS_PROXY", "http://127.0.0.1:9");
        tmux
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = self.command(args).output().expect("this test needs tmux");
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "tmux {args:?}: {error}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn resize(&self, (width, height): Size) {
        self.tmux(&[
            "resize-window",
            "-x",
            &width.to_string(),
            "-y",
            &height.to_string(),
        ]);
    }

    /// The text with its colors and links, but without the time of the last sync.
    fn screen(&self) -> String {
        let screen = self.tmux(&["capture-pane", "-p", "-e"]);
        let lines = screen.lines().map(|line| match line.find("synced ") {
            Some(at) => &line[..at],
            None => line,
        });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// The board draws links after the text, so a screen only counts once it stays the same.
    fn wait(&self, expected: &str, done: impl Fn(&str) -> bool) -> String {
        self.wait_for(20, expected, done)
    }

    fn wait_for(&self, seconds: u64, expected: &str, done: impl Fn(&str) -> bool) -> String {
        let start = Instant::now();
        let mut last = String::new();
        loop {
            let screen = self.screen();
            if done(&screen) && screen == last {
                return screen;
            }
            let waited = start.elapsed();
            assert!(
                waited < Duration::from_secs(seconds),
                "expected {expected}, but the screen shows:\n{screen}"
            );
            std::thread::sleep(Duration::from_millis(50));
            last = screen;
        }
    }

    /// Waits for the board after its first sync.
    fn ready(&self) -> String {
        self.wait("a synced board", |screen| {
            screen.contains("PROJ-12") && !screen.contains("cached")
        })
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        let _ = self.command(&["kill-server"]).output();
    }
}

#[test]
fn board_survives_every_resize_and_leaves_nothing_behind() {
    let sizes = [PHONE, PHONE_WITHOUT_KEYBOARD, NARROWEST_DESKTOP, DESKTOP];
    // What a board that was never resized shows, before and after a key.
    let fresh = sizes.map(Board::open).map(|board| {
        let before = board.ready();
        board.tmux(&["send-keys", "Down"]);
        let after = board.wait("another selected issue", |screen| screen != before);
        (before, after)
    });
    assert!(fresh[0].0.contains("\x1b]8;;http"), "{}", fresh[0].0);

    let board = Board::open(PHONE);
    board.ready();
    // Every size after every other one.
    for to in [1, 0, 2, 0, 3, 1, 2, 1, 3, 2, 3, 0] {
        let (width, height) = sizes[to];
        let (before, after) = &fresh[to];
        board.resize(sizes[to]);
        board.wait(&format!("a clean {width}x{height}:\n{before}\n"), |s| {
            s == before
        });
        board.tmux(&["send-keys", "Down"]);
        board.wait(&format!("after a key:\n{after}\n"), |s| s == after);
        board.tmux(&["send-keys", "Up"]);
        board.wait(&format!("after a key:\n{before}\n"), |s| s == before);
    }
}

#[test]
fn opening_an_installed_board_leaves_backups_alone() {
    let install = TempDir::new().unwrap();
    let program = install.child("clabby");
    put(program.path(), &release("0.1.0 (first1)"));
    let backups = ["clabby.0.old", "clabby.99.old"];
    for name in backups {
        install.child(name).write_str(name).unwrap();
    }
    let board = Board::of(program.path(), "board", PHONE);
    board.ready();
    for name in backups {
        install.child(name).assert(name);
    }
}

/// Boards of an installed program, 0.1.0, that gets this new version while they are open.
/// Returns them once they show `news`, with their screens from before.
fn update(next: &[u8], news: &str) -> (TempDir, [(Board, String); 2]) {
    let install = TempDir::new().unwrap();
    let program = install.child("clabby");
    put(program.path(), &release("0.1.0 (first1)"));
    let boards = [("board", DESKTOP), ("--config ../clabby.toml board", PHONE)];
    let boards = boards.map(|(args, size)| Board::of(program.path(), args, size));
    let boards = boards.map(|board| {
        let before = board.ready();
        board.tmux(&["send-keys", "Down"]);
        let selected = board.wait("another selected issue", |screen| screen != before);
        // A restart must not find this one instead.
        board.add_nearer_project();
        (board, selected)
    });
    // Like another board of the same install does it.
    put(program.path(), next);
    for (board, _) in &boards {
        board.wait_for(100, news, |screen| screen.contains(news));
    }
    (install, boards)
}

/// This program as if it was that release. Both texts have the same length.
fn release(version: &str) -> Vec<u8> {
    let mut program = std::fs::read(env!("CARGO_BIN_EXE_clabby")).unwrap();
    let source = clabby::VERSION.as_bytes();
    assert_eq!(source.len(), version.len());
    let mut at = 0;
    while let Some(next) = program[at..]
        .windows(source.len())
        .position(|bytes| bytes == source)
    {
        at += next;
        program[at..at + source.len()].copy_from_slice(version.as_bytes());
    }
    assert_ne!(at, 0);
    program
}

fn put(program: &Path, content: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let new = program.with_extension("put");
    std::fs::write(&new, content).unwrap();
    std::fs::set_permissions(&new, PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::rename(new, program).unwrap();
}

/// The processes that run the installed program.
fn processes(install: &TempDir) -> usize {
    let running = std::fs::read_dir("/proc").unwrap().flatten();
    let programs = running.filter_map(|p| std::fs::read_link(p.path().join("exe")).ok());
    programs.filter(|p| p.starts_with(install.path())).count()
}

fn files(install: &TempDir) -> Vec<String> {
    let files = std::fs::read_dir(install.path()).unwrap().flatten();
    let mut files: Vec<_> = files
        .map(|f| f.file_name().into_string().unwrap())
        .collect();
    files.sort();
    files
}

#[test]
fn untouched_boards_restart_into_an_update_as_they_were() {
    let (install, boards) = update(&release("0.2.0 (second)"), "Updated to 0.2.0");
    // Where tmux resets a color doesn't show.
    let shown = |screen: &str| screen.replace("\x1b[0m", "");
    for (board, before) in &boards {
        board.wait(&format!("the same as before:\n{before}\n"), |s| {
            shown(s) == shown(before)
        });
        board.assert_nearer_project_is_closed();
    }
    assert_eq!(files(&install), ["clabby", "clabby.update"]);
    assert_eq!(
        processes(&install),
        4,
        "a board and the process that waits for it"
    );
    for (board, _) in &boards {
        board.tmux(&["send-keys", "q"]);
        board.wait("a normal terminal", |screen| screen.contains("closed"));
        board.tmux(&["send-keys", "echoed", "Enter"]);
        // Once by the terminal, which a board turns off, and once by `cat`.
        board.wait("typed text", |s| s.matches("echoed").count() == 2);
    }
    assert_eq!(processes(&install), 0);
}

#[test]
fn a_board_whose_project_is_gone_says_so_and_opens_no_other() {
    let install = TempDir::new().unwrap();
    let program = install.child("clabby");
    put(program.path(), &release("0.1.0 (first1)"));
    let board = Board::of(program.path(), "board", DESKTOP);
    board.ready();
    board.add_nearer_project();
    std::fs::remove_file(board.0.child("jira/clabby.toml")).unwrap();
    put(program.path(), &release("0.2.0 (second)"));
    let news = "could not update: restore clabby.toml";
    board.wait_for(100, news, |screen| screen.contains(news));
    let log = board.0.child("jira/.clabby/clabby.log");
    let log = std::fs::read_to_string(log.path()).unwrap();
    assert!(log.contains("jira/clabby.toml is missing"), "{log}");
    board.assert_nearer_project_is_closed();
}

#[test]
fn a_version_that_does_not_start_gives_way_to_the_previous_one() {
    let broken = b"#!/bin/sh\n[ \"$1\" = --version ] && echo 'clabby 0.2.0 (second)'\nexit 1\n";
    let news = "Update failed, so 0.1.0 is back";
    let (install, _boards) = update(broken, news);
    let program = install.child("clabby");
    let version = Command::new(program.path()).arg("--version").output();
    assert_eq!(version.unwrap().stdout, b"clabby 0.1.0 (first1)\n");
    assert_eq!(files(&install), ["clabby", "clabby.update"]);
    assert_eq!(processes(&install), 4);
}
