//! Clabby's own warnings, errors and crashes, as one JSON object per line for agents to read.
//!
//! Core and the board only emit `tracing` events (§7); [`Log`] writes them. An event with
//! `recovered = true` is not written: it says that the check it names works again, so that
//! its next failure is news.

use std::backtrace::Backtrace;
use std::collections::HashMap;
use std::error::Error;
use std::fmt::{self, Debug, Display, Formatter};
use std::fs::{self, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::panic::{self, PanicHookInfo};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use chrono::Local;
use clabby::Command;
use clabby_core::config::Config;
use serde_json::{json, Map, Value};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::filter::{filter_fn, EnvFilter, FilterExt};
use tracing_subscriber::layer::{Context, SubscriberExt};
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::Layer;

/// Events that stay off stderr, because the command or the board shows the failure itself.
const LOG_ONLY: &str = "clabby::log_only";

const CRASH: &str = "crash";

const MAX_BYTES: u64 = 1_000_000;

type Entry = Map<String, Value>;

pub struct Log {
    path: PathBuf,
    /// Fields that every entry has.
    context: Entry,
    /// Whether the command does the same checks again and again.
    repeats: bool,
    /// The last failure of each check, by [`id`].
    failing: Mutex<HashMap<[String; 3], Value>>,
    /// The issue that the command is about and its worktree, for a crash.
    subject: OnceLock<Entry>,
}

/// Log to a file beside the database from now on, including crashes.
pub fn install(config: &Config, command: &Command) -> &'static Log {
    let board = matches!(command, Command::Board);
    let repeats = board || matches!(command, Command::Cron(_));
    let log: &'static Log = Box::leak(Box::new(Log::new(config, repeats)));

    let shown = if board {
        EnvFilter::new("off")
    } else {
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"))
    };
    let printed = filter_fn(|event| {
        event.target() != LOG_ONLY && event.fields().field("recovered").is_none()
    });
    let stderr = tracing_subscriber::fmt::layer()
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .with_filter(shown.and(printed));
    let _ = tracing_subscriber::registry()
        .with(log)
        .with(stderr)
        .try_init();

    let default = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if log.crash(info) {
            // Unlike `eprintln!`, this can't crash again when stderr is closed.
            let _ = writeln!(
                io::stderr(),
                "Clabby crashed; the details are in {}",
                log.path.display()
            );
        } else {
            default(info);
        }
    }));
    log
}

/// Why something can't be done although nothing is broken, such as a pane that was closed.
/// The operator still sees it, but the log is for faults.
#[derive(Debug)]
pub struct Expected(pub String);

