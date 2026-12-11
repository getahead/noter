//! FEATURE cpt-noter-feature-core-people (slice 2): voice profiles with encrypted centroids,
//! speaker matching at archive install, and carry-forward.

mod common;
use common::{call, count, exec, item, part, person, row, speaker, text, Events};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::sync::Arc;

use noter_core::testing;
use noter_core::{Clock, Core, CoreDeps, KeychainLocked, MemorySecrets, Secret, SecretStore};
use noter_db::Insert;
use noter_protocol::error::ValidationRule;
use noter_protocol::ipc::{Caller, CommandCtx, CoreApi};
use noter_protocol::model::*;
use noter_protocol::*;
use serde_json::json;

const NOW: i64 = 1_792_137_600_000;
const DAY: i64 = 86_400_000;

struct Moving(AtomicI64);

impl Clock for Moving {
    fn now(&self) -> TimestampMs {
        TimestampMs(self.0.load(Ordering::SeqCst))
    }
}

struct Rig {
    core: Core,
    clock: Arc<Moving>,
    secrets: Arc<MemorySecrets>,
}

#[derive(Default)]
struct CountingSecrets {
    inner: MemorySecrets,
    gets: AtomicUsize,
}

impl SecretStore for CountingSecrets {
    fn get(&self, account: &str) -> Result<Option<Secret>, KeychainLocked> {
        self.gets.fetch_add(1, AtomicOrdering::SeqCst);
        self.inner.get(account)
    }

    fn set(&self, account: &str, secret: &Secret) -> Result<(), KeychainLocked> {
        self.inner.set(account, secret)
    }

    fn remove(&self, account: &str) -> Result<(), KeychainLocked> {
        self.inner.remove(account)
    }
}

fn open_counting(dir: &Path) -> (Core, Arc<CountingSecrets>) {
    let secrets = Arc::new(CountingSecrets::default());
    let deps = CoreDeps {
        secrets: secrets.clone(),
        ..CoreDeps::new(
            Arc::new(Moving(AtomicI64::new(NOW))),
            Arc::new(Events::default()),
        )
    };
    (Core::open(dir, deps).expect("core opens"), secrets)
}

fn open(dir: &Path) -> Rig {
    let clock = Arc::new(Moving(AtomicI64::new(NOW)));
    let secrets = Arc::new(MemorySecrets::default());
    let deps = CoreDeps {
        secrets: secrets.clone(),
        ..CoreDeps::new(clock.clone(), Arc::new(Events::default()))
    };
    Rig {
        core: Core::open(dir, deps).expect("core opens"),
        clock,
        secrets,
    }
}

fn ctx() -> CommandCtx {
    CommandCtx {
        caller: Caller::Window {
            label: WindowLabel::Main,
        },
    }
}

fn archive(id: &str, call_id: &str, person: Option<&str>, n: i64) -> Insert {
    row(
        "speakers",
        &[
            ("id", json!(id)),
            ("call_id", json!(call_id)),
            ("label", json!(id)),
            ("n", json!(n)),
            ("channel", json!("sys")),
            ("person_id", json!(person)),
            ("named_by", json!(person.map(|_| "you"))),
            ("pass", json!("archive")),
        ],
    )
}

fn set_centroid(dir: &Path, core: &Core, speaker: &str, vector: &[f32]) {
    let blob = testing::seal_centroid(core, vector).unwrap();
    noter_db::rusqlite::Connection::open(dir.join("noter.db"))
        .unwrap()
        .execute(
            "UPDATE speakers SET centroid = ?1 WHERE id = ?2",
            (blob, speaker),
        )
        .unwrap();
}

/// A unit-ish 256-d vector: a hot dimension plus a tilt toward the next one.
fn voice(hot: usize, tilt: f32) -> Vec<f32> {
    let mut v = vec![0.0; 256];
    v[hot] = 1.0;
    v[hot + 1] = tilt;
    v
}

fn args(person: &str, from: Option<&str>) -> VoiceProfileArgs {
    VoiceProfileArgs {
        person_id: PersonId::new(person),
        from_speaker: from.map(SpeakerId::new),
    }
}

async fn enable(core: &Core, person: &str, seed: &str) -> VoiceProfileView {
    core.voice_profile_create(&ctx(), args(person, Some(seed)))
        .await
        .unwrap()
}

