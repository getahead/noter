-- Closing or supporting evidence for items (DESIGN-core cpt-noter-dbtable-evidence): a Jira Done, a
-- merged pull request or a later call. `closed_item` is 1 on the one row of an automatic closure.
CREATE TABLE evidence (
  id           TEXT PRIMARY KEY,
  item_id      TEXT NOT NULL REFERENCES items (id) ON DELETE CASCADE,
  source       TEXT NOT NULL CHECK (source IN ('jira', 'bitbucket', 'github', 'call')),
  -- A key, a pull request URL or a span.
  ref          TEXT NOT NULL,
  summary      TEXT NOT NULL,
  confidence   TEXT NOT NULL CHECK (confidence IN ('high', 'medium', 'low')),
  dated_at     INTEGER NOT NULL,
  collected_at INTEGER NOT NULL,
  closed_item  INTEGER NOT NULL DEFAULT 0 CHECK (closed_item IN (0, 1))
);
CREATE INDEX evidence_item ON evidence (item_id);
