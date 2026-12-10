use super::super::evidence::CurrentEvidenceReadOptions;
use super::super::*;
use super::support::*;

#[test]
fn scoped_snapshot_keeps_decisions_and_removal_state_across_concurrent_commits() {
    let writer = temp_store();
    writer
        .conn
        .execute_batch("PRAGMA journal_mode=WAL;")
        .unwrap();
    let path = std::path::Path::new(writer.conn.path().unwrap());
    let scope = "project";
    for (id, title) in [
        ("left-old", "First original"),
        ("right-old", "Second original"),
        ("left-new", "First replacement"),
        ("right-new", "Second replacement"),
    ] {
        writer
            .capture_external(
                &decision(title, "Fixture evidence", 0.5, None),
                scope,
                id,
                Some("2026-01-01T00:00:00Z"),
                None,
                None,
            )
            .unwrap();
    }
    let mut handoff = decision("Checkpoint", "Fixture handoff", 0.5, None);
    handoff.kind = "handoff".into();
    writer
        .capture_external(&handoff, scope, "checkpoint", None, None, None)
        .unwrap();
    writer
        .link_git("right-old", "first-commit", "First")
        .unwrap();
    writer
        .link_git("right-old", "second-commit", "Second")
        .unwrap();
    let reader = Store::open_existing_read_only(path, None).unwrap();
    let current = |view: &ScopedCurrentEvidenceSnapshot<'_>, id: &str, limit| {
        let ScopedCurrentRecordResolution::Ok {
            current_id,
            as_of,
            git_refs,
            ..
        } = view.get(id, limit).unwrap()
        else {
            panic!("expected current scoped evidence");
        };
        (current_id, as_of, git_refs.len())
    };

    let view = reader.scoped_current_evidence_snapshot(scope).unwrap();
    let (left, time, _) = current(&view, "left-old", Some(0));
    assert_eq!(left, "left-old");
    assert!(!view.was_handoff_removed("checkpoint").unwrap());
    writer
        .supersede_with_existing(scope, "left-old", "left-new")
        .unwrap();
    writer
        .supersede_with_existing(scope, "right-old", "right-new")
        .unwrap();
    assert_eq!(
        writer.remove_current_handoff(scope, "checkpoint").unwrap(),
        Some(1)
    );
    assert_eq!(
        current(&view, "right-old", Some(1)),
        ("right-old".into(), time, 1)
    );
    assert!(!view.was_handoff_removed("checkpoint").unwrap());
    drop(view);

    let next = reader.scoped_current_evidence_snapshot(scope).unwrap();
    assert_eq!(current(&next, "left-old", Some(0)).0, "left-new");
    assert_eq!(current(&next, "right-old", Some(0)).0, "right-new");
    assert!(next.was_handoff_removed("checkpoint").unwrap());
}

#[test]
fn scoped_snapshot_keeps_exact_eligibility_and_ranked_candidates_at_one_boundary() {
    let writer = temp_store();
    writer
        .conn
        .execute_batch("PRAGMA journal_mode=WAL;")
        .unwrap();
    let scope = "review";
    let fixture = decision("Phonograph calibration", "Recorded evidence", 0.5, None);
    let inserted = |id: &str, scope, at| {
        writer
            .capture_external(&fixture, scope, id, Some(at), None, None)
            .unwrap()
    };
    let activation = "2020-01-02T00:00:00Z";
    // Distinct payloads preserve separate immutable records.
    inserted("pending", scope, activation);
    writer
        .capture_external(
            &decision("Phonograph bearing", "Different scope", 0.5, None),
            "foreign",
            "foreign",
            Some(activation),
            None,
            None,
        )
        .unwrap();
    let path = std::path::Path::new(writer.conn.path().unwrap());
    let reader = Store::open_existing_read_only(path, None).unwrap();
    let activation_epoch = reader.temporal_epoch(activation).unwrap().unwrap();
    let ids = |view: &ScopedCurrentEvidenceSnapshot<'_>| {
        view.search_current_records_explain("phonograph", &[], 10)
            .unwrap()
            .into_iter()
            .map(|(record, _)| record.id)
            .collect::<Vec<_>>()
    };

    let before = reader
        .scoped_current_evidence_snapshot_at(scope, activation_epoch - 1)
        .unwrap();
    assert!(before.get_exact_record("pending", false).unwrap().is_none());
    assert_eq!(
        before
            .get_exact_record("pending", true)
            .unwrap()
            .unwrap()
            .id,
        "pending"
    );
    assert!(matches!(
        before.get("pending", Some(0)).unwrap(),
        ScopedCurrentRecordResolution::Error {
            code: ScopedCurrentEvidenceErrorCode::NotYetValid,
            ..
        }
    ));
    assert!(before.get_exact_record("foreign", true).unwrap().is_none());
    assert!(ids(&before).is_empty());
    drop(before);

    let active = reader
        .scoped_current_evidence_snapshot_at(scope, activation_epoch)
        .unwrap();
    assert!(active.get_exact_record("pending", false).unwrap().is_some());
    writer
        .capture_external(
            &decision("Phonograph needle", "Concurrent record", 0.5, None),
            scope,
            "concurrent",
            Some(activation),
            None,
            None,
        )
        .unwrap();
    assert_eq!(ids(&active), ["pending"]);
    drop(active);

    let fresh = reader
        .scoped_current_evidence_snapshot_at(scope, activation_epoch)
        .unwrap();
    let mut ranked_ids = ids(&fresh);
    ranked_ids.sort();
    assert_eq!(ranked_ids, ["concurrent", "pending"]);
}