async fn named(_core: &Core, speaker: &str, dir: &Path) -> (Option<String>, Option<String>) {
    (
        text(
            dir,
            &format!("SELECT person_id FROM speakers WHERE id = '{speaker}'"),
        ),
        text(
            dir,
            &format!("SELECT named_by FROM speakers WHERE id = '{speaker}'"),
        ),
    )
}

/// Anna and Boris each have a named voice in an old call; call_new has two unnamed voices.
fn world(dir: &Path, core: &Core, anna: &[f32], boris: &[f32], new_a: &[f32], new_b: &[f32]) {
    core.store()
        .insert_batch(vec![
            call("call_old", NOW - 10 * DAY),
            call("call_new", NOW - DAY),
            person("per_anna", "Anna Koval"),
            person("per_boris", "Boris Ivanov"),
            archive("old_anna", "call_old", Some("per_anna"), 1),
            archive("old_boris", "call_old", Some("per_boris"), 2),
            archive("new_a", "call_new", None, 1),
            archive("new_b", "call_new", None, 2),
        ])
        .unwrap();
    for (id, v) in [
        ("old_anna", anna),
        ("old_boris", boris),
        ("new_a", new_a),
        ("new_b", new_b),
    ] {
        set_centroid(dir, core, id, v);
    }
}

#[tokio::test]
async fn people_list_reads_the_voice_key_once_for_all_suggestions() {
    let dir = tempfile::tempdir().unwrap();
    let (core, secrets) = open_counting(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.2),
        &voice(40, 0.1),
    );
    core.voice_profile_create(&ctx(), args("per_anna", Some("old_anna")))
        .await
        .unwrap();
    secrets.gets.store(0, AtomicOrdering::SeqCst);

    let list = core
        .people_list(&ctx(), PeopleListArgs { query: None })
        .await
        .unwrap();

    assert_eq!(list.unnamed.len(), 2);
    assert_eq!(
        list.unnamed
            .iter()
            .filter(|speaker| speaker.suggestion.is_some())
            .count(),
        1
    );
    assert_eq!(secrets.gets.load(AtomicOrdering::SeqCst), 1);
}

#[tokio::test]
async fn a_locked_keychain_refuses_and_nothing_is_stored() {
    let dir = tempfile::tempdir().unwrap();
    let rig = open(dir.path());
    rig.core
        .store()
        .insert_batch(vec![person("per_anna", "Anna Koval"), call("c", NOW), {
            let mut s = speaker("old", "c", "old", Some("per_anna"), None);
            s.values.push(("pass", json!("archive")));
            s
        }])
        .unwrap();
    rig.secrets.set_locked(true);
    let err = rig
        .core
        .voice_profile_create(&ctx(), args("per_anna", Some("old")))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::KeychainLocked);
    assert_eq!(count(dir.path(), "SELECT count(*) FROM voice_profiles"), 0);
    assert_eq!(
        count(
            dir.path(),
            "SELECT voice_profile_optin FROM people WHERE id = 'per_anna'"
        ),
        0
    );
}

