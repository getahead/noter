//! The router, the egress gate and the request machine on the scripted runtime (TL-13).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use noter_db::{rusqlite, Store};
use noter_protocol::error::RuntimeUnavailableReason;
use noter_protocol::model::settings::AuditWhat;
use noter_protocol::{
    CallId, Effort, ErrorCode, ErrorDetail, PrivacyMode, RuntimeChoice, TimestampMs,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::adapters::scripted::{built_in, Scripted};
use crate::gate::{Adapters, Gate, Release};
use crate::route::{route, timeout, Route};
use crate::runtime::{tests_support, RequestState};
use crate::validate::validate;
use crate::{
    Availability, Budget, Failure, Llm, MemorySecrets, Packet, PacketContext, PacketItem, Privacy,
    RunRequest, Secret, SecretStore, Skill, SourceClass, TaskKind, TaskSettings, Tested, ToolHost,
    ToolLaunch, ToolStart,
};

const NORMAL_TEXT: &str =
    "Ann Lee said: mail ann@example.com or call +1 415 555 0100; key sk-abcdefghijklmnopqrstuvwx. Ann Lee agreed.";
const SENSITIVE_TEXT: &str = "SENSITIVE-SOURCE-TEXT";
const AUDIO_TEXT: &str = "AUDIO-BYTES";
const MODEL_TEXT: &str = "MODEL-ONLY-TEXT";
const ANTHROPIC_KEY: &str = "sk-ant-stored-key";

struct Fixture {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    store: Arc<Store>,
    scripted: Scripted,
    llm: Llm,
    logs: Arc<Mutex<Vec<Value>>>,
    switched: Arc<Mutex<Vec<CallId>>>,
    /// The router's clock, in ms.
    clock: Arc<std::sync::atomic::AtomicI64>,
    secrets: Arc<MemorySecrets>,
    rejected: Arc<Mutex<Vec<RuntimeChoice>>>,
    privacy: watch::Sender<Privacy>,
}

fn cloud() -> Privacy {
    Privacy {
        mode: PrivacyMode::CloudAllowed,
        sensitive: false,
        offline: false,
    }
}

fn fixture(script: Option<&str>) -> Fixture {
    fixture_with(script, |llm| llm)
}

/// `fixture` with the router tuned before it is shared (a tool host, say).
fn fixture_with(script: Option<&str>, tune: impl FnOnce(Llm) -> Llm) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("noter.db");
    let store = Arc::new(Store::open(&path, &[noter_db::MIGRATIONS]).unwrap());
    let scripted = match script {
        Some(s) => Scripted::parse(s).unwrap(),
        None => Scripted::new(),
    };
    let logs = Arc::new(Mutex::new(Vec::new()));
    let switched = Arc::new(Mutex::new(Vec::new()));
    let secrets = Arc::new(MemorySecrets::default());
    let key = |k: &str| Secret::new(k.into());
    secrets.set("anthropic", &key(ANTHROPIC_KEY)).unwrap();
    secrets.set("codex", &key("sk-codex-stored-key")).unwrap();
    let rejected = Arc::new(Mutex::new(Vec::new()));
    let (l, s, r) = (logs.clone(), switched.clone(), rejected.clone());
    let clock = Arc::new(std::sync::atomic::AtomicI64::new(1_792_000_000_000));
    let now = clock.clone();
    let llm = Llm::new(store.clone(), Adapters::scripted(&scripted), move || {
        TimestampMs(now.load(std::sync::atomic::Ordering::SeqCst))
    })
    .with_secrets(secrets.clone())
    .on_log(move |v| l.lock().unwrap().push(v.clone()))
    .on_switch_to_local(move |call, _, _| s.lock().unwrap().push(call.clone()))
    .on_key_rejected(move |runtime, _| r.lock().unwrap().push(runtime));
    let llm = tune(llm);
    let (privacy, _) = watch::channel(cloud());
    Fixture {
        _dir: dir,
        path,
        store,
        scripted,
        llm,
        logs,
        switched,
        clock,
        secrets,
        rejected,
        privacy,
    }
}

fn packet() -> Packet {
    let item = |id: &str, source, text: &str| PacketItem {
        id: id.into(),
        source,
        text: text.into(),
    };
    Packet {
        what: AuditWhat::FullTranscript,
        items: vec![
            item("seg_1", SourceClass::Normal, NORMAL_TEXT),
            item("seg_2", SourceClass::Sensitive, SENSITIVE_TEXT),
            item("seg_3", SourceClass::Audio, AUDIO_TEXT),
            item(
                "chk_1",
                SourceClass::Normal,
                "Second mention: ann@example.com",
            ),
        ],
        people: vec!["Ann Lee".into()],
        context: PacketContext::default(),
    }
}

impl Fixture {
    fn request(&self, skill: Skill, task: TaskKind) -> RunRequest {
        let mut req = RunRequest::new(skill, "1.0.0", packet(), task, self.privacy.subscribe());
        req.settings.configured = Some(RuntimeChoice::ClaudeApiKey);
        req.call_id = Some(CallId::new("call_1"));
        req
    }

    fn post_call(&self) -> RunRequest {
        self.request(Skill::PostCall, TaskKind::PostCall)
    }

    fn count(&self, sql: &'static str) -> i64 {
        self.store
            .read(move |c| c.query_row(sql, [], |r| r.get(0)))
            .unwrap()
    }

    fn row(&self, sql: &'static str) -> Value {
        use rusqlite::types::ValueRef;
        self.store
            .read(move |c| {
                let mut stmt = c.prepare(sql)?;
                let names: Vec<String> = stmt.column_names().map(String::from).collect();
                stmt.query_row([], |r| {
                    let mut out = serde_json::Map::new();
                    for (i, n) in names.iter().enumerate() {
                        let v = match r.get_ref(i)? {
                            ValueRef::Integer(i) => i.into(),
                            ValueRef::Real(f) => json!(f),
                            ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                            ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                        };
                        out.insert(n.clone(), v);
                    }
                    Ok(Value::Object(out))
                })
            })
            .unwrap()
    }

    fn states(&self) -> Vec<String> {
        self.logs
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l["event"] == "state")
            .map(|l| l["state"].as_str().unwrap().to_owned())
            .collect()
    }

    fn log_text(&self) -> String {
        serde_json::to_string(&*self.logs.lock().unwrap()).unwrap()
    }
}

fn sha256(bytes: &[u8]) -> String {
    noter_db::hex(&Sha256::digest(bytes))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

// ── the run flow and the egress gate ─────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_cloud_run_commits_its_audit_row_before_the_adapter_gets_the_exact_bytes() {
    let f = fixture(None);
    let done = f.llm.run_once(f.post_call()).await.unwrap();
    assert_eq!(done.provenance.runtime, RuntimeChoice::ClaudeApiKey);
    assert_eq!(done.provenance.adapter, "scripted");
    let received = f.scripted.received();
    assert_eq!(received.len(), 1);
    // The adapter starts with the app-owned schema, the routed model and no tools (M2).
    assert_eq!(received[0].schema, Skill::PostCall.schema());
    assert_eq!(received[0].model, "scripted");
    assert_eq!(received[0].effort, Effort::Medium);
    assert!(received[0].tools.is_empty());
    let sent = &received[0].bytes;
    let audit = f.row("SELECT * FROM audit_log");
    assert_eq!(audit["kind"], "run");
    assert_eq!(audit["what"], "full_transcript");
    assert_eq!(audit["destination"], "api.anthropic.com");
    assert_eq!(audit["runtime_choice"], "claude_api_key");
    assert_eq!(audit["call_id"], "call_1");
    assert_eq!(audit["llm_run_id"], done.provenance.llm_run_id.as_str());
    assert_eq!(audit["bytes_out"], sent.len() as i64);
    assert_eq!(audit["payload_hash"], sha256(sent));
    assert_eq!(audit["ts"], 1_792_000_000_000_i64);
    assert_eq!(done.provenance.audit_ids.len(), 1);
    assert_eq!(audit["id"], done.provenance.audit_ids[0].as_str());
    // Sensitive sources and all audio never leave; ordinary text does (cloud allowed).
    let sent = text(sent);
    assert!(!sent.contains(SENSITIVE_TEXT) && !sent.contains(AUDIO_TEXT));
    assert!(sent.contains("ann@example.com"));
    assert!(audit["redaction_map_id"].is_null());
}

#[tokio::test(start_paused = true)]
async fn an_audit_write_failure_keeps_the_packet_from_the_adapter() {
    let f = fixture(None);
    rusqlite::Connection::open(&f.path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER audit_down BEFORE INSERT ON audit_log BEGIN SELECT RAISE(ABORT, 'disk'); END;",
        )
        .unwrap();
    let failed = f.llm.run_once(f.post_call()).await.unwrap_err();
    assert!(matches!(failed, Failure::Storage(_)), "{failed:?}");
    assert!(f.scripted.received().is_empty());
    assert_eq!(f.count("SELECT count(*) FROM audit_log"), 0);
    assert_eq!(f.states().last().map(String::as_str), Some("failed"));
}

