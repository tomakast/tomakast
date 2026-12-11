use std::time::Instant;

use tomakast_core::index::Action;
use tomakast_core::{Item, ItemId, ItemKind, LocalNow, RankWeights, SearchEngine, UsageModel};

const DAY: i64 = 86_400;
const BASE_DAY: i64 = 19_000;

fn item(local: &str, title: &str) -> Item {
    Item {
        id: ItemId::new("apps", local),
        title: title.to_string(),
        subtitle: None,
        keywords: Vec::new(),
        icon: None,
        kind: ItemKind::Application,
        source: None,
        actions: vec![Action {
            id: "launch".into(),
            title: "Launch".into(),
            shortcut: None,
        }],
    }
}

fn engine(items: Vec<Item>) -> SearchEngine {
    let mut e = SearchEngine::new(UsageModel::default(), RankWeights::default());
    e.index_mut().replace_provider("apps", items);
    e
}

/// `LocalNow` at `minute` of day `BASE_DAY + day_offset`, UTC offset 0.
fn at(day_offset: i64, minute: i64) -> LocalNow {
    LocalNow::from_unix_with_offset((BASE_DAY + day_offset) * DAY + minute * 60, 0)
}

fn titles(hits: &[tomakast_core::Hit]) -> Vec<&str> {
    hits.iter().map(|h| h.item.title.as_str()).collect()
}

#[test]
fn habit_beats_slightly_better_match() {
    let mut e = engine(vec![
        item("firefox", "Firefox"),
        item("fire-alarm", "Fire Alarm"),
    ]);
    let now = at(0, 12 * 60);
    let an_hour_ago = LocalNow::from_unix_with_offset(now.unix - 3600, 0);
    let alarm = ItemId::new("apps", "fire-alarm");
    for _ in 0..5 {
        e.record_launch(&alarm, "fi", an_hour_ago);
    }
    let hits = e.search("fi", now);
    assert_eq!(hits[0].item.title, "Fire Alarm");
}

#[test]
fn empty_query_orders_by_usage_then_title() {
    let mut e = engine(vec![
        item("zed", "Zed"),
        item("alacritty", "Alacritty"),
        item("btop", "Btop"),
    ]);
    let now = at(0, 12 * 60);
    let zed = ItemId::new("apps", "zed");
    e.record_launch(&zed, "", at(-1, 12 * 60));
    e.record_launch(&zed, "", at(-2, 12 * 60));
    let hits = e.search("", now);
    assert_eq!(titles(&hits), ["Zed", "Alacritty", "Btop"]);
    assert!(hits[0].score > 0.0);
    assert_eq!(hits[1].score, 0.0);
}

#[test]
fn ties_break_by_case_insensitive_title() {
    let mut e = engine(vec![
        item("b", "beta"),
        item("a", "Alpha"),
        item("c", "Charlie"),
    ]);
    assert_eq!(
        titles(&e.search("", at(0, 0))),
        ["Alpha", "beta", "Charlie"]
    );
}

#[test]
fn time_of_day_prefers_morning_app_in_morning() {
    let mut e = engine(vec![item("a", "Morning"), item("b", "Evening")]);
    let a = ItemId::new("apps", "a");
    let b = ItemId::new("apps", "b");
    for d in 1..=10 {
        e.record_launch(&a, "", at(-d, 9 * 60));
        e.record_launch(&b, "", at(-d, 21 * 60));
    }
    let morning = e.search("", at(0, 9 * 60 + 10));
    assert_eq!(morning[0].item.title, "Morning");
    let evening = e.search("", at(0, 21 * 60 + 5));
    assert_eq!(evening[0].item.title, "Evening");
}

#[test]
fn record_launch_returns_the_stored_record() {
    let mut e = engine(vec![item("zed", "Zed")]);
    let rec = e.record_launch(&ItemId::new("apps", "zed"), "ZE", at(0, 0));
    assert_eq!(rec.query, "ze");
}