#[tokio::test]
async fn create_encrypts_every_centroid_and_returns_only_counts() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    let v = voice(3, 0.2);
    world(
        dir.path(),
        &core,
        &v,
        &voice(40, 0.1),
        &voice(3, 0.2),
        &voice(90, 0.0),
    );
    let view = enable(&core, "per_anna", "old_anna").await;
    assert!(view.enabled);
    assert_eq!(view.centroids, 1);
    assert_eq!(view.opted_in_at, Some(TimestampMs(NOW)));
    let read = core
        .person_get(
            &ctx(),
            PersonIdArgs {
                person_id: PersonId::new("per_anna"),
            },
        )
        .await
        .unwrap();
    let read = serde_json::to_value(read).unwrap();
    assert_eq!(read["person"]["voice_profile_stats"]["opted_in_at"], NOW);
    assert_eq!(read["person"]["voice_profile_stats"]["profiles"], 1);
    assert_eq!(read["person"]["voice_profile_stats"]["matched_calls"], 0);
    let blob: Vec<u8> = noter_db::rusqlite::Connection::open(dir.path().join("noter.db"))
        .unwrap()
        .query_row("SELECT embedding FROM voice_profiles", [], |r| r.get(0))
        .unwrap();
    let plain: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    assert_ne!(blob, plain);
    assert!(!blob.windows(plain.len()).any(|w| w == plain));
    let serialized_blob = serde_json::to_string(&blob).unwrap();
    let db = noter_db::rusqlite::Connection::open(dir.path().join("noter.db")).unwrap();
    let mut stmt = db
        .prepare("SELECT before, after, delta FROM changes")
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok([
                r.get::<_, noter_db::rusqlite::types::Value>(0)?,
                r.get::<_, noter_db::rusqlite::types::Value>(1)?,
                r.get::<_, noter_db::rusqlite::types::Value>(2)?,
            ])
        })
        .unwrap();
    for row in rows {
        for value in row.unwrap() {
            let bytes = match value {
                noter_db::rusqlite::types::Value::Text(text) => text.into_bytes(),
                noter_db::rusqlite::types::Value::Blob(bytes) => bytes,
                _ => continue,
            };
            assert!(
                !bytes.windows(blob.len()).any(|window| window == blob),
                "stored biometric bytes in change log"
            );
            assert!(
                !bytes
                    .windows(serialized_blob.len())
                    .any(|window| window == serialized_blob.as_bytes()),
                "stored biometric blob in change log"
            );
        }
    }
    // Nothing biometric reaches the change log under another field name.
    assert_eq!(
        count(
            dir.path(),
            "SELECT count(*) FROM changes WHERE after LIKE '%embedding%' OR after LIKE '%centroid%'"
        ),
        0
    );
    let json = serde_json::to_string(
        &core
            .people_list(&ctx(), PeopleListArgs { query: None })
            .await
            .unwrap(),
    )
    .unwrap();
    assert!(!json.contains("embedding") && !json.contains("centroid"));
}

#[tokio::test]
async fn create_checks_the_person_and_the_seed() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.2),
        &voice(90, 0.0),
    );
    let missing = core
        .voice_profile_create(&ctx(), args("per_nobody", None))
        .await;
    assert_eq!(missing.unwrap_err().code, ErrorCode::NotFound);
    let ghost = core
        .voice_profile_create(&ctx(), args("per_anna", Some("spk_ghost")))
        .await;
    assert_eq!(ghost.unwrap_err().code, ErrorCode::NotFound);
    let theirs = core
        .voice_profile_create(&ctx(), args("per_anna", Some("old_boris")))
        .await
        .unwrap_err();
    assert_eq!(theirs.code, ErrorCode::InvalidInput);
    assert!(matches!(
        theirs.detail,
        Some(ErrorDetail::Validation {
            rule: ValidationRule::OutOfRange,
            ..
        })
    ));
    // Without a seed the person's own named archive voices are used.
    let view = core
        .voice_profile_create(&ctx(), args("per_anna", None))
        .await
        .unwrap();
    assert_eq!(view.centroids, 1);
}

#[tokio::test]
async fn a_voice_above_the_threshold_is_named_and_one_below_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    // new_a is Anna's voice; new_b is far from both.
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.25),
        &voice(90, 0.0),
    );
    enable(&core, "per_anna", "old_anna").await;
    assert_eq!(
        testing::match_profiles(&core, &CallId::new("call_new")).unwrap(),
        1
    );
    let (who, by) = named(&core, "new_a", dir.path()).await;
    assert_eq!(who.as_deref(), Some("per_anna"));
    assert_eq!(by.as_deref(), Some("voice_profile"));
    assert_eq!(named(&core, "new_b", dir.path()).await.0, None);
    // A second matching speaker in the same retained call is still one matched call.
    exec(
        dir.path(),
        "UPDATE speakers SET person_id = 'per_anna', named_by = 'voice_profile' WHERE id = 'new_b'",
    )
    .unwrap();
    let args = PersonIdArgs {
        person_id: PersonId::new("per_anna"),
    };
    let read = core.person_get(&ctx(), args.clone()).await.unwrap();
    assert_eq!(read.person.voice_profile_stats.unwrap().matched_calls, 1);
    // The old manually named sample is not a match. Deleted calls cease to count.
    exec(dir.path(), "DELETE FROM calls WHERE id = 'call_new'").unwrap();
    let read = core.person_get(&ctx(), args.clone()).await.unwrap();
    assert_eq!(read.person.voice_profile_stats.unwrap().matched_calls, 0);
    core.voice_profile_delete(&ctx(), args.clone())
        .await
        .unwrap();
    assert!(core
        .person_get(&ctx(), args)
        .await
        .unwrap()
        .person
        .voice_profile_stats
        .is_none());
}

