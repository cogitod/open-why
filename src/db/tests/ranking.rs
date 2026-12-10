use super::super::ranking::{
    recency_decay, recency_weight_for, RECENCY_BOOST, RECENCY_DECAY_FLOOR, RECENCY_SUPPRESS,
};
use super::super::*;
use super::support::*;

#[test]
fn cosine_is_bounded_and_symmetric() {
    assert_eq!(cosine(&[1.0, 0.0], &[1.0, 0.0]), 1.0);
    assert_eq!(cosine(&[1.0, 0.0], &[0.0, 1.0]), 0.0);
    assert_eq!(cosine(&[1.0, 0.0], &[]), 0.0);
}

#[test]
fn lexical_first_without_query_embedding() {
    let rows = vec![
        decision("sqlite local record", "single file", 0.5, None),
        decision("postgres", "row level security", 0.5, None),
    ];
    // FTS5 lexical arm: only row 0 matches "sqlite".
    let ranked = rank("sqlite", None, rows, vec![0], 1700000000, 10);
    assert_eq!(ranked[0].subject, "sqlite local record");
}

#[test]
fn recorded_dates_narrow_lexical_queries_before_the_candidate_limit() {
    let store = temp_store();
    let mut march = history_row("march-one", None, "archive", "parser fallback");
    march.date = "2026-03-01".to_string();
    let mut later: Vec<_> = (0..20)
        .map(|index| {
            let mut record = history_row(
                &format!("later-{index}"),
                None,
                "archive",
                "parser fallback",
            );
            record.title = format!("Parser fallback parser fallback {index}");
            record.date = "2026-04-01T00:00:00Z".into();
            record
        })
        .collect();
    later.push(march);
    store.import_external(&later).unwrap();
    let hits = store
        .search_records_in_date_range(
            "parser fallback",
            &["archive"],
            &[],
            1,
            false,
            ("2026-03-01", "2026-04-01"),
        )
        .unwrap();
    assert_eq!(
        hits.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["march-one"]
    );
}

#[test]
fn recorded_dates_narrow_semantic_candidates_without_lexical_overlap() {
    struct AnimalEmbedder;
    impl Embedder for AnimalEmbedder {
        fn embed(&self, _: &str) -> Result<Vec<f32>> {
            Ok(vec![1.0, 0.0])
        }
    }

    let mut store = temp_store();
    store.embedder = Some(Box::new(AnimalEmbedder));
    let mut older = history_row("feline", None, "archive", "a domesticated animal");
    older.title = "feline".into();
    older.date = "2026-03-04".into();
    let mut newer = history_row("lion", None, "archive", "a wild animal");
    newer.title = "lion".into();
    newer.date = "2026-04-15".into();
    store.import_external(&[older, newer]).unwrap();
    let hits = store
        .search_records_in_date_range(
            "cat",
            &["archive"],
            &[],
            5,
            false,
            ("2026-03-01", "2026-04-01"),
        )
        .unwrap();
    assert_eq!(
        hits.iter().map(|row| row.id.as_str()).collect::<Vec<_>>(),
        ["feline"]
    );
}

#[test]
fn recorded_date_browsing_keeps_scope_current_history_and_utc_boundaries() {
    let store = temp_store();
    let mut original = history_row("original", Some("newest"), "archive", "archived");
    original.date = "2026-03-01".into();
    original.valid_until = Some("2026-03-31T23:30:00Z".into());
    let mut newest = history_row("newest", None, "archive", "works now");
    newest.date = "2026-04-01T00:30:00+01:00".into();
    newest.valid_from = original.valid_until.clone();
    let mut next_month = history_row("next-month", None, "archive", "too recent");
    next_month.date = "2026-04-01T00:00:00Z".into();
    let mut foreign = history_row("foreign", None, "other", "outside scope");
    foreign.date = newest.date.clone();
    store
        .import_external(&[original, newest, next_month, foreign])
        .unwrap();
    let march = ("2026-03-01", "2026-04-01");
    let ids = |include_older| {
        store
            .search_records_in_date_range("", &["archive"], &[], 5, include_older, march)
            .unwrap()
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(false), ["newest"]);
    assert_eq!(ids(true), ["newest", "original"]);
    assert!(store
        .search_records_in_date_range("", &[], &[], 5, true, march)
        .unwrap()
        .is_empty());
    for impossible in [
        (march.1, march.0),
        ("2026-02-30", march.1),
        ("2026-3-1", march.1),
    ] {
        assert!(store
            .search_records_in_date_range("", &["archive"], &[], 5, true, impossible)
            .is_err());
    }
}

