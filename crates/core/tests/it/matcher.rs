use std::time::Instant;

use tomakast_core::{
    Action, Item, ItemId, ItemKeys, ItemKind, Matcher, Pattern, Scripts, TextKeys,
};

fn item(title: &str, keywords: &[&str]) -> Item {
    Item {
        id: ItemId::new("apps", title),
        title: title.to_string(),
        subtitle: None,
        keywords: keywords.iter().map(|k| k.to_string()).collect(),
        icon: None,
        kind: ItemKind::Application,
        source: None,
        actions: vec![Action {
            id: "open".into(),
            title: "Open".into(),
            shortcut: None,
        }],
    }
}

fn score(m: &mut Matcher, p: &Pattern, it: &Item) -> Option<u32> {
    m.score(p, it, &ItemKeys::new(it))
}

fn score_text(m: &mut Matcher, p: &Pattern, text: &str) -> Option<u32> {
    m.score_text(p, text, &TextKeys::new(text))
}

/// What a case scores against: an item of that title, or the text alone.
#[derive(Clone, Copy, Debug)]
enum Target {
    Item,
    Text,
}

fn score_as(m: &mut Matcher, p: &Pattern, target: Target, text: &str) -> Option<u32> {
    match target {
        Target::Item => score(m, p, &item(text, &[])),
        Target::Text => score_text(m, p, text),
    }
}

/// A match scores, ignoring case and in any script; a miss is none; an empty pattern matches
/// any text at 0.
#[test]
fn a_match_scores_and_a_miss_is_none() {
    let cases = [
        ("fire", Target::Item, "Firefox", true),
        ("zzz", Target::Item, "Firefox", false),
        ("фай", Target::Item, "Файлы", true),
        ("FIRE", Target::Item, "Firefox", true),
        ("gam", Target::Text, "Gamma", true),
        ("zzz", Target::Text, "Gamma", false),
    ];
    let mut m = Matcher::new();
    for (query, target, text, hit) in cases {
        let got = score_as(&mut m, &Pattern::parse(query), target, text);
        assert_eq!(
            got.is_some(),
            hit,
            "{query:?} in {target:?} {text:?}: {got:?}"
        );
    }
    assert_eq!(score_text(&mut m, &Pattern::parse(""), "Gamma"), Some(0));
}

#[test]
fn keyword_match_found_but_below_equal_title_match() {
    let mut m = Matcher::new();
    let p = Pattern::parse("browser");
    let a = score(&mut m, &p, &item("Browser", &[])).expect("title match");
    let b = score(&mut m, &p, &item("Firefox", &["browser"])).expect("keyword match");
    assert!(a > b);
}

#[test]
fn empty_pattern_matches_everything_with_zero() {
    let mut m = Matcher::new();
    let p = Pattern::parse("");
    assert!(p.is_empty());
    assert_eq!(score(&mut m, &p, &item("Firefox", &[])), Some(0));
}

#[test]
fn layout_reading_matches_with_penalty() {
    let mut m = Matcher::new();
    let ff = item("Firefox", &[]);
    let typed = m
        .score(&Pattern::parse("firefox"), &ff, &ItemKeys::new(&ff))
        .unwrap();
    let p = Pattern::across("ашкуащч", Scripts::LATIN, &mut m);
    assert_eq!(m.score(&p, &ff, &ItemKeys::new(&ff)), Some(typed * 7 / 8));
}

#[test]
fn as_typed_wins_at_equal_quality() {
    let mut m = Matcher::new();
    let files = item("Файлы", &[]);
    let p = Pattern::across("фай", Scripts::CYRILLIC.union(Scripts::LATIN), &mut m);
    let typed = m
        .score(&Pattern::parse("фай"), &files, &ItemKeys::new(&files))
        .unwrap();
    assert_eq!(m.score(&p, &files, &ItemKeys::new(&files)), Some(typed));
}

#[test]
fn blank_query_has_no_readings() {
    let mut m = Matcher::new();
    let p = Pattern::across("   ", Scripts::LATIN.union(Scripts::CYRILLIC), &mut m);
    assert!(p.is_empty() && p.readings().is_empty());
}

#[test]
fn keyword_layout_hit_gets_both_factors() {
    let mut m = Matcher::new();
    let it = item("Web", &["firefox"]);
    let typed = score_text(&mut m, &Pattern::parse("firefox"), "firefox").unwrap();
    let p = Pattern::across("ашкуащч", Scripts::LATIN, &mut m);
    assert_eq!(score(&mut m, &p, &it), Some(typed * 7 / 8 * 3 / 4));
}

