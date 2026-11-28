-- The council registry (cpt-noter-dbtable-agents). The core seeds the six built-in roles on
-- open. `skill_md` and `skill_rev` hold the last committed role skill, so History keeps the
-- previous body; `template` names what an added agent's skill resets to.
CREATE TABLE agents (
    id TEXT PRIMARY KEY,
    rev INTEGER NOT NULL DEFAULT 1,
    name TEXT NOT NULL,
    badge TEXT NOT NULL,
    builtin INTEGER NOT NULL DEFAULT 0,
    template TEXT,
    skill_path TEXT NOT NULL,
    skill_md TEXT NOT NULL,
    skill_rev INTEGER NOT NULL DEFAULT 1,
    runtime TEXT NOT NULL,
    model TEXT NOT NULL,
    effort TEXT NOT NULL,
    tools TEXT NOT NULL DEFAULT '[]',
    call_types TEXT NOT NULL DEFAULT '[]',
    budget_share INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 0,
    ord INTEGER NOT NULL,
    switched_off_call_types TEXT NOT NULL DEFAULT '[]'
);

-- Live and post-call council mode per call type; a type without a row uses the settings default.
CREATE TABLE council_modes (
    id TEXT PRIMARY KEY,
    rev INTEGER NOT NULL DEFAULT 1,
    live TEXT NOT NULL,
    post_call TEXT NOT NULL
);
