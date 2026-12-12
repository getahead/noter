ALTER TABLE audit_log ADD COLUMN recipient_kind TEXT;
ALTER TABLE audit_log ADD COLUMN grant_id TEXT;
ALTER TABLE audit_log ADD COLUMN command_or_tool_name TEXT;
CREATE INDEX audit_log_external_grant ON audit_log (grant_id, ts)
  WHERE recipient_kind = 'external' AND kind = 'tool_result';

CREATE TABLE external_mcp_delete_evidence (
  operation_id TEXT NOT NULL,
  grant_id TEXT NOT NULL REFERENCES external_mcp_grants(id),
  change_id TEXT NOT NULL REFERENCES changes(id),
  call_id TEXT NOT NULL,
  access_level TEXT NOT NULL CHECK (access_level = 'delete'),
  privacy_mode TEXT NOT NULL CHECK (privacy_mode IN ('cloud_allowed', 'cloud_redacted')),
  privacy_class TEXT NOT NULL CHECK (privacy_class = 'normal'),
  sensitive INTEGER NOT NULL CHECK (sensitive = 0),
  PRIMARY KEY (operation_id, call_id)
);