#[test]
fn bounded_git_references_keep_order_and_the_same_scoped_identity() {
    let store = temp_store();
    store
        .capture_external(
            &decision("Storage", "SQLite with WAL", 0.5, None),
            "scope-a",
            "record-a",
            None,
            None,
            None,
        )
        .unwrap();
    store.conn.execute_batch(
        "INSERT INTO decision_git_refs(decision_id,commit_hash,commit_subject,created_at) VALUES
         ('record-a','z-new','Newest Z','2026-12-02'),
         ('record-a','a-new','Newest A','2026-12-02'),
         ('record-a','old','Older','2026-12-01');"
    ).unwrap();
    let full = store
        .get_current_evidence_in_scope("record-a", "scope-a")
        .unwrap();
    let ScopedCurrentRecordResolution::Ok {
        evidence_identity,
        git_refs,
        ..
    } = full
    else {
        panic!("expected sealed evidence");
    };
    let expected = ["a-new", "z-new", "old"];
    assert_eq!(
        git_refs
            .iter()
            .map(|reference| reference.commit_hash.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    for limit in [0, 1, 2, 3, usize::MAX] {
        let bounded = store
            .get_current_evidence_in_scope_with_git_ref_limit("record-a", "scope-a", Some(limit))
            .unwrap();
        let ScopedCurrentRecordResolution::Ok {
            evidence_identity: identity,
            git_refs,
            ..
        } = bounded
        else {
            panic!("expected sealed bounded evidence");
        };
        assert_eq!(identity, evidence_identity);
        assert_eq!(
            git_refs
                .iter()
                .map(|reference| reference.commit_hash.as_str())
                .collect::<Vec<_>>(),
            expected[..limit.min(expected.len())]
        );
    }
    let foreign = store
        .get_current_evidence_in_scope_with_git_ref_limit("record-a", "scope-b", Some(0))
        .unwrap();
    assert!(matches!(
        foreign,
        ScopedCurrentRecordResolution::Error { .. }
    ));
}

#[test]
fn current_evidence_resolves_a_stale_link_and_returns_current_git_proof() {
    let store = temp_store();
    store
        .capture_external(
            &decision("database choice", "sqlite", 0.5, None),
            "global",
            "aaa",
            Some("2026-01-01T00:00:00Z"),
            None,
            None,
        )
        .unwrap();
    store
        .capture_external(
            &decision("database choice", "postgres now", 0.5, None),
            "global",
            "bbb",
            Some("2026-02-01T00:00:00Z"),
            None,
            Some("aaa"),
        )
        .unwrap();
    store.link_git("aaa", "old-commit", "Use SQLite").unwrap();
    store
        .link_git("bbb", "new-commit", "Move to Postgres")
        .unwrap();

    let as_of = iso_to_epoch("2026-03-01T00:00:00Z").unwrap();
    let evidence = store.get_current_evidence_at("aaa", as_of, 64).unwrap();
    let CurrentRecordResolution::Ok {
        requested_id,
        current_id,
        record,
        supersession_chain,
        git_refs,
        as_of: effective_as_of,
        ..
    } = evidence
    else {
        panic!("expected successful current resolution");
    };
    assert_eq!(requested_id, "aaa");
    assert_eq!(current_id, "bbb");
    assert_eq!(record.id, "bbb");
    assert_eq!(record.content, "postgres now");
    assert_eq!(supersession_chain, ["aaa", "bbb"]);
    assert_eq!(git_refs.len(), 1);
    assert_eq!(git_refs[0].commit_hash, "new-commit");
    assert_eq!(effective_as_of, "2026-03-01T00:00:00Z");
}

#[test]
fn current_evidence_fails_closed_for_a_retired_record_without_a_successor() {
    let store = temp_store();
    store
        .capture_external(
            &decision("retired", "no longer current", 0.5, None),
            "global",
            "retired-id",
            Some("2026-01-01T00:00:00Z"),
            None,
            None,
        )
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE decisions SET valid_until='2026-02-01T00:00:00Z' WHERE id='retired-id'",
            [],
        )
        .unwrap();

    let as_of = iso_to_epoch("2026-03-01T00:00:00Z").unwrap();
    assert!(matches!(
        store
            .get_current_evidence_at("retired-id", as_of, 64)
            .unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::ExpiredWithoutSuccessor,
            ..
        }
    ));
    assert!(matches!(
        store.get_current_evidence_at("missing", as_of, 64).unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::NotFound,
            ..
        }
    ));
}

