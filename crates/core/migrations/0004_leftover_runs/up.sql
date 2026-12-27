-- A run whose folder was still in use is released too, so its issue can be started again.
DROP INDEX idx_runs_open;
CREATE UNIQUE INDEX idx_runs_open ON runs(issue_key) WHERE state NOT IN ('released', 'leftover');
