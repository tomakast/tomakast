use tomakast_core::{romanize, skeleton, skeleton_alt, skeleton_alts};

/// The readable romanization and the matching skeleton of a text, in every script the
/// launcher reads.
#[test]
fn romanize_and_skeleton() {
    type Fold = fn(&str) -> String;
    let r: (&str, Fold) = ("romanize", romanize);
    let s: (&str, Fold) = ("skeleton", skeleton);
    let cases = [
        (s, "хром", "hrom"),
        (s, "chrome", "hrome"),
        (s, "калькулятор", "kalkulator"),
        (s, "Calculator", "kalkulator"),
        (s, "ютуб", "iutub"),
        (s, "YouTube", "iutube"),
        (s, "джира", "jira"),
        (s, "Jira", "jira"),
        (s, "гугл", "gugl"),
        (s, "Google", "gugle"),
        (s, "опен", "open"),
        (s, "Файлы", "faili"),
        (s, "fayly", "faili"),
        (s, "ფაილები", "pailebi"),
        (s, "Կարգավորումներ", "kargavorumner"),
        // Readable.
        (r, "Хром", "hrom"),
        (r, "щука", "shchuka"),
        // Spaces, digits and punctuation pass through.
        (r, "Яндекс Музыка 2", "yandeks muzyka 2"),
        (s, "Файлы и папки", "faili i papki"),
        (s, "KDE-Connect", "kde-konekt"),
        // Hard and soft signs vanish.
        (r, "объём", "obyom"),
        (r, "пароль", "parol"),
        // National Cyrillic letters.
        (r, "їжак", "yizhak"),
        (r, "ґанок", "ganok"),
        (r, "ўзбек", "uzbek"),
        (r, "қазақ", "kazak"),
        (r, "ҳамид", "hamid"),
        (r, "өнер", "oner"),
        (r, "үй", "uy"),
        // Georgian letters and capitals.
        (r, "პარამეტრები", "parametrebi"),
        (r, "ᲤᲐᲘᲚᲔᲑᲘ", "pailebi"),
        (r, "შეტყობინება", "shetqobineba"),
        // Armenian, with its digraph.
        (r, "Կարգավորումներ", "kargavorumner"),
        (r, "Ֆայլեր", "fayler"),
        (s, "Ֆայլեր", "failer"),
        // Latin goes straight to folding.
        (r, "Firefox", "firefox"),
        (s, "Firefox", "firefoks"),
        (s, "school", "shul"),
        (s, "Thunderbird", "tunderbird"),
        (s, "Wireshark", "vireshark"),
        (s, "Spotify", "spotifi"),
        // Empty and no letters.
        (s, "", ""),
        (s, "42 !?", "42 !?"),
    ];
    for ((name, fold), text, want) in cases {
        assert_eq!(fold(text), want, "{name}({text:?})");
    }
}

/// Second spellings a skeleton also matches: `й` as `j` and `ё` as `е` are separate
/// alternates, and both together. The first alternate is `skeleton_alt`, where `ё` stays
/// `yo`.
#[test]
fn alternate_skeletons() {
    #[derive(Debug)]
    enum Alt {
        First,
        All,
    }
    let cases: [(Alt, &str, &[&str]); 16] = [
        (Alt::First, "Настройки", &["nastrojki"]),
        (Alt::First, "ფაილები", &["failebi"]),
        (Alt::First, "ᲤᲐᲘᲚᲔᲑᲘ", &["failebi"]),
        (Alt::First, "НАСТРОЙКИ", &["nastrojki"]),
        (Alt::First, "Firefox", &[]),
        (Alt::First, "Хром", &[]),
        (Alt::First, "", &[]),
        (Alt::First, "Зелёный", &["zelonij"]),
        (Alt::First, "Отчёт", &[]),
        (Alt::All, "Настройки", &["nastrojki"]),
        (Alt::All, "Отчёт", &["ohet"]),
        (Alt::All, "ЁЛКА", &["elka"]),
        (Alt::All, "Зелёный", &["zelonij", "zeleni", "zelenij"]),
        (Alt::All, "ფაილები", &["failebi"]),
        (Alt::All, "Хром", &[]),
        (Alt::All, "", &[]),
    ];
    for (alt, text, want) in cases {
        let got: Vec<String> = match alt {
            Alt::First => skeleton_alt(text).into_iter().collect(),
            Alt::All => skeleton_alts(text),
        };
        assert_eq!(got, want, "{alt:?} {text:?}");
    }
}
