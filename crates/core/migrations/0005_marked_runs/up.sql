-- Whether the run's workspace carries Clabby's mark. Older workspaces have none.
ALTER TABLE runs ADD COLUMN marked INTEGER NOT NULL DEFAULT 0;
