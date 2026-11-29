-- Every version a role skill went through (core-agents, skill versions): the shipped text of a
-- built-in or template agent, the user's edits and imported files. `rev` is the agent's
-- `skill_rev` that version had; the core adds the rows of agents that predate this table.
CREATE TABLE agent_skill_versions (
    id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL,
    rev INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('built_in', 'user_edit', 'imported')),
    body_md TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE (agent_id, rev)
);

-- The switch-offs (their `at`) whose one-time notice was shown (`agent_switched_off_ack`),
-- apart from `switched_off_call_types` so an acknowledgement never blocks the switch-off's Undo.
ALTER TABLE agents ADD COLUMN switch_acks TEXT NOT NULL DEFAULT '[]';
