use noter_protocol::model::{ExternalGrant, ExternalGrantLevel, ExternalGrantSetLevelArgs};
use noter_protocol::{CoreError, ErrorCode, ErrorDetail, ExternalGrantId, Rev, TimestampMs};
use rusqlite::{params, Connection, OptionalExtension, Row, TransactionBehavior};

use crate::{internal, Store};

impl Store {
    pub fn external_grants(&self) -> Result<Vec<ExternalGrant>, CoreError> {
        self.read(|conn| {
            let mut query = conn.prepare(
                "SELECT g.id, g.client_label, g.access_level, g.rev, g.created_at,
                        (SELECT MAX(a.ts) FROM audit_log a WHERE a.grant_id = g.id
                         AND a.recipient_kind = 'external' AND a.kind = 'tool_result')
                 FROM external_mcp_grants g WHERE g.revoked_at IS NULL ORDER BY g.created_at, g.id",
            )?;
            let rows = query.query_map([], grant_row)?;
            rows.collect()
        })
    }

    pub fn active_external_grant(
        &self,
        id: &ExternalGrantId,
    ) -> Result<Option<ExternalGrant>, CoreError> {
        self.read(|conn| active_grant(conn, id))
    }

    pub fn create_external_grant(
        &self,
        grant: ExternalGrant,
        token_hash: [u8; 32],
    ) -> Result<ExternalGrant, CoreError> {
        self.on_writer(move |conn| {
            // @cpt-begin:cpt-noter-state-core-external-mcp-grant:p1:inst-state-create
            conn.execute(
                "INSERT INTO external_mcp_grants (id, client_label, access_level, rev, token_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    grant.id.as_str(),
                    grant.client_label,
                    level_name(grant.access_level),
                    grant.rev.0,
                    token_hash.as_slice(),
                    grant.created_at.0,
                ],
            )
            .map_err(internal)?;
            // @cpt-end:cpt-noter-state-core-external-mcp-grant:p1:inst-state-create
            Ok(grant)
        })
    }

    pub fn set_external_grant_level(
        &self,
        args: ExternalGrantSetLevelArgs,
    ) -> Result<ExternalGrant, CoreError> {
        self.on_writer(move |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            let mut grant = active_grant(&tx, &args.grant_id)
                .map_err(internal)?
                .ok_or_else(missing)?;
            if grant.rev != args.rev {
                return Err(
                    CoreError::new(ErrorCode::Conflict, "the grant changed").with_detail(
                        ErrorDetail::Conflict {
                            current_rev: grant.rev,
                        },
                    ),
                );
            }
            grant.rev = Rev(grant
                .rev
                .0
                .checked_add(1)
                .ok_or_else(|| internal("grant revision exhausted"))?);
            grant.access_level = args.access_level;
            // @cpt-begin:cpt-noter-state-core-external-mcp-grant:p1:inst-state-change-level
            tx.execute(
                "UPDATE external_mcp_grants SET access_level = ?1, rev = ?2 WHERE id = ?3",
                params![
                    level_name(grant.access_level),
                    grant.rev.0,
                    grant.id.as_str()
                ],
            )
            .map_err(internal)?;
            tx.commit().map_err(internal)?;
            // @cpt-end:cpt-noter-state-core-external-mcp-grant:p1:inst-state-change-level
            Ok(grant)
        })
    }

    pub fn revoke_external_grant(
        &self,
        id: ExternalGrantId,
        now: TimestampMs,
    ) -> Result<(), CoreError> {
        self.on_writer(move |conn| {
            // @cpt-begin:cpt-noter-state-core-external-mcp-grant:p1:inst-state-revoke
            let rows = conn.execute(
                "UPDATE external_mcp_grants SET revoked_at = COALESCE(revoked_at, ?1) WHERE id = ?2",
                params![now.0, id.as_str()],
            ).map_err(internal)?;
            // @cpt-end:cpt-noter-state-core-external-mcp-grant:p1:inst-state-revoke
            if rows == 0 {
                return Err(missing());
            }
            Ok(())
        })
    }

    pub fn verify_external_grant(
        &self,
        token_hash: &[u8; 32],
    ) -> Result<Option<ExternalGrantId>, CoreError> {
        self.read(|conn| {
            let mut query = conn.prepare(
                "SELECT id, token_hash FROM external_mcp_grants WHERE revoked_at IS NULL",
            )?;
            let mut rows = query.query([])?;
            let mut matched = None;
            while let Some(row) = rows.next()? {
                let stored: [u8; 32] = row.get(1)?;
                // Work through every byte and every active digest, including after a match.
                let difference = stored
                    .iter()
                    .zip(token_hash)
                    .fold(0, |diff, (a, b)| std::hint::black_box(diff | (a ^ b)));
                if difference == 0 {
                    matched = Some(row.get::<_, String>(0)?);
                }
            }
            Ok(matched.map(ExternalGrantId::new))
        })
    }
}

pub fn active_grant(
    conn: &Connection,
    id: &ExternalGrantId,
) -> rusqlite::Result<Option<ExternalGrant>> {
    conn.query_row(
        "SELECT id, client_label, access_level, rev, created_at, NULL
         FROM external_mcp_grants WHERE id = ?1 AND revoked_at IS NULL",
        [id.as_str()],
        grant_row,
    )
    .optional()
}

fn grant_row(row: &Row<'_>) -> rusqlite::Result<ExternalGrant> {
    let level: String = row.get(2)?;
    let access_level = match level.as_str() {
        "read" => ExternalGrantLevel::Read,
        "edit" => ExternalGrantLevel::Edit,
        "delete" => ExternalGrantLevel::Delete,
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    Ok(ExternalGrant {
        id: ExternalGrantId::new(row.get::<_, String>(0)?),
        client_label: row.get(1)?,
        access_level,
        rev: Rev(row.get(3)?),
        created_at: TimestampMs(row.get(4)?),
        last_used_at: row.get::<_, Option<i64>>(5)?.map(TimestampMs),
    })
}

fn level_name(level: ExternalGrantLevel) -> &'static str {
    match level {
        ExternalGrantLevel::Read => "read",
        ExternalGrantLevel::Edit => "edit",
        ExternalGrantLevel::Delete => "delete",
    }
}

fn missing() -> CoreError {
    CoreError::new(ErrorCode::NotFound, "access grant not found")
}
