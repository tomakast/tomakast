use tomakast_core::layout::Layout;
use tomakast_core::{LAYOUTS, Scripts};

fn layout(name: &str) -> &'static Layout {
    LAYOUTS.iter().find(|l| l.name == name).unwrap()
}

/// Text typed in a layout read as the Latin keys it was typed on, and back.
#[test]
fn layouts_remap_between_their_letters_and_latin_keys() {
    #[derive(Debug)]
    enum Way {
        ToLatin,
        FromLatin,
    }
    let cases = [
        ("ru", Way::ToLatin, "ашкуащч", Some("firefox")),
        ("ru", Way::ToLatin, "АШКУАЩЧ", Some("FIREFOX")),
        // A letter not of the layout.
        ("ru", Way::ToLatin, "файлі", None),
        // Letters on punctuation keys.
        ("ru", Way::FromLatin, "j,kfrj", Some("облако")),
        // National letters differ.
        ("ua", Way::FromLatin, "s", Some("і")),
        ("ru", Way::FromLatin, "s", Some("ы")),
        // The ISO extra key gives the letter.
        ("ru", Way::FromLatin, ">", Some("Ю")),
        ("ua", Way::FromLatin, "<", Some("Б")),
        ("ru", Way::ToLatin, "Ю", Some(">")),
    ];
    for (name, way, text, want) in cases {
        let got = match way {
            Way::ToLatin => layout(name).to_latin(text),
            Way::FromLatin => Some(layout(name).from_latin(text)),
        };
        assert_eq!(got.as_deref(), want, "{name} {way:?} {text:?}");
    }
}
#[test]
fn every_script_has_a_table() {
    for s in [Scripts::CYRILLIC, Scripts::GEORGIAN, Scripts::ARMENIAN] {
        assert!(LAYOUTS.iter().any(|l| l.script == s));
    }
}
#[test]
fn scripts_of_text() {
    let cases = [
        ("Параметры NVIDIA", Scripts::CYRILLIC.union(Scripts::LATIN)),
        ("2+2", Scripts::default()),
        ("ფაილი", Scripts::GEORGIAN),
        ("日本", Scripts::OTHER),
    ];
    for (text, want) in cases {
        assert_eq!(Scripts::of(text), want, "{text}");
    }
    assert_eq!(Scripts::of("ფაილი").single(), Some(Scripts::GEORGIAN));
    const ALL: Scripts = Scripts::LATIN.union(Scripts::CYRILLIC);
    assert!(ALL.contains(Scripts::LATIN));
    assert!(!ALL.contains(Scripts::GEORGIAN));
    assert_eq!(ALL.single(), None);
    assert_eq!(tomakast_core::letter_count("a1ж-"), 2);
}
#[test]
fn tables_are_sorted_and_ordered() {
    for l in LAYOUTS {
        assert!(l.to_us.windows(2).all(|w| w[0].0 < w[1].0), "{}", l.name);
    }
    let names: Vec<_> = LAYOUTS.iter().map(|l| l.name).collect();
    assert_eq!(names[..7], ["ru", "ua", "by", "kz", "kg", "tj", "uz"]);
    let pos = |n| names.iter().position(|x| *x == n).unwrap();
    assert!(pos("ge") < pos("am"));
}