#[test]
fn current_evidence_distinguishes_broken_cycle_and_traversal_limit() {
    let store = temp_store();
    let row = |id: &str, successor: Option<&str>| ExternalDecision {
        id: id.to_owned(),
        kind: "decision".to_owned(),
        title: format!("record {id}"),
        content: format!("complete body for {id}"),
        importance: 0.5,
        source: "synthetic".to_owned(),
        author: "tester".to_owned(),
        date: "2026-01-01".to_owned(),
        updated_at: None,
        accessed_count: None,
        times_injected: None,
        effectiveness: None,
        tags: None,
        scope: "scope-a".to_owned(),
        valid_from: Some("2026-01-01T00:00:00Z".to_owned()),
        valid_until: successor.map(|_| "2026-02-01T00:00:00Z".to_owned()),
        superseded_by: successor.map(str::to_owned),
        fact_key: None,
        git_refs: Vec::new(),
    };
    store
        .import_external(&[row("broken", Some("missing"))])
        .unwrap();
    store
        .import_external(&[
            row("cycle-a", Some("cycle-b")),
            row("cycle-b", Some("cycle-a")),
        ])
        .unwrap();
    store
        .import_external(&[row("long-a", Some("long-b")), row("long-b", None)])
        .unwrap();
    let as_of = iso_to_epoch("2026-03-01T00:00:00Z").unwrap();

    assert!(matches!(
        store.get_current_evidence_at("broken", as_of, 64).unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::BrokenChain,
            ..
        }
    ));
    assert!(matches!(
        store.get_current_evidence_at("cycle-a", as_of, 64).unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::Cycle,
            ..
        }
    ));
    assert!(matches!(
        store.get_current_evidence_at("long-a", as_of, 1).unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::TraversalLimit,
            ..
        }
    ));
}

#[test]
fn current_evidence_obeys_validity_instants_and_rejects_bad_stored_time() {
    let store = temp_store();
    let insert = |id: &str, from: &str, until: Option<&str>| {
        let mut row = history_row(id, None, "scope-a", "full body");
        row.valid_from = Some(from.to_owned());
        row.valid_until = until.map(str::to_owned);
        store.import_external(&[row]).unwrap();
    };
    insert("future", "2026-04-01T00:00:00Z", None);
    insert(
        "bounded",
        "2026-01-01T00:00:00Z",
        Some("2026-04-01T00:00:00Z"),
    );
    insert("invalid", "not-a-time", None);
    insert(
        "inverted",
        "2026-05-01T00:00:00Z",
        Some("2026-04-01T00:00:00Z"),
    );
    let before = iso_to_epoch("2026-03-01T00:00:00Z").unwrap();
    let boundary = iso_to_epoch("2026-04-01T00:00:00Z").unwrap();

    assert!(matches!(
        store.get_current_evidence_at("future", before, 64).unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::NotYetValid,
            ..
        }
    ));
    assert!(matches!(
        store
            .get_current_evidence_at("bounded", before, 64)
            .unwrap(),
        CurrentRecordResolution::Ok { .. }
    ));
    assert!(matches!(
        store
            .get_current_evidence_at("bounded", boundary, 64)
            .unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::ExpiredWithoutSuccessor,
            ..
        }
    ));
    assert!(matches!(
        store
            .get_current_evidence_at("invalid", before, 64)
            .unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::InvalidTemporalData,
            ..
        }
    ));
    assert!(matches!(
        store
            .get_current_evidence_at("inverted", before, 64)
            .unwrap(),
        CurrentRecordResolution::Error {
            code: CurrentRecordErrorCode::InvalidTemporalData,
            ..
        }
    ));
}