#[tokio::test]
async fn a_close_runner_up_leaves_the_voice_unnamed_unless_an_attendee_narrows_it() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    // Anna and Boris sound alike: the new voice sits between them.
    world(
        dir.path(),
        &core,
        &voice(3, 0.5),
        &voice(3, 0.6),
        &voice(3, 0.55),
        &voice(90, 0.0),
    );
    enable(&core, "per_anna", "old_anna").await;
    enable(&core, "per_boris", "old_boris").await;
    let call = CallId::new("call_new");
    assert_eq!(testing::match_profiles(&core, &call).unwrap(), 0);
    assert_eq!(named(&core, "new_a", dir.path()).await.0, None);
    // The calendar named only Boris as an attendee: the others are not asked.
    core.store()
        .insert_batch(vec![part("call_new", "per_boris")])
        .unwrap();
    assert_eq!(testing::match_profiles(&core, &call).unwrap(), 1);
    assert_eq!(
        named(&core, "new_a", dir.path()).await.0.as_deref(),
        Some("per_boris")
    );
}

#[tokio::test]
async fn a_profile_unused_for_ninety_days_stops_matching_until_refreshed() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, clock, .. } = open(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.2),
        &voice(90, 0.0),
    );
    enable(&core, "per_anna", "old_anna").await;
    clock.0.store(NOW + 91 * DAY, Ordering::SeqCst);
    let page = core
        .person_get(
            &ctx(),
            PersonIdArgs {
                person_id: PersonId::new("per_anna"),
            },
        )
        .await
        .unwrap();
    let _ = page;
    assert_eq!(
        testing::match_profiles(&core, &CallId::new("call_new")).unwrap(),
        0
    );
    let refreshed = enable(&core, "per_anna", "old_anna").await;
    assert!(refreshed.enabled);
    assert_eq!(
        testing::match_profiles(&core, &CallId::new("call_new")).unwrap(),
        1
    );
}

#[tokio::test]
async fn deleting_a_profile_removes_centroids_keeps_names_and_wins_over_a_match() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.2),
        &voice(90, 0.0),
    );
    enable(&core, "per_anna", "old_anna").await;
    let view = core
        .voice_profile_delete(
            &ctx(),
            PersonIdArgs {
                person_id: PersonId::new("per_anna"),
            },
        )
        .await
        .unwrap();
    assert!(!view.enabled);
    assert_eq!(view.centroids, 0);
    assert_eq!(count(dir.path(), "SELECT count(*) FROM voice_profiles"), 0);
    // The speaker named earlier keeps the name; a match after the deletion names no one.
    assert_eq!(
        named(&core, "old_anna", dir.path()).await.0.as_deref(),
        Some("per_anna")
    );
    assert_eq!(
        testing::match_profiles(&core, &CallId::new("call_new")).unwrap(),
        0
    );
    assert_eq!(named(&core, "new_a", dir.path()).await.0, None);
}