#[test]
fn yo_and_short_i_alternates_all_match() {
    // `ё` as `yo` with `й` as `j`, `ё` as `е`, and both.
    let mut m = Matcher::new();
    let scripts = Scripts::LATIN.union(Scripts::CYRILLIC);
    for (query, text) in [
        ("zelyonyj", "Зелёный"),
        ("zelenyj", "Зелёный"),
        ("zelenyy", "Зелёный"),
        ("tyomnyj", "Тёмный"),
        ("temnyj", "Тёмный"),
        ("nastrojki", "Настройки"),
    ] {
        let p = Pattern::across(query, scripts, &mut m);
        assert!(score_text(&mut m, &p, text).is_some(), "{query} -> {text}");
    }
}

/// A query read across scripts matches by its skeleton only text of another script, and only
/// as one contiguous run.
#[test]
fn a_skeleton_matches_only_across_scripts() {
    let both = Scripts::LATIN.union(Scripts::CYRILLIC);
    let cases = [
        // A query whose skeleton is empty.
        ("ьъ", both, Target::Text, "Firefox", false),
        // Skeleton "azbuka sosna": a..b..s.
        ("abs", both, Target::Item, "Азбука сосна", false),
        // Skeleton "absent".
        ("abs", both, Target::Item, "Абсент", true),
        ("хром", Scripts::LATIN, Target::Item, "Google Chrome", true),
        // Latin against Latin: no skeleton.
        ("kalk", Scripts::LATIN, Target::Item, "calc", false),
        // The other script's part of a mixed text.
        ("хром", both, Target::Text, "Google Chrome Тест", true),
        ("calc", both, Target::Text, "Калькулятор Pro", true),
        // The whole-text skeleton would be "kalk test": a Latin-to-Latin phonetic hit.
        ("kalk", both, Target::Text, "Calc Тест", false),
    ];
    let mut m = Matcher::new();
    for (query, scripts, target, text, hit) in cases {
        let p = Pattern::across(query, scripts, &mut m);
        let got = score_as(&mut m, &p, target, text);
        assert_eq!(
            got.is_some(),
            hit,
            "{query:?} in {target:?} {text:?}: {got:?}"
        );
    }
}

#[test]
#[ignore = "benchmark: run in release with --ignored --nocapture"]
fn score_text_2000_rows_under_5ms() {
    let texts: Vec<String> = (0..2_000)
        .map(|i| {
            if i % 10 == 0 {
                format!("Файлы окно {i} настройки")
            } else {
                format!("Firefox Application {i} Foo Bar")
            }
        })
        .collect();
    let keys: Vec<TextKeys> = texts.iter().map(|t| TextKeys::new(t)).collect();
    let scripts = keys
        .iter()
        .fold(Scripts::default(), |acc, k| acc.union(k.scripts()));
    let mut m = Matcher::new();
    let query: Vec<char> = "ашкуащч".chars().collect();
    for n in 2..=query.len() {
        let q: String = query[..n].iter().collect();
        let mut runs: Vec<_> = (0..20)
            .map(|_| {
                let t = Instant::now();
                let p = Pattern::across(&q, scripts, &mut m);
                let hits = texts
                    .iter()
                    .zip(&keys)
                    .filter(|(text, k)| m.score_text(&p, text, k).is_some())
                    .count();
                let d = t.elapsed();
                assert!(hits > 0, "query {q:?} matched nothing");
                d
            })
            .collect();
        runs.sort();
        let median = runs[runs.len() / 2];
        println!("query {q:?}: median {median:?}");
        assert!(median.as_millis() < 5, "query {q:?} median {median:?}");
    }
}

#[test]
fn proper_match_words() {
    use tomakast_core::proper_match;
    let mut m = Matcher::new();
    let mut check = |query: &str, text: &str| {
        let p = Pattern::across(query, Scripts::of("vis"), &mut m);
        proper_match(&p, &[text])
    };
    assert!(check("vis", "Visual Studio Code"));
    assert!(check("st co", "Visual Studio Code"));
    assert!(!check("isu", "Visual Studio Code"));
    assert!(check("code", "VSCode"));
    assert!(check("cafe", "Café"));
    assert!(check("мшы", "vis"));
    assert!(check("notes.txt", "notes.txt"));
    assert!(check("wi-fi", "Wi-Fi"));
    assert!(check("zametki", "Заметки"));
}
