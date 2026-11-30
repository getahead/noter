-- Copilot cards and what happened to them (DESIGN-core cpt-noter-dbtable-cards).
-- Beside the design's columns: `agent` (the badge as shown), `state`, `solicited`, `lang` and
-- `item_id` (the pin-created item), which a reloaded window needs to rebuild a `CardView`.
-- shortcut: agent_id has no FK until the agents table lands (FEATURE core-agents).
-- item_id has no FK: an undone pin removes the item and restores the card in one transaction.
CREATE TABLE cards (
  id            TEXT PRIMARY KEY,
  call_id       TEXT NOT NULL REFERENCES calls (id) ON DELETE CASCADE,
  agent_id      TEXT NOT NULL,
  agent         TEXT NOT NULL,
  kind          TEXT NOT NULL CHECK (kind IN ('ask', 'answer', 'context', 'pin', 'catch_up', 'carry_forward')),
  title         TEXT NOT NULL,
  body          TEXT,
  provenance    TEXT,
  merged_agents TEXT NOT NULL DEFAULT '[]',
  state         TEXT NOT NULL CHECK (state IN
                  ('queued', 'streaming', 'shown', 'held', 'pinned', 'dismissed', 'expired')),
  solicited     INTEGER NOT NULL DEFAULT 0 CHECK (solicited IN (0, 1)),
  lang          TEXT NOT NULL,
  created_at    INTEGER NOT NULL,
  shown_at      INTEGER,
  expired_at    INTEGER,
  outcome       TEXT CHECK (outcome IN ('pinned', 'dismissed', 'expired', 'dropped_late')),
  expiry_reason TEXT CHECK (expiry_reason IN ('timeout', 'topic_changed')),
  rating        TEXT CHECK (rating IN ('up', 'down')),
  used          INTEGER NOT NULL DEFAULT 0 CHECK (used IN (0, 1)),
  item_id       TEXT,
  llm_run_id    TEXT,
  tick_id       TEXT
);
CREATE INDEX cards_call ON cards (call_id, created_at);
