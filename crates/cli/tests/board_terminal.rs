//! The compiled board in a real terminal (tmux), for what a fake one can't show: a real
//! terminal answers the program through the same input as the keys.
//!
//! Requires `tmux` 3.4 or newer, which also captures links, and `node`.
#![cfg(target_os = "linux")]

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
            project.path().to_str().unwrap(),
            // Keeps the message on the screen if the board ends.
            &format!("'{}' board; cat", env!("CARGO_BIN_EXE_clabby")),
        ]);
        board
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut tmux = Command::new("tmux");
        tmux.args(["-u", "-f", "/dev/null", "-S"])
            .arg(self.0.path().join("tmux"))
            .args(args)
            .env_remove("TMUX")
            // The board must not find the Rex pane that runs the tests.
            .env_remove("REX_BLOCK");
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
        let start = Instant::now();
        let mut last = String::new();
        loop {
            let screen = self.screen();
            if done(&screen) && screen == last {
                return screen;
            }
            let waited = start.elapsed();
            assert!(
                waited < Duration::from_secs(20),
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