#[test]
fn semantic_similarity_surfaces_a_row_with_no_lexical_overlap() {
    // "feline" shares no token with "cat", but its embedding matches. Semantic
    // similarity must rank it first and must not require a lexical hit.
    let rows = vec![
        decision(
            "feline",
            "a small domesticated animal",
            0.5,
            Some(vec![1.0, 0.0]),
        ),
        decision("dog", "a loyal companion", 0.5, Some(vec![0.0, 1.0])),
    ];
    let q = FakeEmbedder.embed("cat").unwrap();
    // No lexical overlap: the FTS5 arm returns nothing, the semantic arm must carry.
    let ranked = rank("cat", Some(&q), rows, Vec::new(), 1700000000, 10);
    assert_eq!(ranked[0].subject, "feline");
}

#[test]
fn missing_embedding_falls_back_to_lexical_proxy() {
    // A row with no embedding still ranks via the lexical (FTS5) arm and is not dropped.
    let rows = vec![decision("postgres", "row level security", 0.5, None)];
    let ranked = rank("postgres", Some(&[1.0, 0.0]), rows, vec![0], 1700000000, 10);
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].subject, "postgres");
}

#[test]
fn recency_decay_floors_at_0_3() {
    // Age must never bury a correct answer at zero; the decay asymptotes at 0.3.
    assert!((recency_decay(0.0, 7.0) - 1.0).abs() < 1e-9);
    assert!((recency_decay(1_000.0, 7.0) - RECENCY_DECAY_FLOOR).abs() < 1e-9);
    // Non-positive half-life returns the floor rather than dividing by zero.
    assert_eq!(recency_decay(10.0, 0.0), RECENCY_DECAY_FLOOR);
}

#[test]
fn recency_decay_uses_spaced_repetition_stability() {
    // A frequently-accessed memory decays slower than its raw age would suggest:
    // stability = half-life × (1 + ln(1 + access_count)).
    let age = 20.0;
    let flat = recency_decay(age, 7.0); // access_count = 0
    let stability = 7.0 * (1.0 + (1.0 + 100.0f64).ln());
    let spaced = recency_decay(age, stability);
    assert!(spaced > flat, "spaced={spaced} should exceed flat={flat}");
}

#[test]
fn query_conditional_recency_weights() {
    assert!((recency_weight_for("the latest lane policy") - RECENCY_BOOST).abs() < 1e-9);
    assert!((recency_weight_for("how it used to work") - RECENCY_SUPPRESS).abs() < 1e-9);
    assert!((recency_weight_for("worktree corruption") - 1.0).abs() < 1e-9);
}

#[test]
fn fts5_lexical_narrow_then_broad_prefers_all_terms() {
    // FTS5 lexical arm: for a two-term query, the all-terms (AND) arm wins when it yields
    // >= min(limit, 5) rows, so the partial-match row is excluded from the lexical arm.
    let store = temp_store();
    for i in 0..5 {
        store
            .capture(
                &decision(&format!("sqlite postgres {i}"), "both", 0.5, None),
                "global",
                None,
            )
            .unwrap();
    }
    store
        .capture(
            &decision("sqlite sqlite sqlite sqlite", "no second token", 0.5, None),
            "global",
            None,
        )
        .unwrap();
    let hits = store
        .search("sqlite postgres", &["global"], &[], 10)
        .unwrap();
    assert_eq!(hits.len(), 5);
    assert!(hits.iter().all(|h| h.subject.contains("postgres")));
}

#[test]
fn fts5_lexical_narrow_then_broad_falls_back() {
    // Only one all-terms row (< narrow floor), so the arm broadens to OR and the
    // partial-match row still surfaces.
    let store = temp_store();
    store
        .capture(
            &decision("sqlite postgres", "both", 0.5, None),
            "global",
            None,
        )
        .unwrap();
    store
        .capture(
            &decision("sqlite", "only one term", 0.5, None),
            "global",
            None,
        )
        .unwrap();
    let hits = store
        .search("sqlite postgres", &["global"], &[], 10)
        .unwrap();
    assert_eq!(hits.len(), 2);
}

