-- JSON object of label name to RRGGBB, for the labels whose color the tracker reports.
ALTER TABLE issues ADD COLUMN label_colors TEXT NOT NULL DEFAULT '{}';
