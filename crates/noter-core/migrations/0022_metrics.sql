-- Local measurements and their nightly roll-ups (DESIGN-core cpt-noter-dbtable-metrics; the roll-up
-- table is the PRD's `metric_rollups`). No transcript text, prompt bodies or credentials: ids,
-- stage names and numbers only.
-- shortcut: agent_id has no FK, so a deleted agent keeps its past measurements.
CREATE TABLE metrics (
  id          TEXT PRIMARY KEY,
  ts          INTEGER NOT NULL,
  call_id     TEXT REFERENCES calls (id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  stage       TEXT NOT NULL DEFAULT '',
  component   TEXT NOT NULL DEFAULT '',
  value       REAL NOT NULL,
  unit        TEXT NOT NULL,
  agent_id    TEXT,
  tick_id     TEXT,
  llm_run_id  TEXT REFERENCES llm_runs (id) ON DELETE SET NULL,
  dropout_ms  INTEGER
);
CREATE INDEX metrics_call ON metrics (call_id, ts);
CREATE INDEX metrics_tick ON metrics (tick_id);
CREATE INDEX metrics_name_ts ON metrics (name, ts);

-- One row per day and group. The grouping columns are NOT NULL (an empty string is "none"): SQLite
-- treats NULLs in a key as distinct, which would let a retried roll-up double-count.
CREATE TABLE metric_rollups (
  day       TEXT NOT NULL,
  name      TEXT NOT NULL,
  stage     TEXT NOT NULL DEFAULT '',
  component TEXT NOT NULL DEFAULT '',
  agent_id  TEXT NOT NULL DEFAULT '',
  p50       REAL NOT NULL,
  p95       REAL NOT NULL,
  count     INTEGER NOT NULL,
  PRIMARY KEY (day, name, stage, component, agent_id)
);
