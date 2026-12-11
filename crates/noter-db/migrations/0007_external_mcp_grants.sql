CREATE TABLE external_mcp_grants (
  id           TEXT PRIMARY KEY NOT NULL,
  client_label TEXT NOT NULL,
  access_level TEXT NOT NULL CHECK (access_level IN ('read', 'edit', 'delete')),
  rev          INTEGER NOT NULL CHECK (rev > 0),
  token_hash   BLOB NOT NULL UNIQUE CHECK (typeof(token_hash) = 'blob' AND length(token_hash) = 32),
  created_at   INTEGER NOT NULL,
  revoked_at   INTEGER
);
