use tomakast_core::store::Store;
use tomakast_core::{HistoryEntry, ItemId, LocalNow, UsageRecord};

fn record(query: &str, unix: i64) -> UsageRecord {
    UsageRecord::new(
        ItemId::new("apps", "firefox"),
        query,
        LocalNow::from_unix_with_offset(unix, 3 * 3600),
    )
}

#[test]
fn load_usage_filters_by_since() {
    let store = Store::open_in_memory().unwrap();
    let old = record("a", 100);
    let new = record("b", 200);
    store.record_usage(&new).unwrap();
    store.record_usage(&old).unwrap();
    assert_eq!(store.load_usage(150).unwrap(), vec![new]);
    let all = store.load_usage(0).unwrap();
    assert_eq!(
        all.iter().map(|r| r.at.unix).collect::<Vec<_>>(),
        [100, 200]
    );
}

/// Usage and the query history, with their times and ids, are read back from the file.
#[test]
fn file_store_persists_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tomakast.db");
    let r = record("x", 500);
    let query = {
        let store = Store::open(&path).unwrap();
        store.record_usage(&r).unwrap();
        store.upsert_query(&id(), "aa", 5).unwrap()
    };
    let store = Store::open(&path).unwrap();
    assert_eq!(store.load_usage(0).unwrap(), vec![r]);
    assert_eq!(
        store.load_query_history(1000).unwrap(),
        vec![HistoryEntry {
            id: query.clone(),
            query: "aa".to_owned(),
            at_unix: 5
        }]
    );
    // The query used again, under a new id, keeps the one it has.
    assert_eq!(store.upsert_query(&id(), "aa", 6).unwrap(), query);
}

#[test]
fn load_usage_skips_rows_with_a_malformed_item_id() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tomakast.db");
    let store = Store::open(&path).unwrap();
    let before = record("a", 100);
    let after = record("b", 300);
    store.record_usage(&before).unwrap();
    store.record_usage(&after).unwrap();
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute(
        "INSERT INTO usage(id, item_id, query, at_unix, local_day, local_minute, modified_at)
         VALUES ('bad', 'no-slash', 'q', 200, 0, 0, 200)",
        [],
    )
    .unwrap();
    assert_eq!(store.load_usage(0).unwrap(), vec![before, after]);
}

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Pruning keeps the newest rows; pruning and clearing return how many rows went.
#[test]
fn prune_keeps_the_newest() {
    let store = Store::open_in_memory().unwrap();
    for i in 0..5 {
        store.upsert_query(&id(), &format!("q{i}"), i).unwrap();
    }
    assert_eq!(store.prune_query_history(2).unwrap(), 3);
    let rows = store.load_query_history(1000).unwrap();
    let queries: Vec<_> = rows.iter().map(|e| e.query.as_str()).collect();
    assert_eq!(queries, ["q4", "q3"]);
    assert_eq!(store.clear_query_history().unwrap(), 2);
}
