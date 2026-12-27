UPDATE runs SET state = 'released' WHERE state = 'leftover';
DROP INDEX idx_runs_open;
CREATE UNIQUE INDEX idx_runs_open ON runs(issue_key) WHERE state <> 'released';