#[test]
fn scoped_current_hides_foreign_and_absent_nodes_without_mutating_state() {
    let store = temp_store();
    store
        .import_external(&[
            history_row("root", Some("middle"), "scope-a", "root body"),
            history_row("middle", Some("foreign"), "scope-a", "middle body"),
            history_row(
                "foreign",
                None,
                "scope-b",
                "foreign body sentinel 2099-01-01T00:00:00Z",
            ),
        ])
        .unwrap();
    store
        .link_git("foreign", "foreign-commit", "Foreign evidence sentinel")
        .unwrap();
    store
        .conn
        .execute_batch("DROP TRIGGER decisions_identity_update_guard;")
        .unwrap();
    store
        .conn
        .execute(
            "UPDATE decisions
                 SET content=CAST(zeroblob(8388608) AS TEXT), importance=X'FF',
                     superseded_by=X'FF', valid_from=X'FF', valid_until=42
                 WHERE id='foreign'",
            [],
        )
        .unwrap();
    let as_of = iso_to_epoch("2026-03-01T00:00:00Z").unwrap();
    let changes_before_foreign = store.conn.total_changes();
    let foreign = store
        .get_current_evidence_in_scope_at("root", "scope-a", as_of, 64)
        .unwrap();
    assert_eq!(store.conn.total_changes(), changes_before_foreign);

    store
        .conn
        .execute(
            "UPDATE decisions SET superseded_by='absent' WHERE id='middle'",
            [],
        )
        .unwrap();
    let changes_before_absent = store.conn.total_changes();
    let absent = store
        .get_current_evidence_in_scope_at("root", "scope-a", as_of + 60, 64)
        .unwrap();
    assert_eq!(store.conn.total_changes(), changes_before_absent);

    let normalize = |resolution: CurrentRecordResolution| {
        let mut value = serde_json::to_value(resolution).unwrap();
        value["as_of"] = serde_json::Value::String("normalized".to_owned());
        value
    };
    let foreign = normalize(foreign);
    let absent = normalize(absent);
    assert_eq!(foreign, absent);
    assert_eq!(foreign["contract"], CURRENT_RATIONALE_CONTRACT);
    assert_eq!(foreign["code"], "broken_chain");
    assert_eq!(
        foreign["message"],
        "supersession chain is unavailable in the requested scope"
    );
    let wire = serde_json::to_string(&foreign).unwrap();
    for secret in [
        "foreign",
        "2099-01-01T00:00:00Z",
        "foreign body sentinel",
        "foreign-commit",
        "Foreign evidence sentinel",
    ] {
        assert!(!wire.contains(secret), "scoped error leaked {secret}");
    }
}

