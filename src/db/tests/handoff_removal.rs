use super::super::*;
use super::support::*;

#[test]
fn removal_forgets_all_versions_but_preserves_other_records_and_rejects_replay() {
    let store = temp_store();
    let mut oldest = decision("Original handoff", "distinct removable phrase", 0.5, None);
    oldest.kind = "handoff".to_owned();
    let mut replacement = decision("Replacement handoff", "revised removable phrase", 0.5, None);
    replacement.kind = oldest.kind.clone();
    let original_id = store.capture(&oldest, "task", None).unwrap();
    let head = store
        .capture(&replacement, "task", Some(&original_id))
        .unwrap();
    let other = store.capture(&replacement, "different task", None).unwrap();
    let separate = store.capture(&oldest, "task two", None).unwrap();
    let rationale = store
        .capture(
            &decision("Decision", "independent rationale", 0.5, None),
            "task",
            None,
        )
        .unwrap();
    store
        .link_git(&original_id, "commit-example", "Synthetic commit")
        .unwrap();
    store.feedback(&head, true).unwrap();
    assert!(store
        .conn
        .execute("DELETE FROM decisions WHERE id=?1", [&head])
        .is_err());
    assert_eq!(
        store.remove_current_handoff("task", &original_id).unwrap(),
        None
    );
    assert_eq!(
        store
            .remove_current_handoff("different task", &head)
            .unwrap(),
        None
    );
    assert_eq!(
        store.remove_current_handoff("task", &rationale).unwrap(),
        None
    );

    assert_eq!(
        store.remove_current_handoff("task", &head).unwrap(),
        Some(2)
    );
    assert_eq!(
        store.remove_current_handoff("task", &head).unwrap(),
        Some(0)
    );
    assert_eq!(
        store
            .remove_current_handoff("different task", &head)
            .unwrap(),
        None
    );
    for removed in [&original_id, &head] {
        assert!(store.get_record_any(removed, true).unwrap().is_none());
        assert!(matches!(
            store
                .get_rationale_history(removed, "task", None, 1)
                .unwrap(),
            RationaleHistoryResolution::Error { .. }
        ));
        assert!(store.linked_commits(removed).unwrap().is_empty());
        assert!(!store
            .conn
            .prepare("SELECT 1 FROM feedback_log WHERE memory_id=?1")
            .unwrap()
            .exists([removed])
            .unwrap());
    }
    assert!(store
        .search_records("removable phrase", &["task"], &[], 10)
        .unwrap()
        .iter()
        .all(|record| record.id != original_id && record.id != head));
    assert!(store
        .capture(&replacement, "task", None)
        .unwrap_err()
        .is::<crate::HandoffRemoved>());
    assert!(store.was_handoff_removed("task", &head).unwrap());
    assert!(!store.was_handoff_removed("different task", &head).unwrap());
    assert!(store
        .link_git(&head, "commit-late", "Late synthetic commit")
        .is_err());
    assert!(store
        .conn
        .execute("DELETE FROM forgotten_handoffs WHERE id=?1", [&head])
        .is_err());
    for retained in [other, separate, rationale] {
        assert!(store.get_record(&retained).unwrap().is_some());
    }
    store.verify_integrity().unwrap();
}

#[test]
fn removal_refuses_to_modify_a_mixed_kind_chain() {
    let store = temp_store();
    let ancestor = store
        .capture(
            &decision("Decision", "the earlier rationale", 0.5, None),
            "task",
            None,
        )
        .unwrap();
    let mut handoff = decision("Handoff", "the latest context", 0.5, None);
    handoff.kind = "handoff".to_owned();
    let head = store.capture(&handoff, "task", Some(&ancestor)).unwrap();

    assert!(store.remove_current_handoff("task", &head).is_err());
    assert!(store.get_record_any(&ancestor, true).unwrap().is_some());
    assert!(store.get_record(&head).unwrap().is_some());
    assert!(!store
        .conn
        .prepare("SELECT 1 FROM forgotten_handoffs")
        .unwrap()
        .exists([])
        .unwrap());
}

