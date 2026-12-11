//! Settings IPC for grants to external MCP clients.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::common::{ExternalGrantId, Rev, TimestampMs};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ExternalGrantLevel {
    Read,
    Edit,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExternalGrant {
    pub id: ExternalGrantId,
    pub client_label: String,
    pub access_level: ExternalGrantLevel,
    pub rev: Rev,
    pub created_at: TimestampMs,
    pub last_used_at: Option<TimestampMs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExternalGrantList {
    pub grants: Vec<ExternalGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExternalGrantCreateArgs {
    pub client_label: String,
    pub access_level: ExternalGrantLevel,
}

/// The token appears only in this reply. Avoid printing the reply in diagnostics.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExternalGrantCreated {
    pub grant: ExternalGrant,
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExternalGrantSetLevelArgs {
    pub grant_id: ExternalGrantId,
    pub access_level: ExternalGrantLevel,
    pub rev: Rev,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ExternalGrantIdArgs {
    pub grant_id: ExternalGrantId,
}