#[test]
#[ignore = "benchmark: run in release with --ignored --nocapture"]
fn search_10k_under_5ms() {
    let items: Vec<Item> = (0..10_000)
        .map(|i| {
            item(
                &format!("app-{i}"),
                &format!("Fire Application {i} Foo Bar"),
            )
        })
        .collect();
    let mut e = engine(items);
    for i in 0..1_000 {
        let id = ItemId::new("apps", &format!("app-{}", i * 7));
        e.record_launch(&id, "fi", at(-(i % 30), (i * 13) % 1440));
    }
    let now = at(0, 12 * 60);
    for q in ["f", "fi", "fir", "fire"] {
        let mut runs: Vec<_> = (0..20)
            .map(|_| {
                let t = Instant::now();
                let hits = e.search(q, now);
                let d = t.elapsed();
                assert!(!hits.is_empty());
                d
            })
            .collect();
        runs.sort();
        let median = runs[runs.len() / 2];
        println!("query {q:?}: median {median:?}");
        assert!(median.as_millis() < 5, "query {q:?} median {median:?}");
    }
}

/// Latin and Cyrillic titles and keywords for `search_across_10k_under_5ms`.
const LATIN_NAMES: &[(&str, &str, &str)] = &[
    ("Firefox Web Browser", "web", "internet"),
    ("Fire Application", "fire", "alarm"),
    ("Files", "folder", "manager"),
    ("Calculator", "math", "arithmetic"),
    ("Flatpak Updater", "software", "update"),
    ("Office Suite", "documents", "spreadsheet"),
];
const CYRILLIC_NAMES: &[(&str, &str, &str)] = &[
    ("Файлы", "папка", "менеджер"),
    ("Калькулятор", "математика", "счёт"),
    ("Параметры системы", "настройки", "система"),
    ("Почта", "письма", "сообщения"),
    ("Яндекс Музыка", "музыка", "плеер"),
];

#[test]
#[ignore = "benchmark: run in release with --ignored --nocapture"]
fn search_across_10k_under_5ms() {
    let items: Vec<Item> = (0..10_000)
        .map(|i| {
            let (title, k1, k2) = if i % 5 == 0 {
                CYRILLIC_NAMES[(i / 5) % CYRILLIC_NAMES.len()]
            } else {
                LATIN_NAMES[i % LATIN_NAMES.len()]
            };
            Item {
                keywords: vec![format!("{k1} {i}"), k2.to_string()],
                ..item(&format!("app-{i}"), &format!("{title} {i}"))
            }
        })
        .collect();
    let mut e = engine(items);
    for i in 0..1_000 {
        let id = ItemId::new("apps", &format!("app-{}", i * 7));
        e.record_launch(&id, "fi", at(-(i % 30), (i * 13) % 1440));
    }
    let now = at(0, 12 * 60);
    for word in ["firefox", "ашкуащч", "калькулятор", "fajly"] {
        let chars: Vec<char> = word.chars().collect();
        for n in 2..=chars.len() {
            let q: String = chars[..n].iter().collect();
            let mut runs: Vec<_> = (0..20)
                .map(|_| {
                    let t = Instant::now();
                    let hits = e.search(&q, now);
                    let d = t.elapsed();
                    assert!(!hits.is_empty(), "query {q:?}");
                    d
                })
                .collect();
            runs.sort();
            let median = runs[runs.len() / 2];
            println!("query {q:?}: median {median:?}");
            assert!(median.as_millis() < 5, "query {q:?} median {median:?}");
        }
    }
}

#[test]
fn hits_tell_dynamic_answers_from_index_matches() {
    let mut e = engine(vec![item("files", "Files")]);
    let answer = std::sync::Arc::new(Item {
        id: ItemId::new("calc", "answer"),
        ..item("answer", "= 42")
    });

    let hits = e.search_with("f", at(0, 0), &[answer]);

    let flags: Vec<(&str, bool)> = hits
        .iter()
        .map(|h| (h.item.title.as_str(), h.dynamic))
        .collect();
    assert_eq!(flags, [("= 42", true), ("Files", false)]);
}

#[test]
fn dynamic_ties_keep_provider_order() {
    let mut e = engine(vec![item("bravo", "Bravo")]);
    let answer = |local: &str, title: &str| {
        std::sync::Arc::new(Item {
            id: ItemId::new("calc", local),
            ..item(local, title)
        })
    };
    let dynamic = vec![answer("b", "b"), answer("a", "a"), answer("c", "c")];
    let hits = e.search_with("", at(0, 0), &dynamic);
    // Equal scores and no usage: the provider's order, not the title order.
    assert_eq!(titles(&hits), ["b", "a", "c", "Bravo"]);
}