#[test]
fn a_sealed_v1_store_remains_readable_and_upgrades_without_changing_record_identity() {
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let directory = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("open-why-handoff-v1-{}-{n}", std::process::id()));
    std::fs::create_dir(&directory).unwrap();
    let path = directory.join("store.sqlite3");
    let writer = Store::open_with_store_instance_id(&path, "test:handoff-upgrade").unwrap();
    let mut record = decision("Handoff", "Persist this rationale", 0.5, None);
    record.kind = "handoff".to_owned();
    let id = writer.capture(&record, "task", None).unwrap();
    let identity = evidence_identity(&writer, &id, "task");
    // Restore exactly the sealed v1 schema around a compatible synthetic record.
    writer
        .conn
        .execute_batch(
            "DROP TRIGGER forgotten_handoff_replay_guard;
         DROP TRIGGER forgotten_handoff_git_link_guard;
         DROP TRIGGER decisions_identity_delete_guard;
         DROP TABLE forgotten_handoffs;
         DROP INDEX idx_decisions_superseded_by;
         DELETE FROM open_why_migrations WHERE sequence=7;",
        )
        .unwrap();
    writer.conn.execute_batch(IDENTITY_TRIGGERS_V1_SQL).unwrap();
    writer.conn.execute(
        "UPDATE open_why_metadata SET schema_version=1,schema_sha256=?1,migration_plan_digest=?2",
        params![expected_schema_sha256(1).unwrap(), migration_plan_digest(1)],
    ).unwrap();
    writer.conn.pragma_update(None, "user_version", 1).unwrap();
    drop(writer);

    assert!(matches!(
        inspect_store(&path).unwrap(),
        StoreCompatibility::MigrationRequired { from: 1, to: 2, .. }
    ));
    let old = Store::open_existing_read_only(&path, Some("test:handoff-upgrade")).unwrap();
    assert_eq!(old.verify_integrity().unwrap().schema_version, 1);
    assert!(!old.was_handoff_removed("task", &id).unwrap());
    assert_eq!(
        evidence_identity(&old, &id, "task").record_digest,
        identity.record_digest
    );
    let exported = directory.join("legacy-backup.sqlite3");
    old.backup_to(&exported).unwrap();
    let archive = Store::open_existing_read_only(&exported, Some("test:handoff-upgrade")).unwrap();
    assert_eq!(archive.verify_integrity().unwrap().schema_version, 1);
    drop(archive);
    drop(old);
    assert!(Store::open_with_store_instance_id(&path, "test:different-owner").is_err());
    assert!(matches!(
        inspect_store(&path).unwrap(),
        StoreCompatibility::MigrationRequired { from: 1, .. }
    ));

    let upgraded = Store::open(&path).unwrap();
    let migrated = upgraded.verify_integrity().unwrap();
    assert_eq!(migrated.schema_version, 2);
    assert_eq!(migrated.store_instance_id, "test:handoff-upgrade");
    assert_eq!(
        evidence_identity(&upgraded, &id, "task").record_digest,
        identity.record_digest
    );
    assert_eq!(
        upgraded.remove_current_handoff("task", &id).unwrap(),
        Some(1)
    );
    let post_removal_export = directory.join("v2-backup.sqlite3");
    upgraded.backup_to(&post_removal_export).unwrap();
    drop(upgraded);
    let reopened = Store::open(&path).unwrap();
    assert_eq!(
        reopened.remove_current_handoff("task", &id).unwrap(),
        Some(0)
    );
    assert!(reopened.capture(&record, "task", None).is_err());
    drop(reopened);
    let archive = Store::open_existing_read_only(&post_removal_export, None).unwrap();
    assert_eq!(archive.verify_integrity().unwrap().schema_version, 2);
    assert!(archive.get_record_any(&id, true).unwrap().is_none());
    drop(archive);
    std::fs::remove_dir_all(directory).unwrap();
}