impl Display for Expected {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Log a failed `check` that is shown elsewhere, if at all, or note that it works.
pub fn outcome<T>(
    check: &str,
    issue: Option<&str>,
    worktree: Option<&str>,
    result: &anyhow::Result<T>,
) {
    match result {
        Ok(_) => tracing::debug!(target: LOG_ONLY, recovered = true, check, issue),
        Err(e) if e.is::<Expected>() => {}
        Err(e) => {
            let error: &(dyn Error + 'static) = e.as_ref();
            tracing::error!(target: LOG_ONLY, check, issue, worktree, error, "{check} failed");
        }
    }
}

/// Note that repeated work ran to its end, so that its next crash is news.
pub fn no_crash() {
    outcome(CRASH, None, None, &Ok(()));
}

impl Log {
    pub fn new(config: &Config, repeats: bool) -> Self {
        let project = std::path::absolute(&config.root_dir);
        let project = project.unwrap_or_else(|_| config.root_dir.clone());
        let command: Vec<_> = std::env::args_os()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        let mut context = Entry::new();
        context.insert("version".into(), env!("CARGO_PKG_VERSION").into());
        context.insert("command".into(), command.into());
        let cwd = std::env::current_dir().ok();
        context.insert(
            "cwd".into(),
            json!(cwd.map(|dir| dir.to_string_lossy().into_owned())),
        );
        context.insert("project".into(), project.to_string_lossy().into());
        Log {
            path: config.db_file().with_file_name("clabby.log"),
            context,
            repeats,
            failing: Mutex::default(),
            subject: OnceLock::new(),
        }
    }

    /// Say which issue the command is about.
    pub fn about(&self, issue: &str, worktree: Option<String>) {
        let mut subject = Entry::new();
        subject.insert("issue".into(), issue.into());
        subject.extend(worktree.map(|path| ("worktree".into(), path.into())));
        let _ = self.subject.set(subject);
    }

    fn crash(&self, info: &PanicHookInfo) -> bool {
        let mut entry = self.subject.get().cloned().unwrap_or_default();
        let message = info.payload_as_str().unwrap_or("unknown panic");
        entry.insert("message".into(), message.into());
        entry.insert("check".into(), CRASH.into());
        let location = info.location().map(ToString::to_string);
        entry.insert("location".into(), json!(location));
        let backtrace = Backtrace::force_capture().to_string();
        entry.insert("backtrace".into(), backtrace.into());
        self.write(CRASH, LOG_ONLY, entry)
    }

    /// Whether the entry is in the log, now or since an earlier repetition.
    fn write(&self, severity: &str, target: &str, mut entry: Entry) -> bool {
        entry.entry("causes").or_insert_with(|| json!([]));
        let failure = ["message", "causes", "location"].map(|name| entry.get(name).cloned());
        let failure = json!(failure);
        let id = id(target, &entry);
        // Held while writing, so that two threads don't both rotate the file.
        let mut failing = self.failing.lock().unwrap_or_else(PoisonError::into_inner);
        if self.repeats && failing.get(&id) == Some(&failure) {
            return true;
        }
        let mut line = self.context.clone();
        line.insert("time".into(), Local::now().to_rfc3339().into());
        line.insert("severity".into(), severity.into());
        line.extend(entry);
        let written = self.append(&format!("{}\n", Value::Object(line))).is_ok();
        if written {
            failing.insert(id, failure);
        }
        written
    }

    fn append(&self, line: &str) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        // ponytail: two Clabby processes that rotate at the same moment can lose the old
        // log; take a file lock if that ever matters.
        if fs::metadata(&self.path).is_ok_and(|file| file.len() >= MAX_BYTES) {
            // If this fails the log keeps growing, which beats losing the entry.
            let _ = fs::rename(&self.path, self.path.with_extension("log.old"));
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        // One write, so that lines of several processes don't mix.
        file.write_all(line.as_bytes())
    }
}

/// What tells failures apart: the event's target, its check, and the issue or else the
/// tracker item that it is about.
fn id(target: &str, entry: &Entry) -> [String; 3] {
    let text = |name: &str| entry.get(name).and_then(Value::as_str);
    let about = text("issue").or_else(|| text("item"));
    [Some(target), text("check"), about].map(|part| part.unwrap_or_default().to_owned())
}

impl<S: Subscriber> Layer<S> for &'static Log {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let meta = event.metadata();
        let severity = match *meta.level() {
            Level::ERROR => Some("error"),
            Level::WARN => Some("warning"),
            _ if meta.fields().field("recovered").is_none() => return,
            _ => None, // it works again
        };
        let mut fields = Fields::default();
        event.record(&mut fields);
        if let Some(severity) = severity {
            self.write(severity, meta.target(), fields.0);
        } else {
            let mut failing = self.failing.lock().unwrap_or_else(PoisonError::into_inner);
            failing.remove(&id(meta.target(), &fields.0));
        }
    }
}

