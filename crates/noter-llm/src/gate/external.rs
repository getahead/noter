use std::ops::Range;

use noter_db::{rusqlite::Transaction, Insert};
use noter_protocol::ExternalGrantId;

use super::*;

#[derive(Clone)]
pub struct ExternalGate {
    grant: ExternalGrantId,
    map: RunMap,
}

#[derive(Clone)]
pub struct RedactedSpan {
    pub stored: Range<u32>,
    pub released: Range<u32>,
}

pub struct ExternalAudit<'a> {
    pub destination: &'a str,
    pub command: &'a str,
    pub call: Option<&'a str>,
    pub payload: &'a [u8],
    pub redacted: bool,
    pub at: TimestampMs,
}

impl ExternalGate {
    pub(crate) fn new(grant: ExternalGrantId) -> Self {
        Self {
            grant,
            map: RunMap {
                map_id: ulid::Ulid::generate().to_string(),
                pseudonyms: false,
                names: Vec::new(),
                placeholders: Placeholders::default(),
            },
        }
    }

    pub fn remember_names(&mut self, names: Vec<String>) {
        for name in names {
            if !name.trim().is_empty() {
                self.map.pseudonym(&name);
            }
        }
    }

    pub fn restore(&self, text: &str) -> Option<String> {
        static PSEUDONYM: OnceLock<Regex> = OnceLock::new();
        let pattern =
            PSEUDONYM.get_or_init(|| Regex::new(r"\bPerson [0-9]+\b").expect("valid regex"));
        let mut output = String::new();
        let mut end = 0;
        for matched in pattern.find_iter(text) {
            output.push_str(&text[end..matched.start()]);
            let (_, original) = self.map.names.iter().find(|(p, _)| p == matched.as_str())?;
            output.push_str(original);
            end = matched.end();
        }
        output.push_str(&text[end..]);
        Some(output)
    }

    pub fn redactor(&mut self, mode: PrivacyMode, pseudonymise: bool) -> ExternalRedactor<'_> {
        ExternalRedactor {
            names: pseudonymise
                .then(|| name_pattern(&self.map.names))
                .flatten(),
            map: &mut self.map,
            redact: mode == PrivacyMode::CloudRedacted,
        }
    }

    /// Add the audit row to the caller's release transaction.
    pub fn audit(&self, tx: &Transaction<'_>, result: ExternalAudit<'_>) -> Result<(), CoreError> {
        Insert {
            table: "audit_log",
            values: vec![
                ("id", json!(format!("aud_{}", ulid::Ulid::generate()))),
                ("ts", json!(result.at.0)),
                ("kind", json!("tool_result")),
                ("what", json!(AuditWhat::EvidenceLookup)),
                ("destination", json!(result.destination)),
                ("recipient_kind", json!("external")),
                ("grant_id", json!(self.grant.as_str())),
                ("command_or_tool_name", json!(result.command)),
                ("call_id", json!(result.call)),
                ("bytes_out", json!(result.payload.len())),
                ("payload_hash", json!(hex(&Sha256::digest(result.payload)))),
                (
                    "redaction_map_id",
                    json!(result.redacted.then_some(&self.map.map_id)),
                ),
            ],
        }
        .execute(tx)
    }
}

pub struct ExternalRedactor<'a> {
    names: Option<Regex>,
    map: &'a mut RunMap,
    redact: bool,
}

impl ExternalRedactor<'_> {
    pub fn name_pseudonym(&self, name: &str) -> Option<&str> {
        self.names.as_ref()?;
        self.map
            .names
            .iter()
            .find(|(_, original)| original == name)
            .map(|(alias, _)| alias.as_str())
    }

    pub fn redact(&mut self, text: &str) -> (String, Vec<RedactedSpan>) {
        let mut replacements = std::collections::BTreeMap::<usize, (usize, String)>::new();
        let patterns = if self.redact {
            patterns()
        } else {
            &patterns()[..1]
        };
        for (pattern, label) in patterns {
            for found in pattern.find_iter(text) {
                if vacant(&replacements, found.range()) {
                    let placeholder = self.map.placeholders.placeholder(found.as_str(), label);
                    replacements.insert(found.start(), (found.end(), placeholder));
                }
            }
        }
        if let Some(names) = &self.names {
            for found in names.find_iter(text) {
                if vacant(&replacements, found.range()) {
                    if let Some((pseudonym, _)) = self
                        .map
                        .names
                        .iter()
                        .find(|(_, name)| name == found.as_str())
                    {
                        replacements.insert(found.start(), (found.end(), pseudonym.clone()));
                    }
                }
            }
        }
        let mut output = String::new();
        let mut spans = Vec::new();
        let (mut last, mut stored, mut released) = (0, 0, 0);
        for (start, (end, replacement)) in replacements {
            let prefix = &text[last..start];
            let prefix_units = prefix.encode_utf16().count() as u32;
            stored += prefix_units;
            released += prefix_units;
            output.push_str(prefix);
            let stored_end = stored + text[start..end].encode_utf16().count() as u32;
            let released_end = released + replacement.encode_utf16().count() as u32;
            output.push_str(&replacement);
            spans.push(RedactedSpan {
                stored: stored..stored_end,
                released: released..released_end,
            });
            (last, stored, released) = (end, stored_end, released_end);
        }
        output.push_str(&text[last..]);
        (output, spans)
    }
}

fn vacant(
    replacements: &std::collections::BTreeMap<usize, (usize, String)>,
    range: Range<usize>,
) -> bool {
    !replacements
        .range(..range.end)
        .next_back()
        .is_some_and(|(_, (end, _))| *end > range.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_audit_requires_the_callers_release_transaction() {
        let mut conn = noter_db::rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE audit_log (id, ts, kind, what, destination, recipient_kind, grant_id,
             command_or_tool_name, call_id, bytes_out, payload_hash, redaction_map_id)",
        )
        .unwrap();
        let gate = ExternalGate::new(ExternalGrantId::new("grant_test"));
        let audit = || ExternalAudit {
            destination: "Client",
            command: "list_commands",
            call: None,
            payload: b"frame",
            redacted: true,
            at: TimestampMs(10),
        };
        let release = conn.transaction().unwrap();
        gate.audit(&release, audit()).unwrap();
        release.rollback().unwrap();
        let rows: i64 = conn
            .query_row("SELECT count(*) FROM audit_log", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }
}