#[test]
fn pinned_provider_leads_the_empty_query() {
    let mut e = engine(vec![item("zed", "Zed"), item("alpha", "Alpha")]);
    let pinned = |local: &str, title: &str| Item {
        id: ItemId::new("pinned", local),
        ..item(local, title)
    };
    e.index_mut().replace_provider(
        "pinned",
        vec![pinned("b", "B review"), pinned("a", "A review")],
    );
    let now = at(0, 12 * 60);
    for _ in 0..50 {
        e.record_launch(&ItemId::new("apps", "zed"), "", now);
    }
    // Not pinned yet: usage first, then by title.
    assert_eq!(
        titles(&e.search("", now)),
        ["Zed", "A review", "Alpha", "B review"]
    );

    e.pin_provider("pinned");

    let hits = e.search("", now);
    assert_eq!(titles(&hits), ["A review", "B review", "Zed", "Alpha"]);
    assert!(hits[1].score > hits[2].score && hits[2].score > 0.);
    // A typed query ranks pinned items like any other.
    assert_eq!(titles(&e.search("zed", now)), ["Zed"]);
    assert_eq!(hits[0].score, tomakast_core::PINNED_SCORE);
    let typed = e.search("review", now);
    assert_eq!(typed.len(), 2);
    assert!(typed.iter().all(|h| h.score < tomakast_core::PINNED_SCORE));
}

#[test]
fn pinned_items_keep_id_order() {
    let mut e = engine(vec![]);
    let pinned = |local: &str, title: &str| Item {
        id: ItemId::new("p", local),
        ..item(local, title)
    };
    e.index_mut()
        .replace_provider("p", vec![pinned("2", "Alpha"), pinned("1", "Zeta")]);
    e.pin_provider("p");
    assert_eq!(titles(&e.search("", at(0, 12 * 60))), ["Zeta", "Alpha"]);
}

fn path_item(kind: ItemKind, title: &str, path: &str) -> std::sync::Arc<Item> {
    std::sync::Arc::new(Item {
        id: ItemId::new("files", &format!("id-{title}")),
        title: title.to_string(),
        keywords: vec![path.to_string()],
        kind,
        ..item("x", title)
    })
}

#[test]
fn unopened_file_ranks_below_equal_app() {
    let mut e = engine(vec![item("firefox", "Firefox")]);
    let file = path_item(ItemKind::File, "fire.txt", "~/fire.txt");
    let hits = e.search_with("fire", at(0, 0), &[file]);
    assert_eq!(titles(&hits), ["Firefox", "fire.txt"]);
}

#[test]
fn habit_lifts_file_above_app() {
    let mut e = engine(vec![item("firefox", "Firefox")]);
    let file = path_item(ItemKind::File, "fire.txt", "~/fire.txt");
    for _ in 0..3 {
        e.record_launch(&file.id, "fire", at(0, 0));
    }
    let hits = e.search_with("fire", at(0, 0), &[file]);
    assert_eq!(titles(&hits)[0], "fire.txt");
}

#[test]
fn path_items_never_show_on_the_empty_query() {
    let mut e = engine(vec![item("firefox", "Firefox")]);
    let file = path_item(ItemKind::File, "fire.txt", "~/fire.txt");
    let folder = path_item(ItemKind::Folder, "fire", "~/fire");
    let hits = e.search_with("", at(0, 0), &[file, folder]);
    assert!(hits.iter().all(|h| !h.item.kind.is_path()));
}

#[test]
fn path_item_matched_through_its_own_script() {
    let mut e = engine(vec![item("firefox", "Firefox")]);
    let report = path_item(ItemKind::File, "Отчёт.pdf", "~/Отчёт.pdf");
    let hits = e.search_with("otchet", at(0, 0), &[report]);
    assert_eq!(titles(&hits), ["Отчёт.pdf"]);
}

#[test]
fn answers_still_lead() {
    let mut e = engine(vec![item("firefox", "Firefox")]);
    let file = path_item(ItemKind::File, "fire.txt", "~/fire.txt");
    let answer = std::sync::Arc::new(Item {
        id: ItemId::new("calc", "fire"),
        kind: ItemKind::Command,
        ..item("fire", "fire answer")
    });
    let hits = e.search_with("fire", at(0, 0), &[file, answer]);
    assert_eq!(hits[0].item.title, "fire answer");
    assert!(hits[0].score >= tomakast_core::DYNAMIC_MATCH_SCORE as f64);
    assert_eq!(hits.len(), 3);
}

fn search_more(query: &str) -> std::sync::Arc<Item> {
    std::sync::Arc::new(Item {
        id: ItemId::new("files", "more"),
        kind: ItemKind::Fallback,
        ..item("more", &format!("Search Files for \u{201c}{query}\u{201d}"))
    })
}