#[test]
fn fts5_lexical_orders_multi_term_match_first() {
    // The row matching both query terms must outrank the row matching only one. FTS5 bm25()
    // handles idf and length normalisation natively. SQLite owns this behavior.
    let store = temp_store();
    store
        .capture(
            &decision("worktree long", &("node_modules ".repeat(300)), 0.5, None),
            "global",
            None,
        )
        .unwrap();
    store
        .capture(
            &decision("worktree corruption", "corruption", 0.5, None),
            "global",
            None,
        )
        .unwrap();
    let hits = store
        .search("worktree corruption", &["global"], &[], 10)
        .unwrap();
    assert_eq!(hits[0].subject, "worktree corruption");
}

#[test]
fn lexical_search_retains_accent_variants_and_short_unicode_topics_in_long_records() {
    let store = temp_store();
    let body =
        "Keep the Tuesday arrival and tell the organizer when both trains reach the terminal.";
    for (title, queries) in [
        ("Göteborg", &["Goteborg", "Go\u{308}teborg", "Göteborg"][..]),
        ("Café", &["Cafe", "Cafe\u{301}", "Café"][..]),
        ("東京", &["what was decided for 東京", "東京"][..]),
    ] {
        let record = store
            .capture(&decision(title, body, 0.5, None), "travel", None)
            .unwrap();
        store
            .capture(&decision(title, body, 0.5, None), "other", None)
            .unwrap();
        for query in queries {
            let hits = store.search_records(query, &["travel"], &[], 10).unwrap();
            assert_eq!(hits.len(), 1, "{query}: {hits:?}");
            assert_eq!(hits[0].id, record, "{query}");
        }
    }
    assert!(store
        .search_records("volcanic activity", &["travel"], &[], 10)
        .unwrap()
        .is_empty());
}

#[test]
fn active_search_excludes_future_and_expired_temporal_records() {
    let store = temp_store();
    let insert = |id: &str, from: &str, until: Option<&str>| {
        let mut row = history_row(id, None, "scope-a", "temporal sentinel");
        row.title = "temporal sentinel".to_owned();
        row.valid_from = Some(from.to_owned());
        row.valid_until = until.map(str::to_owned);
        store.import_external(&[row]).unwrap();
    };
    insert("current", "2000-01-01T00:00:00Z", None);
    insert("future", "2999-01-01T00:00:00Z", None);
    insert(
        "expired",
        "2000-01-01T00:00:00Z",
        Some("2001-01-01T00:00:00Z"),
    );

    let active = store
        .search_records("temporal sentinel", &["scope-a"], &[], 10)
        .unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, "current");

    let historical = store
        .search_records_with("temporal sentinel", &["scope-a"], &[], 10, true)
        .unwrap();
    assert_eq!(historical.len(), 3);
}

#[test]
fn explain_reports_components_and_drops() {
    let store = temp_store();
    for i in 0..3 {
        store
            .capture(
                &decision(&format!("sqlite postgres {i}"), "both terms", 0.5, None),
                "global",
                None,
            )
            .unwrap();
    }
    let explained = store
        .search_records_explain("sqlite postgres", &["global"], &[], 3, false)
        .unwrap();
    assert_eq!(explained.len(), 3);
    assert!(explained.iter().all(|(_, e)| e.lexical_rank.is_some()));
    assert!(explained.iter().all(|(_, e)| e.semantic_rank.is_none()));
    assert!(explained.iter().all(|(_, e)| e.rrf_score > 0.0));
    let (results, drops) = store
        .search_records_drops("sqlite postgres", &["global"], &[], 1, false, 5)
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(drops.len(), 2);
}

#[test]
fn lexical_search_reads_only_scoped_fts_candidates() {
    let store = temp_store();
    let target = store
        .capture(
            &decision("ceramics reservation", "Keep Thursday at six.", 0.5, None),
            "local",
            None,
        )
        .unwrap();
    let distractor = store
        .capture(
            &decision("volunteer orientation", "Use the north door.", 0.5, None),
            "local",
            None,
        )
        .unwrap();
    store
        .capture(
            &decision("ceramics reservation", "Move to Saturday.", 0.5, None),
            "neighbor",
            None,
        )
        .unwrap();

    // A malformed rank-only field is irrelevant to a query that does not match this row.
    store
        .conn
        .execute(
            "UPDATE decisions SET updated_at=X'FE' WHERE id=?1",
            params![distractor],
        )
        .unwrap();
    let hits = store
        .search_records_explain("ceramics reservation", &["local"], &[], 5, false)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].0.id, target);
    assert_eq!(hits[0].1.lexical_rank, Some(0));
    assert_eq!(hits[0].1.semantic_rank, None);
    assert_eq!(
        store
            .search("ceramics reservation", &["local"], &[], 5)
            .unwrap()[0]
            .body,
        "Keep Thursday at six."
    );
    assert!(store
        .search_records("hexafluoride", &["local"], &[], 5)
        .unwrap()
        .is_empty());
}

