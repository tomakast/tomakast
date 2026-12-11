use tomakast_core::leader::LeaderMode;
use tomakast_core::settings_schema::{
    ChoiceOption, KeyValue, NumberRange, ValueKind, builtin_keys, read_key, unrecognized,
    value_fits,
};
use tomakast_core::{
    FontChoice, Hotkey, PinsLayout, PopToRoot, ScreenChoice, Settings, TextSize, ThemeChoice,
};

#[test]
fn every_schema_key_reaches_settings() {
    let text = r#"
[launcher]
hotkey = "Ctrl+Alt+K"
autostart = false
leader = "F12"
leader_mode = "tap"
pop_to_root = "3m"
screen = "primary"
history = false
pins_on_home = false
pins_layout = "grid"
[location]
city = "Berlin"
wifi_lookup = true
timezone = "Asia/Tokyo"
[appearance]
theme = "light"
font = "system"
text_size = "small"
mono_font = "Iosevka"
mono_size = 12
[calendar]
next_event = "1h"
[files]
in_root = false
builtin_preview = true
hidden = true
gitignore = false
roots = ["~/Projects"]
exclude = ["*.iso"]
"#;
    let s = Settings::parse(text).unwrap();
    assert_eq!(s.launcher_hotkey, Hotkey::parse("Ctrl+Alt+K").unwrap());
    assert!(!s.autostart);
    assert_eq!(s.leader, Some(Hotkey::parse_leader("F12").unwrap()));
    assert_eq!(s.leader_mode, LeaderMode::Tap);
    assert_eq!(s.location.city, "Berlin");
    assert!(s.location.wifi_lookup);
    assert_eq!(s.appearance, ThemeChoice::Light);
    assert_eq!(
        s.launcher.pop_to_root,
        PopToRoot::After(std::time::Duration::from_secs(180))
    );
    assert_eq!(s.launcher.screen, ScreenChoice::Primary);
    assert!(!s.launcher.history);
    assert!(!s.launcher.pins_on_home);
    assert_eq!(s.launcher.pins_layout, PinsLayout::Grid);
    assert_eq!(s.location.timezone, "Asia/Tokyo");
    assert_eq!(s.text.font, FontChoice::System);
    assert_eq!(s.text.size, TextSize::Small);
    assert_eq!(s.text.mono_font, FontChoice::Family("Iosevka".into()));
    assert_eq!(s.text.mono_size, 12);
    assert_eq!(s.calendar.next_event, Some(60));
    assert!(!s.files.in_root);
    assert!(s.files.builtin_preview);
    assert!(s.files.hidden);
    assert!(!s.files.gitignore);
    assert_eq!(s.files.roots, ["~/Projects"]);
    assert_eq!(s.files.exclude, ["*.iso"]);
    // One assertion per schema key: adding a key without a line here fails.
    assert_eq!(builtin_keys().len(), 24);
}

/// The window shows a key's schema default while the file lacks it: the same value the
/// parser uses.
#[test]
fn the_files_defaults_are_the_parser_s() {
    let parsed = Settings::parse("").unwrap().files;
    let default = |path: &[&str]| {
        let key = builtin_keys().iter().find(|k| k.path == path).unwrap();
        let file: toml::Table = format!("v = {}", key.default).parse().unwrap();
        file["v"].clone()
    };
    assert_eq!(default(&["files", "in_root"]), parsed.in_root.into());
    assert_eq!(
        default(&["files", "builtin_preview"]),
        parsed.builtin_preview.into()
    );
    assert_eq!(default(&["files", "hidden"]), parsed.hidden.into());
    assert_eq!(default(&["files", "gitignore"]), parsed.gitignore.into());
    assert_eq!(default(&["files", "roots"]), parsed.roots.into());
    assert_eq!(default(&["files", "exclude"]), parsed.exclude.into());
}

