// @cpt-interface:cpt-noter-interface-mcp-tools:p1
//! noter-mcp tools and the noter-mcp ↔ core socket protocol
//! (`cpt-noter-interface-mcp-tools`).
//!
//! noter-mcp runs only locally and is never exposed to the network (O2). It is a
//! stdio child of Claude Code or Codex for one run, speaks MCP over stdio to the
//! CLI and JSON-RPC 2.0 over the core's Unix socket with a per-run token; it never
//! opens a TCP port and never opens the database (the core is the only writer).
//! The core's socket handler is part of the egress gate: for a run on a cloud
//! runtime, every tool result is redacted with the run's map and pseudonyms and
//! gets an `audit_log` row (`kind = tool_result`, linked by `llm_run_id`) before
//! it is returned. Each tool's input and output schema
//! is exported from these types into `contracts/mcp-tools.schema.json` and
//! served by noter-mcp in `tools/list`.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::common::{
    AudioChannel, CallId, CallTypeId, ChunkId, DocumentId, ItemId, Lang, LocalDate, OffsetMs,
    PersonId, SegmentId, TimestampMs, TopicId,
};
use crate::ipc::ExternalAccess;
use crate::skills::CardCandidate;

/// Tool names exactly as the CLIs see them (`mcp__noter__<name>`).
///
/// Live MCP sources (the user's own MCP servers) are never put in a run's MCP config. Only in
/// privacy mode "Cloud allowed" (owner decision D1), and only for post-call runs and Ask (never
/// live ticks), noter-mcp also relays their tools as `live_<source>_<tool>`: it starts the
/// server with its own transport and credentials and writes an `audit_log` row of kind `lookup`
/// through the core before forwarding each call. noter-mcp itself still opens no network port.
pub const TOOLS: &[(&str, bool)] = &[
    // (name, writes) — write tools only stage changes for the user.
    ("search_calls", false),
    ("search_documents", false),
    ("get_transcript_span", false),
    ("get_person", false),
    ("get_decisions", false),
    ("get_open_items", false),
    ("get_screen_context", false),
    ("pin_item", true),
    ("propose_correction", true),
    ("emit_card", true),
];

/// Arguments for the external `invoke_command` tool. Typed dispatch validates the object.
// @cpt-dod:cpt-noter-dod-core-external-mcp-contract-tool-schemas:p1
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InvokeCommandInput {
    pub command: String,
    pub args: BTreeMap<String, serde_json::Value>,
}

/// What `invoke_command` returns: the invoked command's typed IPC result, inside an object so
/// the tool's MCP output schema has an object root.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InvokeCommandOutput {
    #[schemars(schema_with = "any_value")]
    pub result: serde_json::Value,
}

