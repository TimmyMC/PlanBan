//! Configuration model — the entire workflow lives here, not in code (§5, §11).
//!
//! A different team adopts Clabby by writing a different `clabby.toml` + hook
//! scripts. The engine must never grow a type that only makes sense for one
//! tracker or one agent.

use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{Error, Result};

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub project: ProjectConfig,
    pub tracker: TrackerConfig,
    #[serde(default)]
    pub states: Vec<StateConfig>,
    #[serde(default)]
    pub agents: HashMap<String, AgentConfig>,
    #[serde(default)]
    pub cron: Vec<CronConfig>,

    /// Workflow transitions (Milestone 2). Moving an issue across a column boundary
    /// runs the matching transition's steps under gate-with-override.
    #[serde(default)]
    pub transitions: Vec<TransitionConfig>,

    /// Lifecycle hooks — best-effort side effects (notifications, logging). Use
    /// required steps, not hooks, for anything that must gate a transition.
    #[serde(default)]
    pub hooks: HooksConfig,

    /// How to start an agent on an issue in its own workspace. Off when absent.
    #[serde(default)]
    pub start: Option<StartConfig>,

    /// How to open a conversation with the operator that refines an issue. Off when absent.
    #[serde(default)]
    pub refine: Option<RefineConfig>,

    /// Absolute path of the config file's directory. Filled in by [`Config::load`];
    /// not part of the TOML. Relative paths in config resolve against this.
    #[serde(skip)]
    pub root_dir: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProjectConfig {
    pub name: String,
    #[serde(default = "default_db_path")]
    pub db_path: String,
    /// Base directory under which issue worktrees are created.
    #[serde(default)]
    pub worktrees_dir: Option<String>,
    /// Repository the worktrees are derived from (defaults to the config dir).
    #[serde(default)]
    pub repo_dir: Option<String>,
}

fn default_db_path() -> String {
    ".clabby/clabby.db".to_string()
}

/// Command templates that talk to the external issue tracker. All vendor
/// specifics (Jira, GitHub, Azure Boards) live in these strings (§5).
#[derive(Debug, Clone, Deserialize)]
pub struct TrackerConfig {
    /// Command that prints the issue list as JSON to stdout. `{{ jql }}` available.
    pub fetch: String,
    /// Command that pushes a status change. `{{ key }}` and `{{ status }}` available.
    #[serde(default)]
    pub push: Option<String>,
    /// The query string substituted into `fetch` as `{{ jql }}`.
    #[serde(default)]
    pub jql: String,
    /// How to read issues out of the fetch command's JSON. Keeps the engine
    /// agnostic to any tracker's response shape.
    pub map: TrackerMap,
}

/// Dotted paths into the tracker's JSON. `items` points at the array; the rest
/// are relative to each element. Supports `a.b.c` and array indexing `a.0.b`.
#[derive(Debug, Clone, Deserialize)]
pub struct TrackerMap {
    pub items: String,
    /// The array of open issues that `items` leaves out, such as those outside the workflow.
    /// They are read with the paths below, except for a status, and never stored.
    #[serde(default)]
    pub others: Option<String>,
    pub key: String,
    pub summary: String,
    pub status: String,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub labels: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StateConfig {
    pub name: String,
    /// Optional grouping (e.g. "todo"/"in-progress"/"done") for display.
    #[serde(default)]
    pub category: Option<String>,
}

/// A spawnable agent harness. Just a command template + environment (§5).
#[derive(Debug, Clone, Deserialize)]
pub struct AgentConfig {
    pub cmd: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
}

/// Managed starts. Command templates see `key`, `branch` and `worktree_path`;
/// issue text is deliberately not available to them.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartConfig {
    /// Status an issue must have in the tracker to be started.
    pub from: String,
    /// Status pushed to the tracker to claim it.
    pub claim: String,
    /// Eligibility check. Any non-zero exit refuses the start.
    pub check: String,
    /// Prints the key of an issue the board should start by itself, or nothing. Sees the
    /// undelivered work as `running`, a list with `key`, `branch` and `worktree_path`, so
    /// that it can avoid an issue that would conflict with it.
    #[serde(default)]
    pub next: Option<String>,
    /// Ask even at capacity, with `full` set, for JSON {key, waiting} instead of a key.
    #[serde(default)]
    pub next_report: bool,
    /// Automatic starts stop while this many issues have undelivered work. Starts
    /// by hand count, but are never refused.
    #[serde(default = "default_max_parallel")]
    pub max_parallel: usize,
    /// Commit or ref new branches start from.
    pub base: String,
    /// Optional command that updates `base` first.
    #[serde(default)]
    pub refresh: Option<String>,
    /// Branch name template.
    pub branch: String,
    /// Default entry of `launch`.
    pub agent: String,
    /// Interactive agents by name, as argument-list templates run without a shell.
    pub launch: HashMap<String, Vec<String>>,
    /// Reports which work was delivered: sees `runs`, a list with `key`, `branch`,
    /// `worktree_path` and `head`, and prints the `head` of each delivered one.
    #[serde(default)]
    pub delivered: Option<String>,
    /// Reports how far the reviews of all started issues have come. Sees `runs`, a list
    /// with `key`, `branch` and `worktree_path`, and prints one JSON object with
    /// `{"text": "...", "attention": false}` by key, without the issues that have none.
    /// An optional `"fixable": true` holds the attention back while the issue's agent works.
    /// An optional `"color": "RRGGBB"` puts a dot in that color before the text.
    /// `{"error": "..."}` says that this one could not be read.
    #[serde(default)]
    pub review: Option<String>,
    /// Ignored directories or files that may be deleted with a workspace.
    #[serde(default)]
    pub disposable: Vec<String>,
}

