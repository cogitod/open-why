use super::support::*;

#[test]
fn project_pages_keep_exact_spellings_and_exclude_removed_records() {
    let store = temp_store();
    let mut record = decision("One decision", "Choose a meeting place.", 0.5, None);
    for scope in ["Cafe\u{301}", "Café", "home"] {
        store.capture(&record, scope, None).unwrap();
    }
    record.subject = "Another decision".into();
    store.capture(&record, "home", None).unwrap();
    record.kind = "handoff".into();
    let removed = store.capture(&record, "removed", None).unwrap();
    store.remove_current_handoff("removed", &removed).unwrap();

    let first = store.record_scopes_after(None, 2).unwrap();
    assert_eq!(first, ["Cafe\u{301}", "Café"]);
    let rest = store
        .record_scopes_after(first.last().map(String::as_str), 2)
        .unwrap();
    assert_eq!(rest, ["home"]);
    assert!(store
        .record_scopes_after(Some("home"), 2)
        .unwrap()
        .is_empty());
}
