//! clabby-core — the engine.
//!
//! Constitution §7: this crate has **no** UI/Tauri dependency. The CLI, cron, and
//! (later) the Tauri app are thin drivers over these modules. §11: nothing here
//! encodes a specific workflow — that lives in `Config` (clabby.toml) and hooks.

#![warn(clippy::all)]
#![forbid(unsafe_code)]
// Enforce the no-panic-in-production rule (§ error handling); tests may unwrap freely.
#![cfg_attr(not(test), warn(clippy::unwrap_used, clippy::expect_used))]
#![warn(clippy::dbg_macro)]
// Pedantic/style noise stays opt-out so velocity isn't taxed if pedantic is enabled later.
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::module_name_repetitions)]

pub mod audit;
pub mod config;
pub mod db;
pub mod engine;
pub mod error;
pub mod events;
pub mod git;
pub mod jsonpath;
pub mod model;
pub mod overview;
pub mod runner;
mod schema;
pub mod session;
pub mod start;
pub mod sync;
pub mod template;

pub use config::Config;
pub use db::Db;
pub use error::{Error, Result};
pub use events::{Event, EventBus};
pub use model::{
    GitState, Issue, Run, RunState, Session, SessionKind, SessionStatus, StepRun, StepStatus,
    TransitionRun, TransitionStatus, Worktree,
};
