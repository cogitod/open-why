use super::*;
use open_why::{
    ExistingSupersessionError, ExistingSupersessionErrorCode, ExistingSupersessionOutcome,
};

fn decision(title: &str) -> Decision {
    Decision {
        subject: title.to_owned(),
        body: format!("{title} body"),
        kind: "handoff".to_owned(),
        importance: 0.5,
        source: "integration-test".to_owned(),
        author: "tester".to_owned(),
        ..Decision::default()
    }
}

fn open(label: &str) -> (PathBuf, Store) {
    let dir = temp_dir(label);
    let store = Store::open_with_store_instance_id(&dir.join("store.db"), label).unwrap();
    (dir, store)
}

fn refusal(
    store: &Store,
    scope: &str,
    predecessor: &str,
    successor: &str,
) -> ExistingSupersessionErrorCode {
    let error = store
        .supersede_with_existing(scope, predecessor, successor)
        .unwrap_err();
    error
        .downcast_ref::<ExistingSupersessionError>()
        .unwrap_or_else(|| panic!("expected a typed refusal, got {error:#}"))
        .code
}

fn is_current(store: &Store, id: &str) -> bool {
    let record = store.get_record_any(id, true).unwrap().unwrap();
    record.superseded_by.is_none() && record.valid_until.is_none()
}

#[test]
fn existing_successor_retires_the_predecessor_once() {
    let (dir, store) = open("existing-supersession");
    let older = store
        .capture(&decision("Older handoff"), "repo-a", None)
        .unwrap();
    let newer = store
        .capture(&decision("Newer handoff"), "repo-a", None)
        .unwrap();
    let before = identity(&store, &older, "repo-a");

    let applied = store
        .supersede_with_existing("repo-a", &older, &newer)
        .unwrap();
    let ExistingSupersessionOutcome::Superseded { valid_until } = applied else {
        panic!("expected a new supersession, got {applied:?}");
    };
    let replay = store
        .supersede_with_existing("repo-a", &older, &newer)
        .unwrap();
    assert_eq!(
        replay,
        ExistingSupersessionOutcome::AlreadySuperseded {
            valid_until: Some(valid_until.clone())
        }
    );

    let retired = store.get_record_any(&older, true).unwrap().unwrap();
    assert_eq!(retired.superseded_by.as_deref(), Some(newer.as_str()));
    assert_eq!(retired.valid_until.as_deref(), Some(valid_until.as_str()));
    assert_eq!(
        identity(&store, &older, "repo-a").record_digest,
        before.record_digest
    );
    assert!(is_current(&store, &newer));
    match store.get_current_evidence(&older) {
        Ok(open_why::CurrentRecordResolution::Ok { record, .. }) => assert_eq!(record.id, newer),
        other => panic!("expected the successor to be current, got {other:?}"),
    }
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn existing_supersession_refuses_unsafe_requests_without_writing() {
    use ExistingSupersessionErrorCode as Code;
    let (dir, store) = open("existing-supersession-refusals");
    let first = store.capture(&decision("First"), "repo-a", None).unwrap();
    let second = store
        .capture(&decision("Second"), "repo-a", Some(&first))
        .unwrap();
    let spare = store.capture(&decision("Spare"), "repo-a", None).unwrap();
    let elsewhere = store
        .capture(&decision("Elsewhere"), "repo-b", None)
        .unwrap();
    let future = store
        .capture_external(
            &decision("Future"),
            "repo-a",
            "future-record",
            Some("2999-01-01T00:00:00Z"),
            None,
            None,
        )
        .unwrap();

    assert_eq!(refusal(&store, "", &spare, &second), Code::InvalidRequest);
    assert_eq!(refusal(&store, "repo-a", &spare, &spare), Code::SameRecord);
    assert_eq!(
        refusal(&store, "repo-a", "missing", &second),
        Code::PredecessorNotFound
    );
    assert_eq!(
        refusal(&store, "repo-a", &spare, "missing"),
        Code::SuccessorNotFound
    );
    assert_eq!(
        refusal(&store, "repo-a", &spare, &elsewhere),
        Code::CrossScope
    );
    assert_eq!(
        refusal(&store, "repo-b", &spare, &elsewhere),
        Code::CrossScope
    );
    assert_eq!(
        refusal(&store, "repo-a", &spare, &first),
        Code::SuccessorNotCurrent
    );
    assert_eq!(
        refusal(&store, "repo-a", &spare, &future),
        Code::SuccessorNotCurrent
    );
    assert_eq!(refusal(&store, "repo-a", &second, &first), Code::Cycle);
    assert_eq!(
        refusal(&store, "repo-a", &first, &spare),
        Code::PredecessorNotCurrent
    );

    assert!(is_current(&store, &spare));
    assert!(is_current(&store, &second));
    assert!(is_current(&store, &elsewhere));
    let first_record = store.get_record_any(&first, true).unwrap().unwrap();
    assert_eq!(first_record.superseded_by.as_deref(), Some(second.as_str()));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