/// Refining an issue with the operator before work can start. It claims nothing and
/// needs no workspace; what changes in the tracker is up to the launched program.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefineConfig {
    /// Statuses an issue can be refined from.
    pub from: Vec<String>,
    /// Interactive agents by name, as argument-list templates that see only `key`. The one
    /// to use is chosen as for a start, so [`StartConfig::agent`] is the default.
    pub launch: HashMap<String, Vec<String>>,
    /// The same for a new idea, which has no `key` yet. Off when empty.
    #[serde(default)]
    pub idea: HashMap<String, Vec<String>>,
    /// Directory to run it in, relative to the config file.
    #[serde(default)]
    pub cwd: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CronConfig {
    /// 6-field cron expression (sec min hour day month weekday).
    pub schedule: String,
    /// A built-in action name the driver knows how to run (e.g. "sync").
    pub action: String,
}

fn default_max_parallel() -> usize {
    1
}

fn default_true() -> bool {
    true
}

/// A workflow transition between two statuses, with the ordered steps to run.
#[derive(Debug, Clone, Deserialize)]
pub struct TransitionConfig {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub steps: Vec<StepConfig>,
}

/// One step in a transition. Exactly one of `cmd` / `agent` should be set.
#[derive(Debug, Clone, Deserialize)]
pub struct StepConfig {
    /// Stable identifier, used in audit/override.
    pub id: String,
    /// A command template to run (rendered against the transition context).
    #[serde(default)]
    pub cmd: Option<String>,
    /// Alternatively, the name of an `[agents.*]` entry to run as a managed session.
    #[serde(default)]
    pub agent: Option<String>,
    /// Required steps gate the transition; optional steps log and continue on failure.
    #[serde(default = "default_true")]
    pub required: bool,
    /// Optional minijinja guard expression; when false, the step is skipped.
    #[serde(default)]
    pub when: Option<String>,
}

/// Best-effort lifecycle hooks (command templates).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct HooksConfig {
    #[serde(default)]
    pub pre_transition: Vec<String>,
    #[serde(default)]
    pub post_transition: Vec<String>,
    #[serde(default)]
    pub on_step_fail: Vec<String>,
}