#[tokio::test]
async fn carry_offers_open_items_for_the_calls_people_and_returns_them_at_stop() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    core.store()
        .insert_batch(vec![
            call("call_old", NOW - 3 * DAY),
            call("call_live", NOW),
            call("call_elsewhere", NOW - 2 * DAY),
            person("per_anna", "Anna Koval"),
            person("per_boris", "Boris Petrov"),
            part("call_old", "per_anna"),
            part("call_live", "per_anna"),
            part("call_elsewhere", "per_boris"),
            item("itm_open", "call_old", "action_item", Some("per_anna")),
            item("itm_closed", "call_old", "action_item", Some("per_anna")),
            item("itm_answered", "call_old", "open_question", None),
            item(
                "itm_elsewhere",
                "call_elsewhere",
                "action_item",
                Some("per_boris"),
            ),
        ])
        .unwrap();
    let live = CallId::new("call_live");
    assert_eq!(testing::carry_start(&core, &live).unwrap(), 3);
    assert_eq!(
        text(
            dir.path(),
            "SELECT status FROM items WHERE id = 'itm_elsewhere'"
        )
        .as_deref(),
        Some("open"),
        "an unrelated call's item is not carried"
    );
    assert_eq!(
        text(dir.path(), "SELECT status FROM items WHERE id = 'itm_open'").as_deref(),
        Some("carried")
    );
    // Closed or answered meanwhile: stays that way at stop.
    exec(
        dir.path(),
        "UPDATE items SET status = 'done' WHERE id = 'itm_closed'",
    )
    .unwrap();
    exec(
        dir.path(),
        "UPDATE items SET status = 'answered_in_call' WHERE id = 'itm_answered'",
    )
    .unwrap();
    testing::carry_end(&core, &live).unwrap();
    for (id, want) in [
        ("itm_open", "open"),
        ("itm_closed", "done"),
        ("itm_answered", "answered_in_call"),
    ] {
        assert_eq!(
            text(
                dir.path(),
                &format!("SELECT status FROM items WHERE id = '{id}'")
            )
            .as_deref(),
            Some(want)
        );
    }
    assert_eq!(
        text(
            dir.path(),
            "SELECT call_id FROM items WHERE id = 'itm_open'"
        )
        .as_deref(),
        Some("call_old")
    );
}

#[tokio::test]
async fn unknown_people_carry_nothing_and_metrics_off_leaves_talk_time_alone() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    core.store()
        .insert_batch(vec![
            call("call_old", NOW - DAY),
            call("call_live", NOW),
            person("per_anna", "Anna Koval"),
            part("call_old", "per_anna"),
            part("call_live", "per_anna"),
            item("itm_open", "call_old", "action_item", Some("per_anna")),
        ])
        .unwrap();
    let live = CallId::new("call_live");
    exec(
        dir.path(),
        "DELETE FROM call_participants WHERE call_id = 'call_live'",
    )
    .unwrap();
    assert_eq!(testing::carry_start(&core, &live).unwrap(), 0);
    exec(dir.path(), "INSERT INTO call_participants (id, call_id, person_id) VALUES ('cpx', 'call_live', 'per_anna')").unwrap();
    // Behaviour metrics are off by default: no talk time is kept.
    exec(dir.path(), "INSERT INTO speakers (id, call_id, label, n, channel, person_id, pass) VALUES ('sp_live', 'call_live', 'spk_0', 1, 'sys', 'per_anna', 'live')").unwrap();
    exec(dir.path(), "INSERT INTO segments (id, call_id, speaker_id, channel, t0_ms, t1_ms, text, text_norm, pass) VALUES ('sg', 'call_live', 'sp_live', 'sys', 0, 5000, 'hi', 'hi', 'live')").unwrap();
    testing::carry_end(&core, &live).unwrap();
    assert_eq!(
        count(
            dir.path(),
            "SELECT count(*) FROM call_participants WHERE talk_time_ms IS NOT NULL"
        ),
        0
    );
    let settings = core.settings_get(&ctx(), NoArgs {}).await.unwrap();
    let mut privacy = settings.privacy.clone();
    privacy.behaviour_metrics = true;
    core.settings_update(
        &ctx(),
        SettingsUpdateArgs {
            rev: settings.rev,
            section: SettingsSection::Privacy(privacy),
        },
    )
    .await
    .unwrap();
    testing::carry_end(&core, &live).unwrap();
    assert_eq!(
        count(
            dir.path(),
            "SELECT talk_time_ms FROM call_participants WHERE call_id = 'call_live'"
        ),
        5000
    );
}

fn anna() -> PersonIdArgs {
    PersonIdArgs {
        person_id: PersonId::new("per_anna"),
    }
}