#[tokio::test(start_paused = true)]
async fn sensitive_local_only_and_offline_runs_make_no_cloud_request() {
    let sensitive = Privacy {
        sensitive: true,
        ..cloud()
    };
    let local_only = Privacy {
        mode: PrivacyMode::LocalOnly,
        ..cloud()
    };
    let offline = Privacy {
        offline: true,
        ..cloud()
    };
    for privacy in [sensitive, local_only, offline] {
        let f = fixture(None);
        f.privacy.send_replace(privacy);
        let done = f.llm.run_once(f.post_call()).await.unwrap();
        assert_eq!(done.provenance.runtime, RuntimeChoice::Local);
        let received = f.scripted.received();
        assert!(received.iter().all(|r| r.runtime == RuntimeChoice::Local));
        assert_eq!(f.count("SELECT count(*) FROM audit_log"), 0, "{privacy:?}");
        assert!(done.provenance.audit_ids.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn the_gate_rechecks_privacy_at_release_and_refuses_cloud() {
    let f = fixture(None);
    let gate = Gate::new(
        Adapters::scripted(&f.scripted),
        f.store.clone(),
        Arc::new(|| TimestampMs(5)),
    );
    let run = tests_support::allocate(&f.store);
    let release = Release {
        llm_run_id: &run,
        call_id: None,
        map_id: "rmap_1",
        pseudonyms: false,
        skill: Skill::PostCall,
        repair: None,
    };
    let local_only = Privacy {
        mode: PrivacyMode::LocalOnly,
        ..cloud()
    };
    let sensitive = Privacy {
        sensitive: true,
        ..cloud()
    };
    for now in [local_only, sensitive] {
        let refused = gate
            .release(&release, &packet(), RuntimeChoice::ClaudeApiKey, now)
            .unwrap_err();
        let Failure::Unavailable(e) = refused else {
            panic!("{refused:?}")
        };
        assert_eq!(e.code, ErrorCode::RuntimeUnavailable);
    }
    // Local passes through unchanged and claims no audit row.
    let local = gate
        .release(&release, &packet(), RuntimeChoice::Local, cloud())
        .unwrap();
    assert!(local.audit_id().is_none());
    assert!(text(local.bytes()).contains(SENSITIVE_TEXT));
    assert_eq!(f.count("SELECT count(*) FROM audit_log"), 0);
}

#[tokio::test(start_paused = true)]
async fn redaction_and_pseudonyms_are_consistent_and_names_come_back_inside_the_core() {
    let script = r#"{"on": "role-review", "output": {"agent": "pm", "review_md": "Person 1 owns it; mail [EMAIL_1].", "evidence_segment_ids": ["seg_1"]}}"#;
    let f = fixture(Some(script));
    f.privacy.send_replace(Privacy {
        mode: PrivacyMode::CloudRedacted,
        ..cloud()
    });
    let mut req = f.request(Skill::RoleReview, TaskKind::PostCall);
    req.settings.pseudonyms = true;
    let done = f.llm.run_once(req).await.unwrap();
    let sent = text(&f.scripted.received()[0].bytes);
    assert!(!sent.contains("ann@example.com") && !sent.contains("Ann Lee"));
    assert!(!sent.contains("415 555") && !sent.contains("sk-abcdefghijklmnop"));
    assert_eq!(sent.matches("[EMAIL_1]").count(), 2, "{sent}");
    assert_eq!(sent.matches("Person 1").count(), 2, "{sent}");
    assert!(
        sent.contains("[PHONE_1]") && sent.contains("[SECRET_1]"),
        "{sent}"
    );
    // Only pseudonyms map back; redacted PII stays a placeholder.
    assert_eq!(done.output["review_md"], "Ann Lee owns it; mail [EMAIL_1].");
    let audit = f.row("SELECT redaction_map_id FROM audit_log");
    let map_id = audit["redaction_map_id"].as_str().unwrap();
    assert!(map_id.starts_with("rmap_"));
    assert!(!f.log_text().contains("Ann Lee"));
}

#[tokio::test(start_paused = true)]
// cpt-noter-algo-core-llm-gate-egress: inst-egress-pseudonyms
async fn pseudonyms_cover_overlapping_and_punctuated_names_without_changing_identity() {
    let cases = [
        (vec![], "Ann Lee agreed.", "Ann Lee agreed."),
        (
            vec!["Ann", "Ann Lee"],
            "Ann Lee agreed; Ann replied; Annette watched.",
            "Person 2 agreed; Person 1 replied; Annette watched.",
        ),
        (
            vec!["Person", "Ann Lee"],
            "Ann Lee agreed; Person replied.",
            "Person 2 agreed; Person 1 replied.",
        ),
        (
            vec![
                "Anna K.", "(Anna)", ".Anna", "Éva", "李", "_Ann_", "A\u{301}",
            ],
            "Anna K. said (Anna) met .Anna, Éva, 李, _Ann_ and A\u{301}.",
            "Person 1 said Person 2 met Person 3, Person 4, Person 5, Person 6 and Person 7.",
        ),
    ];
    for (people, input, expected) in cases {
        let script = serde_json::to_string(&json!({"on": "role-review", "output": {
            "agent": "pm", "review_md": expected, "evidence_segment_ids": ["seg_1"]
        }}))
        .unwrap();
        let f = fixture(Some(&script));
        let mut req = f.request(Skill::RoleReview, TaskKind::PostCall);
        req.settings.pseudonyms = true;
        req.packet.people = people.iter().map(|n| (*n).into()).collect();
        req.packet.items[0].text = input.into();
        req.packet.context.glossary = vec![input.into()];
        let done = f.llm.run_once(req).await.unwrap();
        let sent: Value = serde_json::from_slice(&f.scripted.received()[0].bytes).unwrap();
        assert_eq!(sent["items"][0]["text"], expected);
        assert_eq!(sent["context"]["glossary"][0], expected);
        assert_eq!(done.output["review_md"], input);
    }
}

#[tokio::test(start_paused = true)]
async fn the_call_context_goes_out_with_the_lines_through_the_same_redaction() {
    let f = fixture(None);
    f.privacy.send_replace(Privacy {
        mode: PrivacyMode::CloudRedacted,
        ..cloud()
    });
    let mut req = f.request(Skill::PostCall, TaskKind::PostCall);
    req.settings.pseudonyms = true;
    req.packet.context = PacketContext {
        call_type: Some("planning".into()),
        language: Some(noter_protocol::Lang::De),
        glossary: vec![
            "Kubernetes".into(),
            "Ann Lee".into(),
            "ann@example.com".into(),
        ],
    };
    f.llm.run_once(req).await.unwrap();
    let sent: Value = serde_json::from_slice(&f.scripted.received()[0].bytes).unwrap();
    assert_eq!(
        sent["context"],
        json!({"call_type": "planning", "language": "de", "glossary": ["Kubernetes", "Person 1", "[EMAIL_1]"]})
    );
    // No context, no key: the packets of the other skills stay as they were.
    let req = f.request(Skill::RoleReview, TaskKind::PostCall);
    let _ = f.llm.run_once(req).await;
    let sent: Value = serde_json::from_slice(&f.scripted.received()[1].bytes).unwrap();
    assert!(sent.get("context").is_none(), "{sent}");
}

// ── validation, the repair retry and the simpler fallback ────────

#[tokio::test(start_paused = true)]
async fn an_invalid_output_is_repaired_once_through_the_gate() {
    let script = r#"{"on": "role-review", "output": {"agent": "pm", "review_md": "x", "evidence_segment_ids": ["seg_999"]}}"#;
    let f = fixture(Some(script));
    let done = f
        .llm
        .run_once(f.request(Skill::RoleReview, TaskKind::PostCall))
        .await
        .unwrap();
    assert!(done.provenance.retried && !done.provenance.fallback);
    let received = f.scripted.received();
    assert_eq!(received.len(), 2);
    assert!(text(&received[1].bytes).contains("repair"));
    assert_eq!(f.count("SELECT count(*) FROM audit_log"), 2);
    assert_eq!(done.provenance.audit_ids.len(), 2);
    let run = f.row("SELECT schema_ok, retried FROM llm_runs");
    assert_eq!(run, json!({"schema_ok": 1, "retried": 1}));
    let once = ["preparing", "gated", "running", "validating"];
    let expected: Vec<&str> = [&once[..], &once[..], &["succeeded"]].concat();
    assert_eq!(f.states(), expected);
}

#[tokio::test(start_paused = true)]
async fn a_second_invalid_output_falls_back_to_the_simpler_skill_locally() {
    let bad = r#"{"on": "post-call", "output": {"lang": "en"}}"#;
    let f = fixture(Some(&format!("{bad}\n{bad}")));
    let mut req = f.post_call();
    req.fallback = Some(Skill::RoleReview);
    let done = f.llm.run_once(req).await.unwrap();
    assert!(done.provenance.retried && done.provenance.fallback);
    assert_eq!(done.provenance.skill, Skill::RoleReview);
    assert_eq!(done.provenance.runtime, RuntimeChoice::Local);
    let received = f.scripted.received();
    assert_eq!(received.len(), 3);
    assert_eq!(received[2].runtime, RuntimeChoice::Local);
    assert_eq!(received[2].skill, "role-review");
}

#[tokio::test(start_paused = true)]
async fn an_output_that_fails_the_fallback_too_is_a_typed_failure() {
    let html = r#"{"on": "role-review", "output": {"agent": "pm", "review_md": "<script>x</script>", "evidence_segment_ids": ["seg_1"]}}"#;
    let f = fixture(Some(&[html, html, html].join("\n")));
    let failed = f
        .llm
        .run_once(f.request(Skill::RoleReview, TaskKind::PostCall))
        .await
        .unwrap_err();
    assert!(
        matches!(failed, Failure::Invalid { reason: "html" }),
        "{failed:?}"
    );
    assert_eq!(f.scripted.received().len(), 3);
    let run = f.row("SELECT schema_ok, retried FROM llm_runs");
    assert_eq!(run, json!({"schema_ok": 0, "retried": 1}));
    assert_eq!(f.states().last().map(String::as_str), Some("failed"));
}

#[test]
fn validation_checks_schema_html_and_citations() {
    let ids = ["seg_1".to_owned(), "chk_1".to_owned()];
    let review =
        |md: &str, ids: Value| json!({"agent": "pm", "review_md": md, "evidence_segment_ids": ids});
    assert!(validate(Skill::RoleReview, &review("fine", json!(["seg_1"])), &ids).is_ok());
    let reason = |v: &Value| validate(Skill::RoleReview, v, &ids).unwrap_err().reason;
    assert_eq!(reason(&json!({"agent": "pm"})), "schema");
    assert_eq!(reason(&review("<b>x</b>", json!(["seg_1"]))), "html");
    assert_eq!(reason(&review("x", json!(["seg_9"]))), "citations");
    assert_eq!(reason(&review("x", json!([]))), "citations");
    // An answer cites through its citations; "not found" needs none.
    let answer = json!({"answer_md": "No.", "citations": [], "found": false});
    assert!(validate(Skill::AskAnswer, &answer, &ids).is_ok());
    let cited = json!({"answer_md": "Yes [1].", "found": true,
        "citations": [{"n": 1, "segment_ids": [], "chunk_ids": ["chk_1"], "quote": "q"}]});
    assert!(validate(Skill::AskAnswer, &cited, &ids).is_ok());
    // The repair explanation never carries the model's text.
    let bad = validate(Skill::RoleReview, &review(MODEL_TEXT, json!(5)), &ids).unwrap_err();
    assert!(!bad.explain.contains(MODEL_TEXT), "{}", bad.explain);
}

#[test]
fn every_built_in_scripted_output_passes_validation() {
    let ids = vec!["seg_1".to_owned()];
    for skill in Skill::ALL {
        let out = built_in(skill, &ids);
        validate(skill, &out, &ids).unwrap_or_else(|e| panic!("{skill:?}: {}", e.explain));
        assert_eq!(skill.schema()["type"], "object");
    }
}

// ── routing ──────────────────────────────────────────────────────

fn all_available() -> Vec<Availability> {
    Scripted::new().availability_all()
}

fn choose(
    task: TaskKind,
    configured: Option<RuntimeChoice>,
    available: &[Availability],
    privacy: Privacy,
) -> Result<RuntimeChoice, Failure> {
    let settings = TaskSettings {
        configured,
        ..TaskSettings::default()
    };
    route(&Route {
        task: &task,
        settings: &settings,
        available,
        privacy,
        switched_to_local: false,
        budget: &Budget::default(),
        spent_usd: Some(0.0),
        prefer_local: false,
    })
    .map(|c| c.runtime)
}

fn without(available: &[Availability], runtimes: &[RuntimeChoice]) -> Vec<Availability> {
    let mut out = available.to_vec();
    for a in out.iter_mut().filter(|a| runtimes.contains(&a.runtime)) {
        a.unavailable = Some(RuntimeUnavailableReason::NoKey);
    }
    out
}

#[test]
fn routing_follows_privacy_then_the_fallback_order() {
    use RuntimeChoice::*;
    let all = all_available();
    let post = || TaskKind::PostCall;
    assert_eq!(
        choose(post(), Some(CodexApiKey), &all, cloud()).unwrap(),
        CodexApiKey
    );
    assert_eq!(choose(post(), None, &all, cloud()).unwrap(), ClaudeApiKey);
    let no_claude = without(&all, &[ClaudeApiKey, ClaudeAccount]);
    assert_eq!(
        choose(post(), Some(ClaudeApiKey), &no_claude, cloud()).unwrap(),
        CodexApiKey
    );
    let cloud_runtimes = [ClaudeApiKey, ClaudeAccount, CodexApiKey, ChatgptAccount];
    let only_local = without(&all, &cloud_runtimes);
    assert_eq!(
        choose(post(), Some(ClaudeApiKey), &only_local, cloud()).unwrap(),
        Local
    );
    let sensitive = Privacy {
        sensitive: true,
        ..cloud()
    };
    assert_eq!(
        choose(post(), Some(ClaudeApiKey), &all, sensitive).unwrap(),
        Local
    );
    let handoff = |target| TaskKind::Handoff { target };
    assert_eq!(
        choose(handoff(CodexApiKey), None, &all, cloud()).unwrap(),
        CodexApiKey
    );
    let no_codex = without(&all, &[CodexApiKey]);
    assert_eq!(
        choose(handoff(CodexApiKey), None, &no_codex, cloud()).unwrap(),
        Local
    );
}

#[test]
fn routing_never_relaxes_privacy_and_names_the_reason() {
    use RuntimeChoice::*;
    let every = [
        ClaudeApiKey,
        ClaudeAccount,
        CodexApiKey,
        ChatgptAccount,
        Local,
    ];
    let none = without(&all_available(), &every);
    let failed = choose(TaskKind::PostCall, Some(ClaudeApiKey), &none, cloud()).unwrap_err();
    let Failure::Unavailable(e) = failed else {
        panic!("{failed:?}")
    };
    assert_eq!(e.code, ErrorCode::RuntimeUnavailable);
    assert!(matches!(
        e.detail,
        Some(ErrorDetail::Runtime {
            runtime: ClaudeApiKey,
            reason: RuntimeUnavailableReason::NoKey,
            ..
        })
    ));
    // Sensitive with the local model down: unavailable, never a cloud run.
    let no_local = without(&all_available(), &[Local]);
    let sensitive = Privacy {
        sensitive: true,
        ..cloud()
    };
    let failed = choose(TaskKind::PostCall, Some(ClaudeApiKey), &no_local, sensitive).unwrap_err();
    let Failure::Unavailable(e) = failed else {
        panic!("{failed:?}")
    };
    assert!(matches!(
        e.detail,
        Some(ErrorDetail::Runtime {
            reason: RuntimeUnavailableReason::SensitiveCallNeedsLocal,
            ..
        })
    ));
}

#[test]
fn a_newer_cli_major_runs_and_an_older_one_is_refused() {
    // #1219: newer than the tested range runs (with a warning in the UI).
    let mut available = all_available();
    for a in available
        .iter_mut()
        .filter(|a| a.runtime != RuntimeChoice::Local)
    {
        a.version = Some("9.0.1".into());
    }
    let newer = choose(
        TaskKind::PostCall,
        Some(RuntimeChoice::ClaudeApiKey),
        &available,
        cloud(),
    );
    assert_eq!(newer.unwrap(), RuntimeChoice::ClaudeApiKey);
    for a in available
        .iter_mut()
        .filter(|a| a.runtime != RuntimeChoice::Local)
    {
        a.version = Some("0.0.1".into());
    }
    // The older CLIs are skipped, never run: the order falls through to local.
    let post = TaskKind::PostCall;
    let chosen = choose(post, Some(RuntimeChoice::ClaudeApiKey), &available, cloud());
    assert_eq!(chosen.unwrap(), RuntimeChoice::Local);
    let available = without(&available, &[RuntimeChoice::Local]);
    let failed = choose(
        TaskKind::PostCall,
        Some(RuntimeChoice::ClaudeApiKey),
        &available,
        cloud(),
    )
    .unwrap_err();
    let Failure::Unavailable(e) = failed else {
        panic!("{failed:?}")
    };
    assert_eq!(e.code, ErrorCode::CliVersionUnsupported);
    assert!(
        matches!(e.detail, Some(ErrorDetail::CliVersion { ref found, .. }) if found == "0.0.1")
    );
}

#[test]
fn a_version_outside_the_tested_range_is_refused_within_a_tested_major() {
    let mut available = without(&all_available(), &[RuntimeChoice::Local]);
    for a in &mut available {
        a.tested = Some(Tested {
            min: [1, 2, 0],
            below: [1, 3, 0],
            version: "1.2.7",
        });
        a.version = Some("1.1.9".into());
    }
    let configured = Some(RuntimeChoice::ClaudeApiKey);
    let chosen = choose(TaskKind::PostCall, configured, &available, cloud());
    let Err(Failure::Unavailable(e)) = chosen else {
        panic!("{chosen:?}")
    };
    assert_eq!(e.code, ErrorCode::CliVersionUnsupported);
    let Some(ErrorDetail::CliVersion { supported, .. }) = e.detail else {
        panic!("{:?}", e.detail)
    };
    assert_eq!(supported, ">=1.2.0");
    for a in &mut available {
        a.version = Some("1.2.7".into());
    }
    let chosen = choose(TaskKind::PostCall, configured, &available, cloud());
    assert_eq!(chosen.unwrap(), RuntimeChoice::ClaudeApiKey);
    // above the tested range: runs too (#1219)
    for a in &mut available {
        a.version = Some("1.4.0".into());
    }
    let chosen = choose(TaskKind::PostCall, configured, &available, cloud());
    assert_eq!(chosen.unwrap(), RuntimeChoice::ClaudeApiKey);
}

#[test]
fn timeouts_follow_the_task() {
    assert_eq!(timeout(&TaskKind::PostCall), Duration::from_secs(600));
    assert_eq!(timeout(&TaskKind::Ask), Duration::from_secs(60));
    assert_eq!(timeout(&TaskKind::Live), Duration::from_secs(8));
}

// ── failures, budget, timeout and cancellation ───────────────────

#[tokio::test(start_paused = true)]
async fn two_consecutive_runtime_failures_switch_the_call_to_local() {
    let fail = r#"{"on": "post-call", "fail": "process_died"}"#;
    let f = fixture(Some(&format!("{fail}\n{fail}")));
    for _ in 0..2 {
        let failed = f.llm.run_once(f.post_call()).await.unwrap_err();
        assert!(matches!(failed, Failure::Runtime { ref code } if code == "process_died"));
    }
    assert_eq!(*f.switched.lock().unwrap(), [CallId::new("call_1")]);
    let done = f.llm.run_once(f.post_call()).await.unwrap();
    assert_eq!(done.provenance.runtime, RuntimeChoice::Local);
    // Another call is not affected.
    let mut other = f.post_call();
    other.call_id = Some(CallId::new("call_2"));
    let done = f.llm.run_once(other).await.unwrap();
    assert_eq!(done.provenance.runtime, RuntimeChoice::ClaudeApiKey);
}

// @cpt-begin:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-auth
#[tokio::test(start_paused = true)]
async fn a_refused_key_switches_to_local_at_once_and_retries_the_cloud_after_ten_minutes() {
    for (code, reason) in [
        ("key_rejected", RuntimeUnavailableReason::KeyRejected),
        ("rate_limited", RuntimeUnavailableReason::RateLimited),
        ("quota_exhausted", RuntimeUnavailableReason::QuotaExhausted),
    ] {
        let script = format!(r#"{{"on": "post-call", "fail": "{code}"}}"#);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let restored = Arc::new(Mutex::new(Vec::new()));
        let (s, r) = (seen.clone(), restored.clone());
        let f = fixture_with(Some(&script), |llm| {
            llm.on_switch_to_local(move |_, reason, at| s.lock().unwrap().push((reason, at)))
                .on_restore_cloud(move |call| r.lock().unwrap().push(call.clone()))
        });
        let t0 = f.clock.load(std::sync::atomic::Ordering::SeqCst);
        f.llm.run_once(f.post_call()).await.unwrap_err();
        let retry = Some(TimestampMs(t0 + 600_000));
        assert_eq!(*seen.lock().unwrap(), [(reason, retry)], "{code}");
        // The next run is local; nothing is restored before the ten minutes are up.
        f.clock
            .store(t0 + 599_999, std::sync::atomic::Ordering::SeqCst);
        let done = f.llm.run_once(f.post_call()).await.unwrap();
        assert_eq!(done.provenance.runtime, RuntimeChoice::Local, "{code}");
        assert!(restored.lock().unwrap().is_empty(), "{code}");
        // After them it goes to the cloud again, and the core is told.
        f.clock
            .store(t0 + 600_000, std::sync::atomic::Ordering::SeqCst);
        let done = f.llm.run_once(f.post_call()).await.unwrap();
        assert_eq!(
            done.provenance.runtime,
            RuntimeChoice::ClaudeApiKey,
            "{code}"
        );
        assert_eq!(*restored.lock().unwrap(), [CallId::new("call_1")], "{code}");
    }
}

#[tokio::test(start_paused = true)]
async fn the_cloud_retry_never_bypasses_current_privacy() {
    let f = fixture(Some(r#"{"on": "post-call", "fail": "rate_limited"}"#));
    let t0 = f.clock.load(std::sync::atomic::Ordering::SeqCst);
    f.llm.run_once(f.post_call()).await.unwrap_err();
    f.privacy.send_replace(Privacy {
        mode: PrivacyMode::LocalOnly,
        ..cloud()
    });
    f.clock
        .store(t0 + 600_000, std::sync::atomic::Ordering::SeqCst);
    let done = f.llm.run_once(f.post_call()).await.unwrap();
    assert_eq!(done.provenance.runtime, RuntimeChoice::Local);
}
// @cpt-end:cpt-noter-algo-core-copilot-degrade:p1:inst-degrade-auth

#[tokio::test(start_paused = true)]
async fn a_spent_budget_stops_cloud_runs_and_retries() {
    let f = fixture(None);
    let mut req = f.post_call();
    req.budget = Budget {
        max_cost_usd: Some(0.0),
    };
    assert!(matches!(f.llm.run_once(req).await, Err(Failure::Budget)));
    assert!(f.scripted.received().is_empty());

    let bad = r#"{"on": "role-review", "cost_usd": 0.5, "output": {"agent": "pm", "review_md": "x", "evidence_segment_ids": []}}"#;
    let f = fixture(Some(bad));
    let mut req = f.request(Skill::RoleReview, TaskKind::PostCall);
    req.budget = Budget {
        max_cost_usd: Some(0.4),
    };
    assert!(matches!(f.llm.run_once(req).await, Err(Failure::Budget)));
    assert_eq!(f.scripted.received().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_slow_runtime_times_out_by_task() {
    let f = fixture(Some(
        r#"{"on": "council-tick", "after_ms": 9000, "output": {"cards": []}}"#,
    ));
    let failed = f
        .llm
        .run_once(f.request(Skill::CouncilTick, TaskKind::Live))
        .await
        .unwrap_err();
    assert!(matches!(failed, Failure::Timeout), "{failed:?}");
    assert_eq!(f.states(), ["preparing", "gated", "running", "failed"]);
    let run = f.row("SELECT schema_ok, duration_ms FROM llm_runs");
    assert_eq!(run, json!({"schema_ok": 0, "duration_ms": 8000}));
}

#[tokio::test(start_paused = true)]
async fn cancellation_ends_the_request_and_drops_late_output() {
    let f = fixture(Some(r#"{"on": "post-call", "after_ms": 5000}"#));
    let req = f.post_call();
    let cancel = req.cancel.clone();
    let llm = f.llm.clone();
    let run = tokio::spawn(async move { llm.run_once(req).await });
    tokio::time::sleep(Duration::from_millis(1000)).await;
    cancel.cancel();
    assert!(matches!(run.await.unwrap(), Err(Failure::Cancelled)));
    tokio::time::sleep(Duration::from_secs(10)).await;
    assert_eq!(f.states(), ["preparing", "gated", "running", "cancelled"]);
    let run = f.row("SELECT schema_ok FROM llm_runs");
    assert_eq!(run, json!({"schema_ok": 0}));

    // Cancelled before it started: nothing is sent.
    let f = fixture(None);
    let req = f.post_call();
    req.cancel.cancel();
    assert!(matches!(f.llm.run_once(req).await, Err(Failure::Cancelled)));
    assert!(f.scripted.received().is_empty());
}

#[tokio::test(start_paused = true)]
async fn the_run_row_records_usage_timing_and_cost_only_for_api_keys() {
    let f = fixture(Some(r#"{"on": "post-call", "after_ms": 1500}"#));
    let done = f.llm.run_once(f.post_call()).await.unwrap();
    let run = f.row("SELECT * FROM llm_runs");
    assert_eq!(run["id"], done.provenance.llm_run_id.as_str());
    assert_eq!(run["adapter"], "scripted");
    assert_eq!(run["runtime_choice"], "claude_api_key");
    assert_eq!(run["skill"], "post-call");
    assert_eq!(run["skill_version"], "1.0.0");
    assert_eq!(run["call_id"], "call_1");
    assert_eq!(run["duration_ms"], 1500);
    assert_eq!(run["first_token_ms"], 1500);
    assert_eq!(run["schema_ok"], 1);
    assert_eq!(run["retried"], 0);
    assert!(run["tokens_in"].as_i64().unwrap() > 0);
    assert!(run["cost_usd"].as_f64().is_some());
    assert_eq!(run["prompt_hash"].as_str().unwrap().len(), 64);
    assert_eq!(done.provenance.duration_ms, 1500);

    let f = fixture(None);
    let mut req = f.post_call();
    req.settings.configured = Some(RuntimeChoice::ClaudeAccount);
    f.llm.run_once(req).await.unwrap();
    assert!(f.row("SELECT cost_usd FROM llm_runs")["cost_usd"].is_null());
}

#[tokio::test(start_paused = true)]
async fn cpt_noter_seq_call_page_review_outputs_unknown_price_survives_retries_and_budget_checks() {
    let unknown = r#"{"on":"post-call","cost_usd":null,"output":{}}"#;
    let f = fixture(Some(unknown));
    // The successful repair has a price, but the first attempt did not.
    let result = f.llm.run_once(f.post_call()).await.unwrap();
    assert_eq!(f.scripted.received().len(), 2);
    assert_eq!(result.provenance.usage.cost_usd, None);
    assert!(f.row("SELECT cost_usd FROM llm_runs")["cost_usd"].is_null());

    let f = fixture(Some(unknown));
    let mut req = f.post_call();
    req.budget.max_cost_usd = Some(0.5);
    assert!(matches!(f.llm.run_once(req).await, Err(Failure::Budget)));
    assert_eq!(f.scripted.received().len(), 1);
    assert!(f.row("SELECT cost_usd FROM llm_runs")["cost_usd"].is_null());
}

#[tokio::test(start_paused = true)]
async fn operational_logs_never_hold_packet_model_text_or_credentials() {
    let output = json!({"agent": "pm", "review_md": MODEL_TEXT, "evidence_segment_ids": ["seg_9"]});
    let script = json!({"on": "role-review", "output": output}).to_string();
    let f = fixture(Some(&script));
    f.llm.run_once(f.post_call()).await.unwrap();
    f.llm
        .run_once(f.request(Skill::RoleReview, TaskKind::PostCall))
        .await
        .unwrap();
    let logs = f.log_text();
    assert!(logs.contains("\"event\":\"run_end\""), "{logs}");
    // The failure names what leaked, never the value itself.
    for (what, text) in [
        ("normal text", NORMAL_TEXT),
        ("sensitive text", SENSITIVE_TEXT),
        ("audio text", AUDIO_TEXT),
        ("model text", MODEL_TEXT),
        ("e-mail", "ann@example.com"),
        ("API key", "sk-abcdefghijklmnop"),
        ("person name", "Ann Lee"),
    ] {
        assert!(
            !logs.contains(text),
            "{what} leaked into the operational logs"
        );
    }
}

// ── the request state machine ────────────────────────────────────

#[test]
fn the_request_machine_allows_only_its_transitions() {
    use RequestState::*;
    let all = [
        Preparing, Gated, Running, Validating, Succeeded, Failed, Cancelled,
    ];
    let allowed = [
        (Preparing, Gated),
        (Gated, Running),
        (Running, Validating),
        (Validating, Preparing),
        (Validating, Succeeded),
        (Preparing, Failed),
        (Running, Failed),
        (Validating, Failed),
        (Preparing, Cancelled),
        (Running, Cancelled),
        (Validating, Cancelled),
    ];
    for from in all {
        for to in all {
            assert_eq!(
                from.can(to),
                allowed.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
}

// ── sessions ─────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_warm_session_gates_every_turn_and_resets_after_15_ticks() {
    let f = fixture(None);
    let live = || f.request(Skill::CouncilTick, TaskKind::Live);
    let session = f.llm.open_session(&live()).await.unwrap();
    for _ in 0..16 {
        let done = f.llm.send_turn(&session, live()).await.unwrap();
        assert_eq!(done.provenance.runtime, RuntimeChoice::ClaudeApiKey);
    }
    assert_eq!(f.count("SELECT count(*) FROM audit_log"), 16);
    assert_eq!(
        f.scripted.closed_sessions().len(),
        1,
        "reset after 15 ticks"
    );
    let sessions: std::collections::BTreeSet<_> = f
        .scripted
        .received()
        .into_iter()
        .map(|r| r.session.unwrap())
        .collect();
    assert_eq!(sessions.len(), 2);

    // A privacy change closes the cloud session instead of carrying the turn forward.
    f.privacy.send_replace(Privacy {
        sensitive: true,
        ..cloud()
    });
    let refused = f.llm.send_turn(&session, live()).await.unwrap_err();
    assert!(matches!(refused, Failure::Unavailable(_)), "{refused:?}");
    assert_eq!(f.scripted.closed_sessions().len(), 2);
    assert!(matches!(
        f.llm.send_turn(&session, live()).await,
        Err(Failure::Unavailable(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn resume_continues_a_recorded_session_and_close_releases_it() {
    let f = fixture(None);
    let done = f
        .llm
        .resume("cli-session-7", f.request(Skill::AskAnswer, TaskKind::Ask))
        .await
        .unwrap();
    assert_eq!(done.provenance.session_id.as_deref(), Some("cli-session-7"));
    assert_eq!(f.scripted.closed_sessions(), ["cli-session-7"]);
    let session = f
        .llm
        .open_session(&f.request(Skill::CouncilTick, TaskKind::Live))
        .await
        .unwrap();
    f.llm.close_session(&session);
    assert_eq!(f.scripted.closed_sessions().len(), 2);
    assert_eq!(f.llm.availability().len(), 5);
}

// ── one way out ──────────────────────────────────────────────────

#[test]
fn a_script_line_names_a_skill_and_at_most_one_answer() {
    assert!(Scripted::parse(r#"{"on": "post-call", "output": {}}"#).is_ok());
    assert!(Scripted::parse(r#"{"on": "post-call", "after_ms": 5}"#).is_ok());
    assert!(Scripted::parse(r#"{"on": "nope", "output": {}}"#).is_err());
    assert!(Scripted::parse(r#"{"on": "post-call", "output": {}, "fail": "x"}"#).is_err());
    assert!(Scripted::parse("not json").is_err());
    assert!(Scripted::parse("\n\n").is_ok());
}

// ── API keys (credentials-privacy: flow -keys, algo -secret-boundary, state -key) ──

#[test]
fn a_secret_never_prints_its_key() {
    let secret = Secret::new("sk-ant-very-secret".into());
    assert!(!format!("{secret:?}").contains("very-secret"));
    assert_eq!(secret.expose(), "sk-ant-very-secret");
}

#[test]
fn a_locked_keychain_fails_every_access_until_it_opens() {
    let secrets = MemorySecrets::default();
    secrets.set("anthropic", &Secret::new("k".into())).unwrap();
    secrets.set_locked(true);
    assert!(secrets.get("anthropic").is_err());
    assert!(secrets.set("anthropic", &Secret::new("j".into())).is_err());
    assert!(secrets.remove("anthropic").is_err());
    secrets.set_locked(false);
    assert_eq!(secrets.get("anthropic").unwrap().unwrap().expose(), "k");
    secrets.remove("anthropic").unwrap();
    assert_eq!(secrets.get("anthropic").unwrap(), None);
}

#[tokio::test]
async fn an_api_key_runtime_without_a_readable_key_is_unavailable() {
    let f = fixture(None);
    let reason = |runtime| {
        let all = f.llm.availability();
        all.into_iter()
            .find(|a| a.runtime == runtime)
            .unwrap()
            .unavailable
    };
    assert_eq!(reason(RuntimeChoice::ClaudeApiKey), None);
    f.secrets.remove("anthropic").unwrap();
    let no_key = Some(RuntimeUnavailableReason::NoKey);
    assert_eq!(reason(RuntimeChoice::ClaudeApiKey), no_key);
    assert_eq!(reason(RuntimeChoice::CodexApiKey), None);
    f.secrets.set_locked(true);
    assert_eq!(reason(RuntimeChoice::CodexApiKey), no_key);
    // Own accounts and the local runtime never need a key.
    assert_eq!(reason(RuntimeChoice::ClaudeAccount), None);
    assert_eq!(reason(RuntimeChoice::Local), None);
}

#[tokio::test]
async fn a_run_hands_its_adapter_the_stored_key_and_nothing_else_carries_it() {
    let f = fixture(None);
    f.llm.run_once(f.post_call()).await.unwrap();
    let got = f.scripted.received();
    assert_eq!(got[0].key.as_ref().map(Secret::expose), Some(ANTHROPIC_KEY));
    let audit = f.row("SELECT * FROM audit_log");
    let run = f.row("SELECT * FROM llm_runs");
    let logs = serde_json::to_string(&*f.logs.lock().unwrap()).unwrap();
    for text in [audit.to_string(), run.to_string(), logs] {
        assert!(!text.contains(ANTHROPIC_KEY));
    }
}

#[tokio::test]
async fn verifying_a_key_runs_once_on_its_runtime_with_the_candidate_through_the_gate() {
    let f = fixture(None);
    f.secrets.remove("anthropic").unwrap();
    let candidate = Secret::new("sk-ant-candidate".into());
    f.llm
        .verify_key(RuntimeChoice::ClaudeApiKey, candidate, cloud())
        .await
        .unwrap();
    let got = f.scripted.received();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].runtime, RuntimeChoice::ClaudeApiKey);
    assert_eq!(got[0].skill, "ask-answer");
    assert_eq!(
        got[0].key.as_ref().map(Secret::expose),
        Some("sk-ant-candidate")
    );
    // Nothing of the user's leaves with a verification.
    let sent: Value = serde_json::from_slice(&got[0].bytes).unwrap();
    assert_eq!(sent["items"], json!([]));
    assert_eq!(f.count("SELECT COUNT(*) FROM audit_log"), 1);
    assert_eq!(f.count("SELECT COUNT(*) FROM llm_runs"), 1);
    let audit = f.row("SELECT * FROM audit_log").to_string();
    assert!(!audit.contains("sk-ant-candidate"));
    // #1100: the audit names it a key check, never call content such as a summary
    assert_eq!(
        f.row("SELECT what FROM audit_log")["what"],
        json!("credential_check")
    );
    // The router never stores a candidate: the caller does, once it is accepted.
    assert_eq!(f.secrets.get("anthropic").unwrap(), None);
}

// cpt-noter-algo-core-credentials-privacy-check-account:inst-check-test
#[tokio::test]
async fn an_account_check_cannot_fall_back_to_local_when_cloud_is_forbidden() {
    for runtime in [RuntimeChoice::ClaudeAccount, RuntimeChoice::ChatgptAccount] {
        let f = fixture(None);
        for privacy in [
            Privacy {
                mode: PrivacyMode::LocalOnly,
                ..cloud()
            },
            Privacy {
                offline: true,
                ..cloud()
            },
        ] {
            let result = f.llm.verify_account(runtime, privacy).await;
            assert!(matches!(result, Err(Failure::Unavailable(_))));
        }
        assert!(f.scripted.received().is_empty());
        assert_eq!(f.count("SELECT COUNT(*) FROM llm_runs"), 0);
    }
}

// cpt-noter-algo-core-credentials-privacy-check-account:inst-check-test
#[tokio::test]
async fn an_account_check_and_its_repair_stay_on_the_account_without_a_key() {
    for runtime in [RuntimeChoice::ClaudeAccount, RuntimeChoice::ChatgptAccount] {
        let f = fixture(Some(r#"{"on":"ask-answer","output":{"nope":1}}"#));
        f.llm.verify_account(runtime, cloud()).await.unwrap();
        let got = f.scripted.received();
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|r| r.runtime == runtime && r.key.is_none()));
        assert_eq!(f.count("SELECT COUNT(*) FROM audit_log"), 2);
    }
}

#[tokio::test]
async fn a_rejected_candidate_fails_with_the_runtime_code_on_that_runtime_only() {
    let f = fixture(Some(r#"{"on": "ask-answer", "fail": "key_rejected"}"#));
    let candidate = Secret::new("sk-ant-bad".into());
    let failure = f
        .llm
        .verify_key(RuntimeChoice::ClaudeApiKey, candidate, cloud())
        .await
        .unwrap_err();
    assert_eq!(
        failure,
        Failure::Runtime {
            code: "key_rejected".into()
        }
    );
    assert_eq!(f.scripted.received().len(), 1);
    // A candidate's rejection says nothing about the stored key.
    assert!(f.rejected.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_answer_that_fails_validation_still_means_the_key_was_accepted() {
    let bad = r#"{"on": "ask-answer", "output": {"nope": 1}}"#;
    let f = fixture(Some(&[bad, bad, bad].join("\n")));
    let candidate = Secret::new("sk-ant-candidate".into());
    f.llm
        .verify_key(RuntimeChoice::CodexApiKey, candidate, cloud())
        .await
        .unwrap();
}

#[tokio::test]
async fn verification_under_local_only_privacy_or_offline_sends_nothing() {
    let f = fixture(None);
    let local = Privacy {
        mode: PrivacyMode::LocalOnly,
        ..cloud()
    };
    let offline = Privacy {
        offline: true,
        ..cloud()
    };
    for privacy in [local, offline] {
        let candidate = Secret::new("sk-ant-candidate".into());
        let failure = f
            .llm
            .verify_key(RuntimeChoice::ClaudeApiKey, candidate, privacy)
            .await
            .unwrap_err();
        assert!(matches!(failure, Failure::Unavailable(_)), "{failure:?}");
    }
    assert!(f.scripted.received().is_empty());
    assert_eq!(f.count("SELECT COUNT(*) FROM audit_log"), 0);
}

#[tokio::test]
async fn the_provider_rejecting_the_stored_key_is_reported_once_per_run() {
    let f = fixture(Some(r#"{"on": "post-call", "fail": "key_rejected"}"#));
    let failure = f.llm.run_once(f.post_call()).await.unwrap_err();
    assert!(matches!(failure, Failure::Runtime { .. }));
    assert_eq!(*f.rejected.lock().unwrap(), [RuntimeChoice::ClaudeApiKey]);
}

// ── noter-mcp wiring: the tool host and the result gate (slice 2) ─

/// A host that records what the router asks of it.
#[derive(Default)]
struct Host {
    started: Mutex<Vec<ToolStart>>,
    stopped: Mutex<Vec<String>>,
    refuse: bool,
}

impl ToolHost for Host {
    fn start(&self, run: ToolStart) -> Result<ToolLaunch, String> {
        if self.refuse {
            return Err("no socket".into());
        }
        let config = format!("/run/mcp/{}.json", run.llm_run_id.as_str());
        self.started.lock().unwrap().push(run);
        Ok(ToolLaunch {
            token: "tok-secret".into(),
            config: config.into(),
        })
    }

    fn stop(&self, run: &noter_protocol::LlmRunId) {
        self.stopped.lock().unwrap().push(run.as_str().to_owned());
    }
}

const BINARY: &str = "/app/noter-mcp";

fn with_host(script: Option<&str>, host: &Arc<Host>) -> Fixture {
    let host = host.clone();
    fixture_with(script, move |llm| llm.with_tool_host(host, BINARY.into()))
}

/// A cloud post-call run that may use `get_person`, pseudonyms on.
fn tool_request(f: &Fixture) -> RunRequest {
    let mut req = f.request(Skill::RoleReview, TaskKind::PostCall);
    req.settings.tools = vec!["get_person".into()];
    req.settings.pseudonyms = true;
    req
}

/// Runs `req` slowly in the background; returns the run's id once the adapter has it.
async fn running(
    f: &Fixture,
    host: &Host,
    req: RunRequest,
) -> (String, tokio::task::JoinHandle<crate::RunOutcome>) {
    let llm = f.llm.clone();
    let mut run = tokio::spawn(async move { llm.run_once(req).await });
    while f.scripted.received().is_empty() || host.started.lock().unwrap().is_empty() {
        tokio::select! {
            _ = tokio::task::yield_now() => {}
            result = &mut run => panic!("run ended before its scripted request and MCP host were ready: {result:?}"),
        }
    }
    let id = host.started.lock().unwrap()[0]
        .llm_run_id
        .as_str()
        .to_owned();
    (id, run)
}

const SLOW: &str = r#"{"on": "role-review", "after_ms": 5000, "output": {"agent": "pm", "review_md": "Person 2 owes Person 1.", "evidence_segment_ids": ["seg_1"]}}"#;

#[tokio::test(start_paused = true)]
async fn a_run_with_tools_starts_noter_mcp_through_the_host_and_stops_it_on_every_outcome() {
    let host = Arc::new(Host::default());
    let f = with_host(Some(SLOW), &host);
    let (id, run) = running(&f, &host, tool_request(&f)).await;
    {
        let started = host.started.lock().unwrap();
        assert_eq!(started.len(), 1);
        assert!(started[0].cloud, "a Claude run is a cloud run");
        assert_eq!(started[0].tools, ["get_person"]);
        assert_eq!(started[0].call_id, Some(CallId::new("call_1")));
    }
    // The adapter gets the binary, the config and the token; nothing else names the run's door.
    let launch = f.scripted.received()[0].mcp.clone().expect("a launch");
    assert_eq!(launch.binary, std::path::Path::new(BINARY));
    assert_eq!(
        launch.config.to_string_lossy(),
        format!("/run/mcp/{id}.json")
    );
    assert_eq!(launch.token.expose(), "tok-secret");
    assert!(!format!("{launch:?}").contains("tok-secret"));
    assert!(host.stopped.lock().unwrap().is_empty());
    run.await.unwrap().unwrap();
    assert_eq!(*host.stopped.lock().unwrap(), std::slice::from_ref(&id));
    // The run is over: its result gate is gone with it.
    let late = f
        .llm
        .release_tool_result(&noter_protocol::LlmRunId::new(&id), &[], json!({}));
    assert!(late.is_err());

    // A failed run stops it too.
    let host = Arc::new(Host::default());
    let f = with_host(
        Some(r#"{"on": "role-review", "fail": "rate_limited"}"#),
        &host,
    );
    f.llm.run_once(tool_request(&f)).await.unwrap_err();
    assert_eq!(host.stopped.lock().unwrap().len(), 1);

    // A cancelled run stops it, and the late output never lands.
    let host = Arc::new(Host::default());
    let f = with_host(Some(SLOW), &host);
    let req = tool_request(&f);
    let cancel = req.cancel.clone();
    let (_, run) = running(&f, &host, req).await;
    cancel.cancel();
    assert!(matches!(run.await.unwrap(), Err(Failure::Cancelled)));
    assert_eq!(host.stopped.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn no_tools_no_host_or_a_host_that_refuses_start_no_tool_server() {
    // No tools requested: the host is never asked and the adapter gets no launch.
    let host = Arc::new(Host::default());
    let f = with_host(None, &host);
    f.llm.run_once(f.post_call()).await.unwrap();
    assert!(host.started.lock().unwrap().is_empty());
    assert!(f.scripted.received()[0].mcp.is_none());

    // No host set: tools are requested but there is nobody to start them; the run goes on without.
    let f = fixture(None);
    f.llm.run_once(tool_request(&f)).await.unwrap();
    assert!(f.scripted.received()[0].mcp.is_none());

    // A host that cannot start the tool server: the run goes on without tools, nothing is left open.
    let host = Arc::new(Host {
        refuse: true,
        ..Host::default()
    });
    let f = with_host(None, &host);
    f.llm.run_once(tool_request(&f)).await.unwrap();
    assert!(f.scripted.received()[0].mcp.is_none());
    assert!(host.stopped.lock().unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_cloud_tool_result_uses_the_runs_pseudonyms_and_its_audit_row_commits_first() {
    let host = Arc::new(Host::default());
    let f = with_host(Some(SLOW), &host);
    f.privacy.send_replace(Privacy {
        mode: PrivacyMode::CloudRedacted,
        ..cloud()
    });
    let (id, run) = running(&f, &host, tool_request(&f)).await;
    let run_id = noter_protocol::LlmRunId::new(&id);
    let result = json!({
        "display_name": "Ann Lee",
        "aliases": ["Annie"],
        "open_items": [{"text": "Bob Stone mails ann@example.com", "owner": "Bob Stone", "item_id": "it_1"}],
    });
    let people = ["Ann Lee".to_owned(), "Bob Stone".to_owned()];
    let released = f.llm.release_tool_result(&run_id, &people, result).unwrap();
    // Ann Lee is the packet's "Person 1" again; Bob Stone is the next pseudonym; ids stay.
    assert_eq!(released["display_name"], "Person 1");
    assert_eq!(released["open_items"][0]["owner"], "Person 2");
    // The initial packet already holds ann@example.com as [EMAIL_1]: same placeholder again.
    assert_eq!(
        released["open_items"][0]["text"],
        "Person 2 mails [EMAIL_1]"
    );
    assert_eq!(released["open_items"][0]["item_id"], "it_1");
    let audit = f.row("SELECT * FROM audit_log WHERE kind = 'tool_result'");
    assert_eq!(audit["llm_run_id"], id.as_str());
    assert_eq!(audit["what"], "evidence_lookup");
    assert_eq!(audit["destination"], "api.anthropic.com");
    assert_eq!(audit["call_id"], "call_1");
    let bytes = serde_json::to_vec(&released).unwrap();
    assert_eq!(audit["bytes_out"], bytes.len() as i64);
    assert_eq!(audit["payload_hash"], sha256(&bytes));
    assert!(audit["redaction_map_id"]
        .as_str()
        .unwrap()
        .starts_with("rmap_"));
    // The run's own row and its tool_result row share the map.
    let run_row = f.row("SELECT redaction_map_id FROM audit_log WHERE kind = 'run'");
    assert_eq!(run_row["redaction_map_id"], audit["redaction_map_id"]);
    // What the model asks for in its pseudonyms names the real people again.
    let mut asked = json!({"owner_name": "Person 2", "text": "Person 1 and Person 2"});
    f.llm.restore_tool_input(&run_id, &mut asked);
    assert_eq!(
        asked,
        json!({"owner_name": "Bob Stone", "text": "Ann Lee and Bob Stone"})
    );
    // The model answered with the pseudonyms of both; both come back inside the core.
    let done = run.await.unwrap().unwrap();
    assert_eq!(done.output["review_md"], "Bob Stone owes Ann Lee.");
    assert!(!f.log_text().contains("Ann Lee") && !f.log_text().contains("Bob Stone"));
}

#[tokio::test(start_paused = true)]
// cpt-noter-algo-core-mcp-release-result: inst-release-redact
async fn tool_result_pseudonyms_cover_overlapping_and_punctuated_names() {
    let host = Arc::new(Host::default());
    let f = with_host(Some(SLOW), &host);
    let mut req = tool_request(&f);
    req.packet.people = vec!["Ann".into(), "Ann Lee".into()];
    let (id, run) = running(&f, &host, req).await;
    let run_id = noter_protocol::LlmRunId::new(&id);
    let people = ["Ann", "Ann Lee", "Anna K.", "(Anna)", ".Anna", "Person"].map(str::to_owned);
    let released = f
        .llm
        .release_tool_result(
            &run_id,
            &people,
            json!({"text": "Ann Lee and Ann met Anna K., (Anna) and .Anna; Annette watched. Person replied."}),
        )
        .unwrap();
    assert_eq!(
        released["text"],
        "Person 2 and Person 1 met Person 3, Person 4 and Person 5; Annette watched. Person 6 replied."
    );
    let done = run.await.unwrap().unwrap();
    assert_eq!(done.output["review_md"], "Ann Lee owes Ann.");
}

#[tokio::test(start_paused = true)]
async fn a_cloud_tool_result_is_refused_when_its_audit_row_cannot_commit_or_privacy_changed() {
    let host = Arc::new(Host::default());
    let f = with_host(Some(SLOW), &host);
    let (id, run) = running(&f, &host, tool_request(&f)).await;
    let run_id = noter_protocol::LlmRunId::new(&id);
    rusqlite::Connection::open(&f.path)
        .unwrap()
        .execute_batch("CREATE TRIGGER tool_down BEFORE INSERT ON audit_log WHEN NEW.kind = 'tool_result' BEGIN SELECT RAISE(ABORT, 'disk'); END;")
        .unwrap();
    let failed = f
        .llm
        .release_tool_result(&run_id, &[], json!({"text": "TOOL-TEXT"}));
    assert!(matches!(failed, Err(Failure::Storage(_))), "{failed:?}");
    assert_eq!(
        f.count("SELECT count(*) FROM audit_log WHERE kind = 'tool_result'"),
        0
    );
    rusqlite::Connection::open(&f.path)
        .unwrap()
        .execute_batch("DROP TRIGGER tool_down;")
        .unwrap();

    // Privacy went local-only mid-run: the gate refuses and writes nothing.
    f.privacy.send_replace(Privacy {
        mode: PrivacyMode::LocalOnly,
        ..cloud()
    });
    let refused = f
        .llm
        .release_tool_result(&run_id, &[], json!({"text": "TOOL-TEXT"}));
    assert!(
        matches!(refused, Err(Failure::Unavailable(_))),
        "{refused:?}"
    );
    assert_eq!(
        f.count("SELECT count(*) FROM audit_log WHERE kind = 'tool_result'"),
        0
    );
    run.abort();
}

#[tokio::test(start_paused = true)]
async fn a_local_runs_tool_result_passes_without_an_audit_row() {
    let host = Arc::new(Host::default());
    let f = with_host(Some(SLOW), &host);
    f.privacy.send_replace(Privacy {
        mode: PrivacyMode::LocalOnly,
        ..cloud()
    });
    let mut req = tool_request(&f);
    req.settings.configured = Some(RuntimeChoice::Local);
    let (id, run) = running(&f, &host, req).await;
    assert!(!host.started.lock().unwrap()[0].cloud);
    let result = json!({"display_name": "Ann Lee"});
    let released = f
        .llm
        .release_tool_result(
            &noter_protocol::LlmRunId::new(&id),
            &["Ann Lee".to_owned()],
            result.clone(),
        )
        .unwrap();
    assert_eq!(released, result);
    assert_eq!(f.count("SELECT count(*) FROM audit_log"), 0);
    run.abort();
}

/// The CLI adapters' lockdown with noter-mcp: a fake CLI records its command line, environment
/// and MCP config; no real Claude Code or Codex runs.
mod launch_tests {
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    use crate::adapters::claude_code::ClaudeCode;
    use crate::adapters::cli::CliConfig;
    use crate::adapters::codex::Codex;
    use crate::adapters::ollama::OllamaConfig;
    use crate::adapters::{Invocation, RuntimeAdapter};
    use crate::gate::{Adapters, GateToken};
    use crate::runtime::{Llm, Packet, PacketContext, Privacy, RunRequest, TaskKind};
    use crate::secrets::Secret;
    use crate::tools::McpLaunch;
    use crate::Skill;
    use noter_db::Store;
    use noter_protocol::model::settings::AuditWhat;
    use noter_protocol::{Effort, PrivacyMode, RuntimeChoice, TimestampMs};
    use tokio::sync::watch;

    /// A CLI that dumps `argv`, `$NOTER_MCP_TOKEN` and the file after `--mcp-config` into `out`,
    /// then answers a valid result for either CLI.
    fn fake_cli(dir: &Path) -> (CliConfig, PathBuf) {
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        let script = dir.join("cli");
        let body = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {o}/args\nprintf '%s' \"$NOTER_MCP_TOKEN\" > {o}/token\n\
             while [ $# -gt 0 ]; do [ \"$1\" = --mcp-config ] && cp \"$2\" {o}/mcp.json; shift; done\n\
             cat > /dev/null\n\
             echo '{{\"is_error\":false,\"structured_output\":{{}},\"usage\":{{}},\"type\":\"turn.completed\"}}'\n",
            o = out.display()
        );
        crate::test_exec::write_executable(&script, &body);
        let config = CliConfig {
            program: script,
            home: dir.join("home"),
            run_root: dir.join("runs"),
            signed_in: true,
            models: vec![],
        };
        (config, out)
    }

    fn call(runtime: RuntimeChoice, mcp: Option<McpLaunch>) -> Invocation {
        Invocation {
            _gate: GateToken::for_adapter_test(),
            runtime,
            skill: Skill::AskAnswer,
            schema: serde_json::json!({}),
            model: String::new(),
            effort: Effort::Medium,
            tools: vec!["get_person".into(), "Bash".into(), "pin_item".into()],
            packet: b"{}".to_vec(),
            session: None,
            budget_usd: None,
            key: None::<Secret>,
            mcp,
        }
    }

    fn launch() -> McpLaunch {
        McpLaunch {
            binary: "/app/noter-mcp".into(),
            config: "/data/run/mcp/llm_1.json".into(),
            token: Secret::new("tok-secret".into()),
            tools: vec!["get_person".into(), "pin_item".into()],
        }
    }

    #[tokio::test]
    async fn claude_code_runs_noter_mcp_as_its_only_server_with_the_token_in_a_private_config() {
        let dir = tempfile::tempdir().unwrap();
        let (config, out) = fake_cli(dir.path());
        std::fs::create_dir(&config.home).unwrap();
        let adapter = ClaudeCode::new(config);
        let _ = adapter
            .invoke(call(RuntimeChoice::ClaudeAccount, Some(launch())))
            .await;
        let args = std::fs::read_to_string(out.join("args")).unwrap();
        assert!(args.contains("--strict-mcp-config"));
        // The built-in tools exclude Bash and noter's tools; those are allowed by their MCP names.
        assert!(args.contains("--tools\n\n--allowedTools"), "{args}");
        assert!(
            args.contains("--allowedTools\nmcp__noter__get_person,mcp__noter__pin_item"),
            "{args}"
        );
        let mcp: serde_json::Value =
            serde_json::from_slice(&std::fs::read(out.join("mcp.json")).unwrap()).unwrap();
        let servers = mcp["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers["noter"]["command"], "/app/noter-mcp");
        assert_eq!(servers["noter"]["args"][0], "/data/run/mcp/llm_1.json");
        assert_eq!(servers["noter"]["env"]["NOTER_MCP_TOKEN"], "tok-secret");
        // No token on the command line, and no run directory left behind.
        assert!(!args.contains("tok-secret"));
        assert_eq!(
            std::fs::read_dir(dir.path().join("runs/runs"))
                .unwrap()
                .count(),
            0
        );

        // Without tools the config is the M2 one: no server at all.
        let _ = adapter
            .invoke(call(RuntimeChoice::ClaudeAccount, None))
            .await;
        let mcp: serde_json::Value =
            serde_json::from_slice(&std::fs::read(out.join("mcp.json")).unwrap()).unwrap();
        assert_eq!(mcp, serde_json::json!({"mcpServers": {}}));
    }

    #[tokio::test]
    async fn codex_gets_noter_mcp_through_its_environment_never_the_command_line() {
        let dir = tempfile::tempdir().unwrap();
        let (config, out) = fake_cli(dir.path());
        std::fs::create_dir(&config.home).unwrap();
        let adapter = Codex::new(config);
        let _ = adapter
            .invoke(call(RuntimeChoice::ChatgptAccount, Some(launch())))
            .await;
        let args = std::fs::read_to_string(out.join("args")).unwrap();
        assert!(
            args.contains("mcp_servers.noter.command=\"/app/noter-mcp\""),
            "{args}"
        );
        assert!(
            args.contains("mcp_servers.noter.args=[\"/data/run/mcp/llm_1.json\"]"),
            "{args}"
        );
        assert!(
            args.contains("mcp_servers.noter.env_vars=[\"NOTER_MCP_TOKEN\"]"),
            "{args}"
        );
        assert!(
            args.contains("mcp_servers.noter.enabled_tools=[\"get_person\",\"pin_item\"]"),
            "{args}"
        );
        assert!(!args.contains("tok-secret"));
        assert_eq!(
            std::fs::read_to_string(out.join("token")).unwrap(),
            "tok-secret"
        );
    }

    #[tokio::test]
    async fn a_cold_cli_probe_does_not_block_the_async_run_worker() {
        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("probe-started");
        let release = dir.path().join("probe-release");
        let claude = dir.path().join("claude");
        crate::test_exec::write_executable(&claude, &format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then touch '{}'; while [ ! -f '{}' ]; do sleep 0.01; done; echo '2.1.296'; exit 0; fi\ncat >/dev/null\necho '{{\"is_error\":false,\"structured_output\":{{\"answer_md\":\"\",\"citations\":[],\"found\":false}},\"usage\":{{}}}}'\n",
                started.display(),
                release.display(),
            ));
        let codex = dir.path().join("codex");
        crate::test_exec::write_executable(&codex, "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'codex-cli 0.163.0'; exit 0; fi\necho '{}'\n");
        let config = |program: PathBuf, signed_in| CliConfig {
            program,
            home: dir.path().join("home"),
            run_root: dir.path().join("runs"),
            signed_in,
            models: vec!["test-model".into()],
        };
        let adapters = Adapters::real(
            config(claude, true),
            config(codex, false),
            OllamaConfig {
                url: "http://127.0.0.1:1".into(),
                models: vec![],
            },
        );
        let path = dir.path().join("noter.db");
        let store = Arc::new(Store::open(&path, &[noter_db::MIGRATIONS]).unwrap());
        let llm = Llm::new(store, adapters, || TimestampMs(1_792_000_000_000));
        let packet = Packet {
            what: AuditWhat::Outputs,
            items: vec![],
            people: vec![],
            context: PacketContext::default(),
        };
        let (_, privacy) = watch::channel(Privacy {
            mode: PrivacyMode::CloudAllowed,
            sensitive: false,
            offline: false,
        });
        let mut req = RunRequest::new(Skill::AskAnswer, "test", packet, TaskKind::Ask, privacy);
        req.settings.configured = Some(RuntimeChoice::ClaudeAccount);

        let (probe_started, probe_rx) = tokio::sync::oneshot::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let started_path = started.clone();
        let release_path = release.clone();
        let controller = std::thread::spawn(move || {
            while !started_path.exists() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = probe_started.send(());
            let responsive = ready_rx.recv_timeout(Duration::from_millis(500)).is_ok();
            std::fs::write(release_path, "release").unwrap();
            responsive
        });
        tokio::spawn(async move {
            let _ = probe_rx.await;
            let _ = ready_tx.send(());
        });

        let _ = llm.run_once(req).await;
        assert!(
            controller.join().unwrap(),
            "a cold CLI version probe blocked the Tokio worker"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn only_an_ask_or_post_call_run_under_cloud_allowed_without_sensitive_context_may_relay() {
    let cloud_ok = cloud();
    let rows = [
        (TaskKind::Ask, cloud_ok, true),
        (TaskKind::PostCall, cloud_ok, true),
        (TaskKind::Live, cloud_ok, false),
        (
            TaskKind::Handoff {
                target: noter_protocol::RuntimeChoice::ClaudeAccount,
            },
            cloud_ok,
            false,
        ),
        (
            TaskKind::Ask,
            Privacy {
                mode: noter_protocol::PrivacyMode::CloudRedacted,
                ..cloud_ok
            },
            false,
        ),
        (
            TaskKind::Ask,
            Privacy {
                mode: noter_protocol::PrivacyMode::LocalOnly,
                ..cloud_ok
            },
            false,
        ),
        (
            TaskKind::PostCall,
            Privacy {
                sensitive: true,
                ..cloud_ok
            },
            false,
        ),
        (
            TaskKind::Ask,
            Privacy {
                offline: true,
                ..cloud_ok
            },
            false,
        ),
    ];
    for (task, privacy, relay) in rows {
        let host = Arc::new(Host::default());
        let f = with_host(None, &host);
        f.privacy.send_replace(privacy);
        let mut req = f.request(Skill::RoleReview, task);
        req.settings.tools = vec!["get_person".into()];
        let _ = f.llm.run_once(req).await;
        let started = host.started.lock().unwrap();
        assert_eq!(started.len(), 1, "{task:?} {privacy:?}");
        assert_eq!(started[0].live_ok, relay, "{task:?} {privacy:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_cloud_tool_result_naming_one_normal_call_remains_releasable() {
    let host = Arc::new(Host::default());
    let f = with_host(Some(SLOW), &host);
    let (id, run) = running(&f, &host, tool_request(&f)).await;
    let released = f
        .llm
        .release_tool_result(
            &noter_protocol::LlmRunId::new(&id),
            &[],
            json!({"call_id": "call_1", "text": "safe result"}),
        )
        .unwrap();
    assert_eq!(released["call_id"], "call_1");
    assert_eq!(released["text"], "safe result");
    assert_eq!(
        f.count("SELECT count(*) FROM audit_log WHERE kind = 'tool_result'"),
        1
    );
    run.abort();
}

#[test]
// #1219 (owner, 23 Nov): the tested version and newer run, newer than the tested range with a
// warning; older is refused.
fn a_tested_range_admits_newer_versions_and_marks_them_untested() {
    let codex = Tested {
        min: [0, 163, 0],
        below: [0, 164, 0],
        version: "0.163.0",
    };
    assert!(!codex.admits("0.162.9"));
    assert!(codex.admits("0.163.5") && !codex.untested("0.163.5"));
    assert!(codex.admits("0.171.0") && codex.untested("0.171.0"));
    assert!(codex.admits("1.0.0-beta.1") && codex.untested("1.0.0-beta.1"));
    assert!(!codex.admits("not a version") && !codex.untested("not a version"));
}
