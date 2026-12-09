//! Verifies store-wide search uses the same scope, facet, and validity semantics as exact search.

use super::support::*;

#[test]
fn store_search_preserves_the_ranking_and_history_of_an_explicit_union() {
    let store = temp_store();
    let capture = |scope, title, kind, prior| {
        let mut entry = decision(title, "Rehearsal planning", 0.6, None);
        entry.kind = kind;
        store.capture(&entry, scope, prior).unwrap()
    };
    let retired = capture("Hall A", "Rehearsal in west room", "decision".into(), None);
    let active = capture(
        "Hall A",
        "Rehearsal in east room",
        "decision".into(),
        Some(retired.as_str()),
    );
    let separate = capture("Hall B", "Saturday rehearsal", "decision".into(), None);
    let fact = capture("Hall B", "Rehearsal capacity", "fact".into(), None);
    let kinds = ["decision".into()];

    for history in [false, true] {
        let explicit = store
            .search_records_with("rehearsal", &["Hall A", "Hall B"], &kinds, 10, history)
            .unwrap();
        let entire = store
            .search_store_records("rehearsal", &kinds, 10, history)
            .unwrap();
        let ids: Vec<_> = entire.into_iter().map(|record| record.id).collect();
        assert_eq!(
            ids,
            explicit
                .into_iter()
                .map(|record| record.id)
                .collect::<Vec<_>>()
        );
        assert!(ids.contains(&active) && ids.contains(&separate));
        assert_eq!(ids.contains(&retired), history);
        assert!(!ids.contains(&fact));
    }
    assert!(store
        .search_records("rehearsal", &[], &[], 10)
        .unwrap()
        .is_empty());
    assert!(store
        .search_store_records("rehearsal", &[], 0, false)
        .unwrap()
        .is_empty());
}