/// An empty schema object: any JSON value. MCP needs every output property to be an object
/// schema, and schemars writes `true` for an unconstrained value.
fn any_value(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::Schema::default()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ListCommandsOutput {
    pub commands: Vec<ExternalCommand>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExternalCommand {
    pub name: String,
    pub args: String,
    pub result: String,
    pub access_level: ExternalAccess,
    #[serde(default)]
    pub args_schema: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub result_schema: serde_json::Map<String, serde_json::Value>,
}

// Schemars uses format annotations for primitive ranges, which JSON Schema
// validators may ignore. Serialized structs also have a fixed set of fields.
fn constrain_wire_schema(schema: &mut schemars::Schema, result: bool) {
    use serde_json::Value;

    let bounds = match schema.get("format").and_then(Value::as_str) {
        Some("uint8") => Some((0, u8::MAX.into())),
        Some("uint16") => Some((0, u16::MAX.into())),
        Some("uint32") => Some((0, u32::MAX.into())),
        Some("uint64") => Some((0, u64::MAX)),
        Some("int8") => Some((i8::MIN.into(), i8::MAX as u64)),
        Some("int16") => Some((i16::MIN.into(), i16::MAX as u64)),
        Some("int32") => Some((i32::MIN.into(), i32::MAX as u64)),
        Some("int64") => Some((i64::MIN, i64::MAX as u64)),
        _ => None,
    };
    if let Some((min, max)) = bounds {
        let schema = schema.ensure_object();
        schema.entry("minimum").or_insert_with(|| min.into());
        schema.entry("maximum").or_insert_with(|| max.into());
    }
    if result
        && schema.get("type").and_then(Value::as_str) == Some("object")
        && ["additionalProperties", "allOf", "anyOf", "oneOf", "$ref"]
            .iter()
            .all(|keyword| schema.get(*keyword).is_none())
    {
        schema.insert("additionalProperties".into(), false.into());
    }
    schemars::transform::transform_subschemas(
        &mut |child: &mut schemars::Schema| {
            constrain_wire_schema(child, result);
        },
        schema,
    );
}

// Serde accepts nested structs as sequences in declaration order. JSON Schema's
// object properties are unordered, so keep the wire order explicit here.
fn allow_positional_struct(schema: &mut serde_json::Value, fields: &[&str]) {
    use serde_json::{json, Value};

    let required = schema["required"].as_array();
    let min_items = fields
        .iter()
        .rposition(|name| {
            required.is_some_and(|required| required.iter().any(|field| field == *name))
        })
        .map_or(0, |index| index + 1);
    let properties = schema["properties"].as_object().expect("struct properties");
    assert_eq!(
        properties.len(),
        fields.len(),
        "positional struct fields changed"
    );
    let prefix_items: Vec<_> = fields
        .iter()
        .map(|name| properties[*name].clone())
        .collect();
    let object = std::mem::take(schema);
    *schema = json!({
        "anyOf": [object, {
            "type": "array",
            "prefixItems": prefix_items,
            "minItems": min_items,
            "items": Value::Bool(false)
        }]
    });
}

fn external_argument_schema(name: &str, schema: &mut schemars::Schema) {
    use serde_json::json;

    if matches!(name, "transcript_split_segment" | "transcript_fix_term") {
        *schema
            .pointer_mut("/properties/release_token")
            .expect("release token") = json!({
            "type": "string",
            "description": "Token of the selected segment's current released view on this connection."
        });
        schema
            .pointer_mut("/required")
            .and_then(serde_json::Value::as_array_mut)
            .expect("required command fields")
            .push(json!("release_token"));
    }
    let Some(defs) = schema
        .pointer_mut("/$defs")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    if name == "item_edit" {
        for field in ["linked_issue", "is_engineering"] {
            defs["ItemPatch"]["properties"][field] = json!({
                "type": "null",
                "description": "External callers may omit this field or leave it unchanged with null."
            });
        }
        defs.remove("OptionalText");
    }
    if matches!(
        name,
        "transcript_rename_speaker" | "transcript_name_speakers" | "transcript_split_segment"
    ) {
        // Keep the Serde variants available for diagnosing malformed input. The
        // external gate checks that the existing person is on the specified call.
        defs["PersonRef"]["not"] = json!({
            "type": "object",
            "required": ["type"],
            "properties": {"type": {"const": "new"}}
        });
        defs["PersonRef"]["description"] =
            json!("Reference to an existing person already named on a speaker of this call.");
    }
    for (name, fields) in [
        (
            "CallFilter",
            &[
                "people",
                "call_types",
                "tags",
                "languages",
                "from",
                "to",
                "has_open_items",
            ][..],
        ),
        (
            "ItemFilter",
            &[
                "call_id",
                "person_id",
                "topic_id",
                "kinds",
                "statuses",
                "reviews",
                "due_before",
            ],
        ),
        (
            "ItemPatch",
            &[
                "text",
                "kind",
                "owner",
                "due",
                "linked_issue",
                "is_engineering",
                "topic_id",
            ],
        ),
        ("PageRequest", &["cursor", "limit"]),
        (
            "PersonPatch",
            &[
                "display_name",
                "short_name",
                "email",
                "role",
                "org",
                "aliases",
                "notes",
            ],
        ),
        ("SpeakerAssignment", &["speaker_id", "person"]),
        ("TextRange", &["start", "end"]),
        ("TimeSpan", &["call_id", "channel", "t0_ms", "t1_ms"]),
    ] {
        if let Some(def) = defs.get_mut(name) {
            allow_positional_struct(def, fields);
        }
    }
}

impl ExternalCommand {
    pub(crate) fn of<A: JsonSchema, R: JsonSchema>(
        name: &str,
        args: &str,
        result: &str,
        access_level: ExternalAccess,
    ) -> Self {
        use schemars::generate::SchemaSettings;
        // Keep discovery in sync with the gate's result projections. The three
        // projected top-level structs omit their local fields in their schema derives.
        let result = match name {
            "item_get" => "ExternalItemDetail",
            "call_get" => "ExternalCallDetail",
            "outputs_get" => "ExternalCallOutputs",
            "proposals_list" => "Page<ExternalProposalRow>",
            "today_get" => "ExternalTodayView",
            _ => result,
        };
        let mut args_schema = SchemaSettings::draft2020_12()
            .for_deserialize()
            .into_generator()
            .into_root_schema_for::<A>();
        let mut result_schema = SchemaSettings::draft2020_12()
            .for_serialize()
            .into_generator()
            .into_root_schema_for::<R>();
        if matches!(name, "proposals_list" | "today_get") {
            // SpanDelta is also reachable through unprojected results.
            let span = result_schema
                .pointer_mut(&format!(
                    "/$defs/{}",
                    crate::model::SpanDelta::schema_name()
                ))
                .expect("projected result contains span deltas");
            let properties = span["properties"].as_object_mut().expect("span properties");
            properties.remove("before");
            properties.remove("after");
            span["required"]
                .as_array_mut()
                .expect("required span fields")
                .retain(|field| !matches!(field.as_str(), Some("before" | "after")));
        }
        result_schema.insert("title".into(), result.into());
        external_argument_schema(name, &mut args_schema);
        constrain_wire_schema(&mut args_schema, false);
        constrain_wire_schema(&mut result_schema, true);
        Self {
            name: name.into(),
            args: args.into(),
            result: result.into(),
            access_level,
            args_schema: std::mem::take(args_schema.ensure_object()),
            result_schema: std::mem::take(result_schema.ensure_object()),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpCallFilter {
    #[serde(default)]
    pub people: Vec<PersonId>,
    #[serde(default)]
    pub call_types: Vec<CallTypeId>,
    #[serde(default)]
    pub from: Option<LocalDate>,
    #[serde(default)]
    pub to: Option<LocalDate>,
    #[serde(default)]
    pub languages: Vec<Lang>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchCallsInput {
    pub query: String,
    #[serde(default)]
    pub filter: McpCallFilter,
    /// Default 8, maximum 30.
    pub k: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CallHit {
    pub call_id: CallId,
    pub call_title: String,
    pub call_date: LocalDate,
    pub t0_ms: OffsetMs,
    pub t1_ms: OffsetMs,
    /// Speaker-prefixed lines ("Anna: …"); cite these ids as evidence.
    pub segment_ids: Vec<SegmentId>,
    pub text: String,
    pub strong: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchCallsOutput {
    pub hits: Vec<CallHit>,
    pub keyword_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchDocumentsInput {
    pub query: String,
    pub k: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DocumentHit {
    pub document_id: DocumentId,
    pub chunk_id: ChunkId,
    pub title: String,
    pub heading_path: Vec<String>,
    pub source_name: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchDocumentsOutput {
    pub hits: Vec<DocumentHit>,
    /// Sensitive sources are never returned to a cloud runtime.
    pub sensitive_skipped: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GetTranscriptSpanInput {
    pub call_id: CallId,
    pub t0_ms: OffsetMs,
    pub t1_ms: OffsetMs,
    pub channel: Option<AudioChannel>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpanLine {
    pub segment_id: SegmentId,
    pub t0_ms: OffsetMs,
    pub speaker: String,
    pub lang: Lang,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GetTranscriptSpanOutput {
    pub lines: Vec<SpanLine>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GetPersonInput {
    /// Either an id or a name or alias ("Аня" finds Anna).
    pub person_id: Option<PersonId>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpItem {
    pub item_id: ItemId,
    pub kind: String,
    pub text: String,
    pub owner: Option<String>,
    pub due: Option<LocalDate>,
    pub status: String,
    pub call_id: CallId,
    pub call_date: LocalDate,
    pub evidence_segment_ids: Vec<SegmentId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GetPersonOutput {
    pub person_id: PersonId,
    pub display_name: String,
    pub role: Option<String>,
    pub aliases: Vec<String>,
    pub recent_calls: Vec<CallId>,
    pub open_items: Vec<McpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GetDecisionsInput {
    pub topic_id: Option<TopicId>,
    pub query: Option<String>,
    #[serde(default)]
    pub people: Vec<PersonId>,
    pub since: Option<LocalDate>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ItemsOutput {
    pub items: Vec<McpItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GetOpenItemsInput {
    #[serde(default)]
    pub people: Vec<PersonId>,
    pub owner: Option<PersonId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GetScreenContextInput {
    pub call_id: CallId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenContextOutput {
    pub chips: Vec<ScreenChip>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScreenChip {
    pub label: String,
    pub app: String,
    pub at: TimestampMs,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PinItemInput {
    pub call_id: CallId,
    /// decision | action_item | open_question | risk
    pub kind: String,
    pub text: String,
    pub owner_name: Option<String>,
    pub due: Option<LocalDate>,
    pub evidence_segment_ids: Vec<SegmentId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProposeCorrectionInput {
    /// "segment" | "item" | "speaker" | "glossary"
    pub entity: String,
    pub entity_id: String,
    pub field: String,
    pub before: String,
    pub after: String,
    pub reason: String,
    pub evidence_segment_ids: Vec<SegmentId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StagedOutput {
    /// Staged for the user's review; nothing changed yet.
    pub staged: bool,
    pub reference: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EmitCardInput {
    pub card: CardCandidate,
}

// ── noter-mcp ↔ core socket ───────────────────────────────────

/// Context the core binds to a runtime it spawned. noter-mcp reads
/// `NOTER_MCP_TOKEN` from its environment and sends it with every request;
/// the core rejects any other connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpRunContext {
    pub token: String,
    /// The `llm_runs` row this session belongs to.
    pub llm_run_id: String,
    pub call_id: Option<CallId>,
    /// Cloud runtimes never receive sensitive sources or sensitive calls, and every tool
    /// result for them is redacted and audited before it is returned.
    pub cloud: bool,
}

/// JSON-RPC 2.0 request on the Unix socket: `method` is the tool name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CoreSocketRequest {
    pub jsonrpc: String,
    pub id: u64,
    pub method: String,
    pub context: McpRunContext,
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CoreSocketError {
    /// -32602 invalid params, -32001 not allowed for this runtime, -32002 not found, -32603 internal.
    pub code: i32,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CoreSocketResponse {
    pub jsonrpc: String,
    pub id: u64,
    pub result: Option<serde_json::Value>,
    pub error: Option<CoreSocketError>,
}