#[test]
fn fallback_leads_when_only_files_match() {
    let mut e = engine(vec![item("firefox", "Firefox")]);
    let file = path_item(ItemKind::File, "report.pdf", "~/report.pdf");
    let hits = e.search_with("report", at(0, 0), &[search_more("report"), file]);
    assert_eq!(
        titles(&hits),
        ["Search Files for \u{201c}report\u{201d}", "report.pdf"]
    );
}

#[test]
fn fallback_goes_when_anything_else_matches() {
    let mut e = engine(vec![item("reporter", "Reporter")]);
    let file = path_item(ItemKind::File, "report.pdf", "~/report.pdf");
    let hits = e.search_with("report", at(0, 0), &[search_more("report"), file]);
    assert_eq!(titles(&hits), ["Reporter", "report.pdf"]);
    // Another source's answer counts as a match too.
    let mut e = engine(vec![]);
    let file = path_item(ItemKind::File, "report.pdf", "~/report.pdf");
    let answer = std::sync::Arc::new(Item {
        id: ItemId::new("calc", "x"),
        kind: ItemKind::Command,
        ..item("x", "an answer")
    });
    let hits = e.search_with("report", at(0, 0), &[search_more("report"), file, answer]);
    assert_eq!(titles(&hits), ["an answer", "report.pdf"]);
}

#[test]
fn fallback_stays_beside_a_pinned_file() {
    let mut e = engine(vec![item("firefox", "Firefox")]);
    let file = path_item(ItemKind::File, "report.pdf", "~/report.pdf");
    e.index_mut()
        .replace_provider("files", vec![Item::clone(&file)]);
    e.set_pins(vec![file.id.clone()]);
    // The files module's own answer: its copy of the pinned file gives way to the indexed one.
    let hits = e.search_with("report", at(0, 0), &[search_more("report"), file]);
    let mut shown = titles(&hits);
    shown.sort_unstable();
    assert_eq!(
        shown,
        ["Search Files for \u{201c}report\u{201d}", "report.pdf"]
    );
}

#[test]
fn fallback_goes_without_a_matching_file() {
    let mut e = engine(vec![]);
    let file = path_item(ItemKind::File, "fire.txt", "~/fire.txt");
    assert!(
        e.search_with("report", at(0, 0), &[search_more("report"), file])
            .is_empty()
    );
}

fn pinned_engine(items: Vec<Item>, pins: &[&str]) -> SearchEngine {
    let mut e = engine(items);
    e.set_pins(pins.iter().map(|p| ItemId::new("apps", p)).collect());
    e
}

#[test]
fn pin_lifts_on_proper_match() {
    let mut e = pinned_engine(
        vec![item("vs", "Visual Studio"), item("viz", "Visualizer")],
        &["vs"],
    );
    for d in 1..20 {
        e.record_launch(&ItemId::new("apps", "viz"), "vis", at(-d, 9 * 60));
    }
    let hits = e.search("vis", at(0, 600));
    assert_eq!(titles(&hits), ["Visual Studio", "Visualizer"]);
}

#[test]
fn scattered_match_no_lift() {
    let items = vec![item("am", "Activity Monitor"), item("at", "Atlas Yaty")];
    let plain = titles(&engine(items.clone()).search("aty", at(0, 0)))
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    let pinned = pinned_engine(items, &["am"]).search("aty", at(0, 0));
    assert_eq!(titles(&pinned), plain);
}

#[test]
fn pin_order_among_pins() {
    let mut e = pinned_engine(
        vec![item("a", "Visual Alpha"), item("b", "Visual Beta")],
        &["b", "a"],
    );
    for d in 1..20 {
        e.record_launch(&ItemId::new("apps", "a"), "vis", at(-d, 9 * 60));
    }
    let hits = e.search("vis", at(0, 600));
    assert_eq!(titles(&hits), ["Visual Beta", "Visual Alpha"]);
}

#[test]
fn pinned_file_title_only() {
    let mut file = item("f", "notes.txt");
    file.kind = ItemKind::File;
    file.keywords = vec!["~/Projects/notes.txt".into()];
    let items = vec![file, item("p", "Program")];
    let plain = titles(&engine(items.clone()).search("pro", at(0, 0)))
        .into_iter()
        .map(String::from)
        .collect::<Vec<_>>();
    let pinned = pinned_engine(items, &["f"]).search("pro", at(0, 0));
    assert_eq!(titles(&pinned), plain);
}