#[derive(Default)]
struct Fields(Entry);

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.record_str(field, &format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.insert(field.name().to_owned(), value.into());
    }

    fn record_error(&mut self, _: &Field, error: &(dyn Error + 'static)) {
        let causes = std::iter::successors(Some(error), |e| (*e).source());
        let causes: Vec<_> = causes.map(ToString::to_string).collect();
        self.0.insert("causes".to_owned(), causes.into());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use anyhow::{anyhow, Context as _, Result};
    use tracing::subscriber::DefaultGuard;

    /// Log what this thread does to the project, as a board does, until the guard is dropped.
    pub(crate) fn capture(config: &Config) -> DefaultGuard {
        // With a single subscriber, `tracing` lets whichever thread reaches an event first
        // decide for all threads whether anyone wants it. A second one prevents that.
        static SECOND: OnceLock<tracing::Dispatch> = OnceLock::new();
        SECOND.get_or_init(|| tracing::Dispatch::new(tracing_subscriber::registry()));
        let log: &'static Log = Box::leak(Box::new(Log::new(config, true)));
        tracing_subscriber::registry().with(log).set_default()
    }

    pub(crate) fn entries(config: &Config) -> Vec<Value> {
        let text = fs::read_to_string(config.db_file().with_file_name("clabby.log"));
        let text = text.unwrap_or_default();
        text.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn project() -> (assert_fs::TempDir, Config) {
        use assert_fs::prelude::*;
        let tmp = assert_fs::TempDir::new().unwrap();
        tmp.copy_from("tests/fixtures", &["*"]).unwrap();
        let config = Config::load(tmp.path().join("clabby.toml")).unwrap();
        (tmp, config)
    }

    #[test]
    fn a_repeated_failure_is_logged_again_only_after_it_changed_or_recovered() {
        let (_tmp, config) = project();
        let _guard = capture(&config);
        let fail = |issue: &str, cause: &'static str| {
            let result: Result<()> = Err(anyhow!(cause)).context("no answer");
            outcome("start", Some(issue), Some("wt"), &result);
        };
        let works = |issue: &str| outcome("start", Some(issue), None, &Ok(()));
        fail("A-1", "offline");
        fail("A-1", "offline");
        fail("A-2", "offline"); // another issue is another failure
        works("A-2");
        fail("A-1", "offline");
        fail("A-1", "login expired"); // only the cause differs
        fail("A-1", "offline");
        works("A-1");
        fail("A-1", "offline");

        let entries = entries(&config);
        let logged: Vec<_> = entries
            .iter()
            .map(|e| {
                (
                    e["issue"].as_str().unwrap(),
                    e["causes"][1].as_str().unwrap(),
                )
            })
            .collect();
        let expected = [
            ("A-1", "offline"),
            ("A-2", "offline"),
            ("A-1", "login expired"),
            ("A-1", "offline"),
            ("A-1", "offline"),
        ];
        assert_eq!(logged, expected);
        assert_eq!(entries[0]["causes"][0], "no answer");
        assert_eq!(entries[0]["worktree"], "wt");
        assert_eq!(entries[0]["severity"], "error");
        assert_eq!(entries[0]["message"], "start failed");
    }

    #[tokio::test]
    async fn a_bad_tracker_item_is_logged_again_only_after_a_sync_could_read_it() {
        let (tmp, config) = project();
        let _guard = capture(&config);
        let db = clabby_core::db::Db::connect(config.db_file())
            .await
            .unwrap();
        let file = tmp.path().join("issues.json");
        let good: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        let mut bad = good.clone();
        bad[1]["fields"]["summary"] = Value::Null;
        bad[2]["key"] = Value::Null;
        let mut moved = bad.clone();
        moved.as_array_mut().unwrap().swap(0, 1);
        let mut one_fixed = bad.clone();
        one_fixed[1] = good[1].clone();

        let mut unnamed = bad.clone();
        for item in unnamed.as_array_mut().unwrap() {
            item["key"] = Value::Null;
        }

        let bus = clabby_core::events::EventBus::new();
        let mut counts = vec![];
        let syncs = [
            &bad, &moved, &one_fixed, &bad, &good, &bad, &unnamed, &unnamed,
        ];
        for items in syncs {
            fs::write(&file, items.to_string()).unwrap();
            clabby_core::sync::sync(&db, &config, &bus).await.unwrap();
            counts.push(entries(&config).len());
        }
        assert_eq!(counts, [2, 2, 2, 3, 3, 5, 7, 7]);
        assert_eq!(entries(&config)[0]["issue"], "PROJ-31");
        assert_eq!(entries(&config)[1].get("issue"), None);
    }

    #[test]
    fn a_full_log_replaces_the_old_one() {
        let (_tmp, config) = project();
        let _guard = capture(&config);
        let path = config.db_file().with_file_name("clabby.log");
        let old = path.with_file_name("clabby.log.old");
        let fail = |text: &'static str| outcome::<()>("sync", None, None, &Err(anyhow!(text)));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&old, "older").unwrap();
        let full = "x".repeat(usize::try_from(MAX_BYTES).unwrap() - 1);
        fs::write(&path, &full).unwrap();
        fail("one");
        assert_eq!(fs::read_to_string(&old).unwrap(), "older", "not full yet");
        fail("two");
        assert!(fs::read_to_string(&old).unwrap().starts_with(&full));
        assert_eq!(entries(&config).len(), 1);
        assert_eq!(entries(&config)[0]["causes"][0], "two");

        // It can't be rotated: the entry still arrives.
        fs::remove_file(&old).unwrap();
        fs::create_dir_all(old.join("in the way")).unwrap();
        fs::write(&path, format!("{full}x\n")).unwrap();
        fail("three");
        assert!(fs::read_to_string(&path).unwrap().contains("three"));
    }
}