// #1278: a profile names its voice where it is still unnamed in past calls, as one undoable change.
#[tokio::test]
async fn rematch_names_only_unnamed_past_speakers_and_undoes_as_one_change() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.25),
        &voice(90, 0.0),
    );
    // A second past call with Anna's voice unnamed, and one where the user named that voice Boris.
    core.store()
        .insert_batch(vec![
            call("call_two", NOW - 2 * DAY),
            call("call_three", NOW - 3 * DAY),
            archive("two_a", "call_two", None, 1),
            archive("three_a", "call_three", Some("per_boris"), 1),
        ])
        .unwrap();
    set_centroid(dir.path(), &core, "two_a", &voice(3, 0.22));
    set_centroid(dir.path(), &core, "three_a", &voice(3, 0.21));
    enable(&core, "per_anna", "old_anna").await;

    let done = core.voice_profile_rematch(&ctx(), anna()).await.unwrap();
    assert_eq!((done.calls, done.speakers), (2, 2));
    assert_eq!(
        named(&core, "new_a", dir.path()).await.1.as_deref(),
        Some("voice_profile")
    );
    assert_eq!(
        named(&core, "two_a", dir.path()).await.0.as_deref(),
        Some("per_anna")
    );
    // Never over a name the user gave, and never a voice that does not match.
    assert_eq!(
        named(&core, "three_a", dir.path()).await.0.as_deref(),
        Some("per_boris")
    );
    assert_eq!(named(&core, "new_b", dir.path()).await.0, None);
    // Both calls now count Anna as a participant.
    assert_eq!(
        count(dir.path(), "SELECT count(*) FROM call_participants WHERE person_id = 'per_anna' AND call_id IN ('call_new', 'call_two')"),
        2
    );

    // A second run finds nothing left: no change handle.
    let again = core.voice_profile_rematch(&ctx(), anna()).await.unwrap();
    assert_eq!((again.calls, again.speakers, again.change_id), (0, 0, None));

    // One Undo takes back every name it gave.
    core.change_undo(
        &ctx(),
        UndoArgs {
            target: UndoTarget::Change {
                change_id: done.change_id.unwrap(),
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(named(&core, "new_a", dir.path()).await, (None, None));
    assert_eq!(named(&core, "two_a", dir.path()).await, (None, None));
    assert_eq!(
        named(&core, "three_a", dir.path()).await.0.as_deref(),
        Some("per_boris")
    );
}

#[tokio::test]
async fn rematch_without_a_profile_names_no_one_and_an_unknown_person_is_not_found() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.25),
        &voice(90, 0.0),
    );
    let none = core.voice_profile_rematch(&ctx(), anna()).await.unwrap();
    assert_eq!((none.calls, none.speakers, none.change_id), (0, 0, None));
    assert_eq!(named(&core, "new_a", dir.path()).await.0, None);
    let err = core
        .voice_profile_rematch(
            &ctx(),
            PersonIdArgs {
                person_id: PersonId::new("per_nobody"),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}

fn retained_voices(dir: &Path) -> Arc<Core> {
    let deps = CoreDeps {
        engine: Arc::new(noter_engine_client::scripted::ScriptedEngine::new().with_container(dir)),
        ..CoreDeps::new(
            Arc::new(Moving(AtomicI64::new(NOW))),
            Arc::new(Events::default()),
        )
    };
    let core = Arc::new(Core::open(dir, deps).unwrap());
    core.start_first_run();
    core.store()
        .insert_batch(vec![
            call("call_retained", NOW - DAY),
            person("per_anna", "Anna Koval"),
            archive("old_anna", "call_retained", Some("per_anna"), 1),
            archive("unnamed", "call_retained", None, 2),
            row(
                "segments",
                &[
                    ("id", json!("sg_seed")),
                    ("call_id", json!("call_retained")),
                    ("speaker_id", json!("old_anna")),
                    ("channel", json!("sys")),
                    ("t0_ms", json!(0)),
                    ("t1_ms", json!(5000)),
                    ("text", json!("first sample")),
                    ("text_norm", json!("first sample")),
                    ("pass", json!("archive")),
                ],
            ),
            row(
                "segments",
                &[
                    ("id", json!("sg_past")),
                    ("call_id", json!("call_retained")),
                    ("speaker_id", json!("unnamed")),
                    ("channel", json!("sys")),
                    ("t0_ms", json!(5000)),
                    ("t1_ms", json!(10000)),
                    ("text", json!("second sample")),
                    ("text_norm", json!("second sample")),
                    ("pass", json!("archive")),
                ],
            ),
        ])
        .unwrap();
    core
}

#[tokio::test]
async fn a_first_profile_finds_voices_archived_before_enrollment() {
    let dir = tempfile::tempdir().unwrap();
    let core = retained_voices(dir.path());
    // The scripted engine returns the same vector for both spans of this call.
    enable(&core, "per_anna", "old_anna").await;
    let result = core.voice_profile_rematch(&ctx(), anna()).await.unwrap();
    assert_eq!((result.calls, result.speakers), (1, 1));
    assert_eq!(
        named(&core, "unnamed", dir.path()).await,
        (Some("per_anna".into()), Some("voice_profile".into()))
    );
    assert_eq!(
        count(
            dir.path(),
            "SELECT count(*) FROM speakers WHERE centroid IS NOT NULL"
        ),
        0
    );
}

#[tokio::test]
async fn splitting_suggests_a_matching_profile_without_naming_the_speaker() {
    let dir = tempfile::tempdir().unwrap();
    let core = retained_voices(dir.path());
    enable(&core, "per_anna", "old_anna").await;
    let result = core
        .transcript_split_segment(
            &ctx(),
            SplitSegmentArgs {
                call_id: CallId::new("call_retained"),
                release_token: None,
                segment_id: SegmentId::new("sg_past"),
                at: 7,
                speaker: SplitSpeaker::New,
                expected_text: Some("second sample".into()),
            },
        )
        .await
        .unwrap();
    let speaker = result
        .speakers
        .iter()
        .find(|s| s.id == result.segments[1].speaker.speaker_id)
        .unwrap();
    assert_eq!(speaker.suggestion.as_ref().unwrap().id.as_str(), "per_anna");
    assert_eq!(speaker.label, SpeakerLabel::Unnamed { n: 3 });
    assert_eq!(speaker.named_by, None);
    assert_eq!(
        named(&core, speaker.id.as_str(), dir.path()).await,
        (None, None)
    );
}

async fn name_proposals(core: &Core) -> Vec<ProposalRow> {
    core.proposals_list(
        &ctx(),
        ProposalsListArgs {
            kinds: vec![ProposalKind::NameSpeaker],
            page: PageRequest::default(),
        },
    )
    .await
    .unwrap()
    .rows
}

// @cpt-algo:cpt-noter-algo-core-maintenance-reconcile:p1
#[tokio::test]
async fn reconcile_proposes_naming_a_past_voice_that_matches_a_profile_and_names_no_one() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.25),
        &voice(90, 0.0),
    );
    enable(&core, "per_anna", "old_anna").await;
    assert_eq!(testing::reconcile_people(&core).unwrap(), 1);
    assert_eq!(
        named(&core, "new_a", dir.path()).await,
        (None, None),
        "nothing is applied"
    );
    let found = name_proposals(&core).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].target.id, "new_a");
    // The same voice is not proposed twice.
    assert_eq!(testing::reconcile_people(&core).unwrap(), 0);
    assert_eq!(name_proposals(&core).await.len(), 1);
    // Accepting names the speaker the way a voice match does.
    core.proposal_decide(
        &ctx(),
        ProposalDecideArgs {
            proposal_id: found[0].id.clone(),
            rev: found[0].rev,
            decision: ProposalDecision::Accept,
        },
    )
    .await
    .unwrap();
    let (who, by) = named(&core, "new_a", dir.path()).await;
    assert_eq!(who.as_deref(), Some("per_anna"));
    assert_eq!(by.as_deref(), Some("voice_profile"));
}

#[tokio::test]
async fn reconcile_never_proposes_over_a_name_the_user_gave() {
    let dir = tempfile::tempdir().unwrap();
    let Rig { core, .. } = open(dir.path());
    world(
        dir.path(),
        &core,
        &voice(3, 0.2),
        &voice(40, 0.1),
        &voice(3, 0.25),
        &voice(90, 0.0),
    );
    enable(&core, "per_anna", "old_anna").await;
    exec(
        dir.path(),
        "UPDATE speakers SET person_id = 'per_boris', named_by = 'you' WHERE id = 'new_a'",
    )
    .unwrap();
    assert_eq!(testing::reconcile_people(&core).unwrap(), 0);
    assert!(name_proposals(&core).await.is_empty());
}
