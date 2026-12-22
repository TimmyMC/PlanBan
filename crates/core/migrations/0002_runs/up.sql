-- One row per managed start of an issue, saved before any external effect so an
-- interrupted start can be reconciled. `terminal` is opaque driver data.
CREATE TABLE runs (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    issue_key     TEXT NOT NULL,
    agent         TEXT NOT NULL,
    state         TEXT NOT NULL,
    branch        TEXT NOT NULL,
    worktree_path TEXT NOT NULL,
    terminal      TEXT,
    session_id    INTEGER,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);
-- The duplicate-claim guard: at most one unreleased run per issue.
CREATE UNIQUE INDEX idx_runs_open ON runs(issue_key) WHERE state <> 'released';