#[test]
fn exact_multilingual_terms_reach_scoped_lexical_ranking() {
    let store = temp_store();
    for title in ["Đà Nẵng", "Göteborg", "東京駅", "فارسی"] {
        let expected = store
            .capture(
                &decision(
                    title,
                    "Use the north entrance and bring the two signed forms to the organizer.",
                    0.5,
                    None,
                ),
                "planning",
                None,
            )
            .unwrap();
        store
            .capture(
                &decision(
                    title,
                    "Use the south entrance and ask the attendant about accessible parking.",
                    0.5,
                    None,
                ),
                "neighbor",
                None,
            )
            .unwrap();

        let results = store.search_records(title, &["planning"], &[], 5).unwrap();
        assert_eq!(results.len(), 1, "{title}");
        assert_eq!(results[0].id, expected, "{title}");
    }
}

#[test]
fn scoped_search_keeps_a_current_match_when_the_writer_replaces_it() {
    use std::sync::Barrier;

    let store = temp_store();
    store
        .conn
        .execute_batch("PRAGMA journal_mode=WAL;")
        .unwrap();
    store
        .import_external(&[
            history_row("generation-a", None, "rehearsal", "phonograph reservation"),
            history_row("generation-b", None, "rehearsal", "phonograph reservation"),
            history_row("unrelated", None, "elsewhere", "phonograph reservation"),
        ])
        .unwrap();
    let writer = Connection::open(store.conn.path().unwrap()).unwrap();
    let activate = |connection: &Connection, current: &str| {
        connection
            .execute(
                "UPDATE decisions
                SET valid_until=CASE WHEN id=?1 THEN NULL ELSE '2000-01-01' END
              WHERE id IN ('generation-a','generation-b')",
                [current],
            )
            .unwrap();
    };
    activate(&writer, "generation-a");
    let start = Barrier::new(2);
    std::thread::scope(|threads| {
        let writer_start = &start;
        threads.spawn(move || {
            writer_start.wait();
            for turn in 0..640 {
                let current = if turn % 2 == 0 {
                    "generation-b"
                } else {
                    "generation-a"
                };
                activate(&writer, current);
                std::thread::yield_now();
            }
        });
        start.wait();
        for _ in 0..240 {
            let hits = store
                .search_records("phonograph", &["rehearsal"], &[], 5)
                .unwrap();
            assert_eq!(
                hits.len(),
                1,
                "exactly one matching record is visible in every commit"
            );
            assert_eq!(hits[0].scope, "rehearsal");
            let explained = store
                .search_records_explain("phonograph", &["rehearsal"], &[], 5, false)
                .unwrap();
            assert_eq!(explained.len(), 1);
        }
    });
}

#[test]
fn lexical_candidates_and_record_loading_agree_at_a_scheduled_switch() {
    let store = temp_store();
    let boundary = "2026-02-01T00:00:00Z";
    let mut earlier = history_row("earlier", None, "rehearsal", "phonograph reservation");
    earlier.valid_until = Some(boundary.to_owned());
    let mut later = history_row("later", None, "rehearsal", "phonograph reservation");
    later.valid_from = Some(boundary.to_owned());
    store.import_external(&[earlier, later]).unwrap();

    let scopes = Some(["rehearsal"].as_slice());
    let at = iso_to_epoch(boundary).unwrap();
    for (as_of, expected) in [(at - 1, "earlier"), (at, "later")] {
        let rowids = store
            .lexical_rowids("phonograph", scopes, &[], 5, Some(as_of), None)
            .unwrap();
        assert_eq!(rowids.len(), 1);
        let candidates = serde_json::to_string(&rowids).unwrap();
        let (records, hydrated_ids) = store
            .select_records(scopes, &[], Some(as_of), Some(&candidates), None, None)
            .unwrap();
        assert_eq!(hydrated_ids, rowids);
        assert_eq!(records[0].id, expected);
    }
}