impl Config {
    /// Parse a config file and record its directory for relative-path resolution.
    pub fn load(path: impl AsRef<Path>) -> Result<Config> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::config(format!("reading {}: {e}", path.display())))?;
        let mut cfg: Config = toml::from_str(&text)?;
        cfg.root_dir = path
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        cfg.validate()?;
        Ok(cfg)
    }

    /// Search the current directory and its ancestors for `clabby.toml`.
    pub fn discover(start: impl AsRef<Path>) -> Result<Config> {
        let start = start.as_ref();
        for dir in start.ancestors() {
            let candidate = dir.join("clabby.toml");
            if candidate.is_file() {
                return Config::load(candidate);
            }
        }
        Err(Error::config(format!(
            "no clabby.toml found in {} or any parent directory",
            start.display()
        )))
    }

    fn validate(&self) -> Result<()> {
        if self.tracker.fetch.trim().is_empty() {
            return Err(Error::config("tracker.fetch must not be empty"));
        }
        // States are optional in M1 (sync discovers them), but if present, names
        // must be unique so column mapping is unambiguous.
        let mut seen = std::collections::HashSet::new();
        for s in &self.states {
            if !seen.insert(&s.name) {
                return Err(Error::config(format!("duplicate state name: {}", s.name)));
            }
        }
        Ok(())
    }

    /// Resolve a possibly-relative path against the config directory.
    pub fn resolve_path(&self, p: &str) -> PathBuf {
        let path = Path::new(p);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root_dir.join(path)
        }
    }

    /// Absolute path to the SQLite database file.
    pub fn db_file(&self) -> PathBuf {
        self.resolve_path(&self.project.db_path)
    }

    /// Directory for new worktrees.
    pub fn worktrees_dir(&self) -> PathBuf {
        let dir = self.project.worktrees_dir.as_deref();
        self.resolve_path(dir.unwrap_or("../clabby-worktrees"))
    }

    /// Repo the worktrees come from (defaults to the config directory).
    pub fn repo_dir(&self) -> PathBuf {
        match &self.project.repo_dir {
            Some(p) => self.resolve_path(p),
            None => self.root_dir.clone(),
        }
    }

    /// Find the configured transition for a `from` -> `to` move, if any.
    pub fn find_transition(&self, from: &str, to: &str) -> Option<&TransitionConfig> {
        self.transitions
            .iter()
            .find(|t| t.from == from && t.to == to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal but valid config. `transitions` is appended verbatim so each test
    /// can declare exactly the from/to pairs it asserts on.
    fn cfg_with_transitions(transitions: &str) -> Config {
        let toml = format!(
            r#"
            [project]
            name = "t"
            [tracker]
            fetch = "echo"
            [tracker.map]
            items = "i"
            key = "k"
            summary = "s"
            status = "st"
            {transitions}
            "#
        );
        toml::from_str(&toml).expect("test config should parse")
    }

    #[test]
    fn find_transition_matches_on_both_endpoints() {
        // Three transitions that share endpoints so a lookup that ignores either
        // `from` or `to` (a flipped `==`/`&&`) would pick the wrong one.
        let cfg = cfg_with_transitions(
            r#"
            [[transitions]]
            from = "A"
            to = "B"
            [[transitions]]
            from = "B"
            to = "C"
            [[transitions]]
            from = "A"
            to = "C"
            "#,
        );

        // Exact match on both endpoints picks the right transition.
        assert_eq!(
            cfg.find_transition("A", "B").map(|t| t.to.as_str()),
            Some("B")
        );
        assert_eq!(
            cfg.find_transition("A", "C").map(|t| t.to.as_str()),
            Some("C")
        );
        assert_eq!(
            cfg.find_transition("B", "C").map(|t| t.from.as_str()),
            Some("B")
        );

        // No transition matches `from` alone (kills `to ==`/`&&`->`||`): a config
        // has A->B and A->C, but no A->Z.
        assert!(cfg.find_transition("A", "Z").is_none());
        // No transition matches `to` alone (kills `from ==`/`&&`->`||`): C is a
        // valid target, but never from Z.
        assert!(cfg.find_transition("Z", "C").is_none());
        // Nothing matches at all.
        assert!(cfg.find_transition("X", "Y").is_none());
    }

    #[test]
    fn validate_rejects_empty_fetch() {
        let mut cfg = cfg_with_transitions("");
        cfg.tracker.fetch = "   ".to_string(); // whitespace-only is still "empty"
        assert!(cfg.validate().is_err());

        cfg.tracker.fetch = "echo".to_string();
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn validate_rejects_duplicate_state_names() {
        let mut cfg = cfg_with_transitions("");
        cfg.states = vec![
            StateConfig {
                name: "todo".to_string(),
                category: None,
            },
            StateConfig {
                name: "todo".to_string(),
                category: None,
            },
        ];
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn validate_accepts_unique_state_names() {
        // The positive case is what pins the duplicate check's `!`: a config whose
        // states are all distinct must validate. (Dropping the `!` would flip the
        // check to error on the *first* sight of any state.)
        let mut cfg = cfg_with_transitions("");
        cfg.states = vec![
            StateConfig {
                name: "todo".to_string(),
                category: None,
            },
            StateConfig {
                name: "done".to_string(),
                category: None,
            },
        ];
        assert!(cfg.validate().is_ok());
    }

    #[test]
    fn db_path_defaults_when_unspecified() {
        // ProjectConfig omits db_path -> the serde default fills it in.
        let cfg = cfg_with_transitions("");
        assert_eq!(cfg.project.db_path, ".clabby/clabby.db");
    }

    #[test]
    fn steps_are_required_by_default() {
        // A step that omits `required` must default to true: required steps gate
        // the transition, so the safe default is the gating one (§2).
        let cfg = cfg_with_transitions(
            r#"
            [[transitions]]
            from = "A"
            to = "B"
            [[transitions.steps]]
            id = "check"
            cmd = "echo hi"
            "#,
        );
        let step = &cfg.transitions[0].steps[0];
        assert!(
            step.required,
            "a step without `required` must default to true"
        );
    }
}