#[test]
fn values_fit_a_kind_by_type_and_bounds() {
    use toml::Value::{Array, Boolean, Float, Integer, String as Str};
    let choice = ValueKind::Choice(
        ["metric", "imperial"]
            .map(|v| ChoiceOption {
                value: v.into(),
                title: v.into(),
            })
            .to_vec(),
    );
    let mut cases = vec![
        // (kind, value, fits)
        (ValueKind::Strings, Array(vec![]), true),
        (
            ValueKind::Strings,
            Array(vec![Str("~".into()), Str("/srv".into())]),
            true,
        ),
        (
            ValueKind::Strings,
            Array(vec![Str("~".into()), Integer(1)]),
            false,
        ),
        (ValueKind::Strings, Str("~".into()), false),
        (ValueKind::TimeZone, Integer(3), false),
        (choice.clone(), Str("metric".into()), true),
        (choice.clone(), Str("imperial".into()), true),
        (choice.clone(), Str("kelvin".into()), false),
        (choice.clone(), Str("Metric".into()), false),
        (choice.clone(), Str(String::new()), false),
        (choice, Integer(1), false),
        (number(None, None, true), Integer(5), true),
        (number(None, None, true), Float(5.0), false),
        (number(None, None, true), Float(2.5), false),
        (number(None, None, false), Float(2.5), true),
        (number(None, None, false), Integer(2), true),
        (number(Some(1.0), Some(20.0), true), Integer(1), true),
        (number(Some(1.0), Some(20.0), true), Integer(20), true),
        (number(Some(1.0), Some(20.0), true), Integer(0), false),
        (number(Some(1.0), Some(20.0), true), Integer(21), false),
        (number(Some(0.5), Some(1.5), false), Float(0.4), false),
        (number(Some(0.5), Some(1.5), false), Float(0.5), true),
        (number(Some(0.5), Some(1.5), false), Float(1.6), false),
        (number(Some(1.0), None, true), Integer(1000), true),
        (number(None, Some(1.0), true), Integer(-1000), true),
        (number(None, None, false), Str("5".into()), false),
        (number(None, None, false), Boolean(true), false),
    ];
    // Any string fits a time zone.
    for zone in ["Europe/Berlin", "Moscow", "", "not a zone"] {
        cases.push((ValueKind::TimeZone, Str(zone.into()), true));
    }
    for (kind, value, fits) in cases {
        assert_eq!(value_fits(&kind, &value), fits, "{kind:?} with {value}");
    }
}

#[test]
fn wrong_type_is_invalid_not_missing() {
    let file: toml::Table = "[location]\ncity = 5\n".parse().unwrap();
    let city = builtin_keys()
        .iter()
        .find(|k| k.path == ["location", "city"])
        .unwrap();
    assert!(matches!(
        read_key(&file, city),
        KeyValue::Invalid(toml::Value::Integer(5))
    ));
}

#[test]
fn a_wrong_typed_autostart_is_an_error() {
    assert!(Settings::parse("[launcher]\nautostart = \"yes\"\n").is_err());
}

#[test]
fn unrecognized_lists_unknown_keys_at_every_level() {
    let cases: [(&str, &[&str]); 6] = [
        (
            "zz = 1\nwidgets = []\n[launcher]\nfoo = true\n[location]\nbar = \"x\"\n[home]\nbaz = 2\n",
            &["home.baz", "launcher.foo", "location.bar", "widgets", "zz"],
        ),
        (
            "[files]\nroots = [\"~\"]\nbuiltin_preview = true\nzz = 1\n",
            &["files.zz"],
        ),
        ("[enabled_plugins]\nweather = false\n", &[]),
        (
            "[calendar]\nnext_event = \"1h\"\nlinks = []\nhidden = []\n",
            &[],
        ),
        ("[calendar]\nnope = 1\n", &["calendar.nope"]),
        // Tables that are not tables.
        ("location = 5\nhome = \"x\"\n", &["home", "location"]),
    ];
    for (text, expected) in cases {
        let file: toml::Table = text.parse().unwrap();
        let mut paths: Vec<String> = unrecognized(&file)
            .iter()
            .map(|u| u.path.join("."))
            .collect();
        paths.sort();
        assert_eq!(paths, expected, "{text}");
    }
}

fn number(min: Option<f64>, max: Option<f64>, integer: bool) -> ValueKind {
    ValueKind::Number(NumberRange {
        min,
        max,
        step: None,
        integer,
    })
}

#[test]
fn a_blank_leader_is_no_leader() {
    use toml::Value::String as Str;
    for blank in ["", " ", "\t "] {
        assert!(
            value_fits(&ValueKind::Leader, &Str(blank.into())),
            "{blank:?}"
        );
        let s = Settings::parse(&format!("[launcher]\nleader = \"{blank}\"\n")).unwrap();
        assert_eq!(s.leader, None, "{blank:?}");
    }
    assert!(value_fits(&ValueKind::Leader, &Str("Ctrl".into())));
    assert!(!value_fits(&ValueKind::Leader, &Str("Ctrl+".into())));
}