#[test]
fn scoped_current_makes_wrong_scope_root_indistinguishable_from_absence() {
    let wrong_scope_store = temp_store();
    wrong_scope_store
        .import_external(&[history_row("same-id", None, "scope-b", "foreign root body")])
        .unwrap();
    wrong_scope_store
        .conn
        .execute_batch("DROP TRIGGER decisions_identity_update_guard;")
        .unwrap();
    wrong_scope_store
        .conn
        .execute(
            "UPDATE decisions
                 SET content=CAST(zeroblob(8388608) AS TEXT), importance=X'FF',
                     superseded_by=X'FF', valid_from=X'FF', valid_until=42
                 WHERE id='same-id'",
            [],
        )
        .unwrap();
    let absent_store = temp_store();
    let as_of = iso_to_epoch("2026-03-01T00:00:00Z").unwrap();

    let changes_before_wrong_scope = wrong_scope_store.conn.total_changes();
    let wrong_scope = wrong_scope_store
        .get_current_evidence_in_scope_at("same-id", "scope-a", as_of, 64)
        .unwrap();
    assert_eq!(
        wrong_scope_store.conn.total_changes(),
        changes_before_wrong_scope
    );
    let changes_before_absent = absent_store.conn.total_changes();
    let absent = absent_store
        .get_current_evidence_in_scope_at("same-id", "scope-a", as_of, 64)
        .unwrap();
    assert_eq!(absent_store.conn.total_changes(), changes_before_absent);
    let wrong_scope = serde_json::to_value(wrong_scope).unwrap();
    assert_eq!(wrong_scope["contract"], CURRENT_RATIONALE_CONTRACT);
    assert_eq!(wrong_scope, serde_json::to_value(absent).unwrap());
}

#[test]
fn current_evidence_uses_one_snapshot_then_observes_the_next_complete_snapshot() {
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!(
            "open-why-current-snapshot-{}-{n}",
            std::process::id()
        ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("current.db");
    let store = Store::open_with_embedder_and_store_instance_id(
        &path,
        None,
        &format!("provider:current:{n}"),
    )
    .unwrap();
    store
        .conn
        .execute_batch("PRAGMA journal_mode=WAL;")
        .unwrap();
    store
        .import_external(&[
            history_row("snapshot-root", Some("snapshot-old"), "scope-a", "root"),
            history_row("snapshot-old", None, "scope-a", "old current body"),
            history_row("snapshot-new", None, "scope-a", "pending new body"),
        ])
        .unwrap();
    store
        .link_git("snapshot-old", "old-commit", "Old evidence")
        .unwrap();
    let writer = Connection::open(&path).unwrap();
    writer.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    let as_of = iso_to_epoch("2026-03-01T00:00:00Z").unwrap();

    let first = store
        .get_current_evidence_at_with_scope_and_hook(
            "snapshot-root",
            Some("scope-a"),
            as_of,
            64,
            CurrentEvidenceReadOptions::Sealed {
                git_ref_limit: None,
            },
            || {
                writer.execute_batch(
                    "BEGIN IMMEDIATE;
                         UPDATE decisions SET superseded_by='snapshot-new'
                         WHERE id='snapshot-root';
                         INSERT INTO decision_git_refs
                         (decision_id,commit_hash,commit_subject)
                         VALUES ('snapshot-new','new-commit','New evidence');
                         COMMIT;",
                )?;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(
        first
            .identity
            .as_ref()
            .map(|identity| identity.record_id.as_str()),
        Some("snapshot-old")
    );
    let CurrentRecordResolution::Ok {
        current_id,
        record,
        git_refs,
        supersession_chain,
        ..
    } = first.resolution
    else {
        panic!("expected old coherent snapshot");
    };
    assert_eq!(current_id, "snapshot-old");
    assert_eq!(record.content, "old current body");
    assert_eq!(supersession_chain, ["snapshot-root", "snapshot-old"]);
    assert!(git_refs.iter().any(|item| item.commit_hash == "old-commit"));
    assert!(!git_refs.iter().any(|item| item.commit_hash == "new-commit"));

    let second = store
        .get_current_evidence_at_with_scope_and_hook(
            "snapshot-root",
            Some("scope-a"),
            as_of,
            64,
            CurrentEvidenceReadOptions::Sealed {
                git_ref_limit: None,
            },
            || Ok(()),
        )
        .unwrap();
    assert_eq!(
        second
            .identity
            .as_ref()
            .map(|identity| identity.record_id.as_str()),
        Some("snapshot-new")
    );
    let CurrentRecordResolution::Ok {
        current_id,
        record,
        git_refs,
        supersession_chain,
        ..
    } = second.resolution
    else {
        panic!("expected new coherent snapshot");
    };
    assert_eq!(current_id, "snapshot-new");
    assert_eq!(record.content, "pending new body");
    assert_eq!(supersession_chain, ["snapshot-root", "snapshot-new"]);
    assert!(git_refs.iter().any(|item| item.commit_hash == "new-commit"));
    assert!(!git_refs.iter().any(|item| item.commit_hash == "old-commit"));

    drop(writer);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
