//! The filters and sort of Search Files: their model, the test an entry must pass, the strict
//! text match used under a sort other than relevance, and the button labels.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, NaiveDate};
use nucleo_matcher::chars::{normalize, to_lower_case};
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};

use crate::index::EntryView;
use crate::kinds::{FileKind, kind_of_name};
use crate::names::composed;

const DAY: i64 = 86_400;
const MB: u64 = 1_000_000;

/// Where a search looks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Where {
    #[default]
    Everywhere,
    Home,
    ICloud,
    Root(PathBuf),
    Folder(PathBuf),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum KindFilter {
    #[default]
    Any,
    Is(FileKind),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DateField {
    #[default]
    Modified,
    Created,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum DateRange {
    #[default]
    Any,
    Today,
    Last7,
    Last30,
    ThisYear,
    /// Local days, both ends included.
    Custom {
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DateFilter {
    pub field: DateField,
    pub range: DateRange,
}

/// Sizes in MB are 1 000 000 bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SizeFilter {
    #[default]
    Any,
    Under1M,
    M1To100,
    M100To1G,
    Over1G,
    Custom {
        /// In bytes, both ends included.
        min: Option<u64>,
        max: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SortKey {
    #[default]
    Relevance,
    Date,
    Name,
    Size,
}

/// Newest is `Date`, Oldest is `Date` reversed, Largest is `Size`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sort {
    pub key: SortKey,
    pub reversed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Filters {
    pub where_: Where,
    pub kind: KindFilter,
    pub date: DateFilter,
    pub size: SizeFilter,
    pub sort: Sort,
}

impl DateRange {
    /// A custom range with neither end is no range.
    pub(crate) fn normalized(self) -> DateRange {
        match self {
            DateRange::Custom {
                from: None,
                to: None,
            } => DateRange::Any,
            r => r,
        }
    }
}

impl SizeFilter {
    /// A custom range with neither end is no filter.
    pub(crate) fn normalized(self) -> SizeFilter {
        match self {
            SizeFilter::Custom {
                min: None,
                max: None,
            } => SizeFilter::Any,
            s => s,
        }
    }
}

impl Filters {
    /// The same filters with empty custom ranges turned into "any".
    pub(crate) fn normalized(&self) -> Filters {
        let mut f = self.clone();
        f.date.range = f.date.range.normalized();
        if f.date.range == DateRange::Any {
            f.date.field = DateField::default();
        }
        f.size = f.size.normalized();
        f
    }

    pub(crate) fn is_default(&self) -> bool {
        self.normalized() == Filters::default()
    }

    /// Whether any of Where, Kind, Date or Size is set; the sort does not count.
    pub(crate) fn any_filter(&self) -> bool {
        Filters {
            sort: Sort::default(),
            ..self.normalized()
        } != Filters::default()
    }
}

/// The time the date tests are made against, passed in so tests can fix it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    /// Seconds since the Unix epoch.
    pub now: i64,
    /// Local time's offset from UTC, in seconds.
    pub utc_offset: i32,
}

impl Clock {
    /// The epoch second at which a local date starts.
    fn day_start(&self, date: NaiveDate) -> i64 {
        date.and_hms_opt(0, 0, 0)
            .map_or(0, |t| t.and_utc().timestamp())
            - i64::from(self.utc_offset)
    }

    fn today(&self) -> NaiveDate {
        DateTime::from_timestamp(self.now + i64::from(self.utc_offset), 0)
            .map_or(NaiveDate::default(), |t| t.date_naive())
    }
}

/// What the filters say of an entry, short of Where (which needs its path) and of whether a
/// folder with an extension is a package, which reads the disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Admit {
    No,
    Yes,
    /// It passes if it is a package (`true`) or if it is not one (`false`). The search asks
    /// only for entries that pass the name test too.
    IfPackage(bool),
}

/// Whether an entry passes every filter but Where. A package counts as a file of its
/// extension's kind; any size filter drops folders and packages, whose size is unknown.
pub(crate) fn admits(f: &Filters, e: &EntryView, clock: &Clock) -> Admit {
    // Only the `Copy` parts are normalised: no allocation per entry.
    let size = f.size.normalized();
    let date = DateFilter {
        range: f.date.range.normalized(),
        ..f.date
    };
    if size != SizeFilter::Any && e.is_dir {
        return Admit::No;
    }
    let kind = match f.kind {
        KindFilter::Any => Admit::Yes,
        KindFilter::Is(kind) if !e.is_dir => {
            if e.kind == kind {
                Admit::Yes
            } else {
                Admit::No
            }
        }
        KindFilter::Is(kind) if Path::new(e.name).extension().is_none() => {
            if kind == FileKind::Folder {
                Admit::Yes
            } else {
                Admit::No
            }
        }
        KindFilter::Is(FileKind::Folder) => Admit::IfPackage(false),
        KindFilter::Is(kind) if kind_of_name(e.name) == kind => Admit::IfPackage(true),
        KindFilter::Is(_) => Admit::No,
    };
    if kind == Admit::No || !date_passes(&date, e, clock) || !size_passes(size, e.size) {
        return Admit::No;
    }
    kind
}

/// [`admits`], with `package` asked when it must be.
#[cfg(test)]
pub(crate) fn passes(
    f: &Filters,
    e: &EntryView,
    package: impl FnOnce() -> bool,
    clock: &Clock,
) -> bool {
    match admits(f, e, clock) {
        Admit::No => false,
        Admit::Yes => true,
        Admit::IfPackage(want) => package() == want,
    }
}

fn date_passes(d: &DateFilter, e: &EntryView, clock: &Clock) -> bool {
    if d.range == DateRange::Any {
        return true;
    }
    let t = match d.field {
        DateField::Modified => e.mtime,
        DateField::Created => match e.created {
            Some(t) => t,
            None => return false,
        },
    };
    let today = clock.today();
    match d.range {
        DateRange::Any => true,
        DateRange::Today => t >= clock.day_start(today),
        DateRange::Last7 => t >= clock.now - 7 * DAY,
        DateRange::Last30 => t >= clock.now - 30 * DAY,
        DateRange::ThisYear => {
            let jan1 = NaiveDate::from_ymd_opt(today.year(), 1, 1).unwrap_or(today);
            t >= clock.day_start(jan1)
        }
        DateRange::Custom { from, to } => {
            from.is_none_or(|d| t >= clock.day_start(d))
                && to.is_none_or(|d| t < clock.day_start(d) + DAY)
        }
    }
}

fn size_passes(s: SizeFilter, size: u64) -> bool {
    match s {
        SizeFilter::Any => true,
        SizeFilter::Under1M => size < MB,
        SizeFilter::M1To100 => (MB..100 * MB).contains(&size),
        SizeFilter::M100To1G => (100 * MB..1000 * MB).contains(&size),
        SizeFilter::Over1G => size >= 1000 * MB,
        SizeFilter::Custom { min, max } => {
            min.is_none_or(|m| size >= m) && max.is_none_or(|m| size <= m)
        }
    }
}

/// A character as the strict match compares it: Latin-normalized and lowercased, one for one
/// (the matcher's own folding), and `ё` as `е`: the matcher's Latin normalisation leaves it,
/// but a layout reading of `jnxtn` is `отчет`, which must find `отчёт`. An ASCII character
/// folds to its lowercase.
fn fold_char(c: char) -> char {
    match to_lower_case(normalize(c)) {
        'ё' => 'е',
        c => c,
    }
}

/// One word of a strict match, folded.
#[derive(Clone, Debug)]
struct Word {
    chars: Vec<char>,
    /// The same, when every character is ASCII: an ASCII name is searched as bytes.
    ascii: Option<String>,
}

/// The words of one reading of a query, as the strict match reads them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Words(Vec<Word>);

impl Words {
    /// The words of `query`, split as Relevance splits them (at spaces; `\ ` is a space in a
    /// word) and, in a parent part (`at_slash`), at `/` too; folded.
    pub(crate) fn new(query: &str, at_slash: bool) -> Words {
        let query = composed(query);
        let pattern = Pattern::new(
            &query,
            CaseMatching::Respect,
            Normalization::Never,
            AtomKind::Fuzzy,
        );
        let mut words = Vec::new();
        for atom in &pattern.atoms {
            let text: String = atom.needle_text().chars().collect();
            let parts = text.split(|c| at_slash && c == '/');
            for part in parts.filter(|p| !p.is_empty()) {
                let chars: Vec<char> = part.chars().map(fold_char).collect();
                let ascii = chars
                    .iter()
                    .all(char::is_ascii)
                    .then(|| chars.iter().collect());
                words.push(Word { chars, ascii });
            }
        }
        Words(words)
    }
}

fn is_separator(c: char) -> bool {
    matches!(c, '_' | '-' | '.' | ' ' | '/' | '›')
}

/// The character indexes at which a part of the name starts: its start, after a separator
/// (`_ - .` space, and `/ ›` in a parent path), at a lower-to-upper change and at a
/// letter-digit change.
fn part_starts_into(chars: &[char], starts: &mut Vec<usize>) {
    for (i, &c) in chars.iter().enumerate() {
        if is_separator(c) {
            continue;
        }
        let start = match i.checked_sub(1).map(|p| chars[p]) {
            None => true,
            Some(p) if is_separator(p) => true,
            Some(p) => {
                (p.is_lowercase() && c.is_uppercase())
                    || (p.is_alphabetic() && c.is_numeric())
                    || (p.is_numeric() && c.is_alphabetic())
            }
        };
        if start {
            starts.push(i);
        }
    }
}

#[cfg(test)]
pub(crate) fn part_starts(name: &str) -> Vec<usize> {
    let chars: Vec<char> = composed(name).chars().collect();
    let mut starts = Vec::new();
    part_starts_into(&chars, &mut starts);
    starts
}

/// The buffers of the strict match, one set per thread: no allocation per name.
#[derive(Default)]
struct Scratch {
    /// An ASCII name, lowercased.
    lower: String,
    /// The name's characters, and folded.
    chars: Vec<char>,
    folded: Vec<char>,
    starts: Vec<usize>,
    dead: Vec<bool>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::default();
}

/// Whether every word is in the name, as a substring or as prefixes of the name's parts used
/// in order (parts may be skipped). The name is folded here; the caller tries each reading
/// of the name.
pub(crate) fn strict_match(words: &Words, name: &str) -> bool {
    if words.0.is_empty() {
        return true;
    }
    let name = composed(name);
    SCRATCH.with_borrow_mut(|s| s.matches(&words.0, &name))
}

/// Whether every word is in one of `texts`, each word in any of them: the skeletons of a
/// name, one per script, so a name in several scripts is read in all of them at once.
pub(crate) fn strict_match_each(words: &Words, texts: &[String]) -> bool {
    SCRATCH.with_borrow_mut(|s| {
        words.0.iter().all(|w| {
            texts
                .iter()
                .any(|t| s.matches(std::slice::from_ref(w), &composed(t)))
        })
    })
}

impl Scratch {
    fn matches(&mut self, words: &[Word], name: &str) -> bool {
        let Scratch {
            lower,
            chars,
            folded,
            starts,
            dead,
        } = self;
        let ascii = name.is_ascii();
        if ascii {
            lower.clear();
            lower.push_str(name);
            lower.make_ascii_lowercase();
        }
        // Filled when first needed: most words are found as substrings.
        let mut read = false;
        let mut parted = false;
        for w in words {
            let found = if ascii {
                // A word with a character beyond ASCII is in no ASCII name.
                let Some(a) = &w.ascii else { return false };
                lower.contains(a.as_str())
            } else {
                if !read {
                    chars.clear();
                    chars.extend(name.chars());
                    folded.clear();
                    folded.extend(chars.iter().map(|&c| fold_char(c)));
                    read = true;
                }
                folded.windows(w.chars.len()).any(|win| win == w.chars)
            };
            if found {
                continue;
            }
            if !read {
                chars.clear();
                chars.extend(name.chars());
                folded.clear();
                folded.extend(chars.iter().map(|&c| fold_char(c)));
                read = true;
            }
            if !parted {
                starts.clear();
                part_starts_into(chars, starts);
                parted = true;
            }
            dead.clear();
            dead.resize(w.chars.len() * (starts.len() + 1), false);
            if !prefixes_match(&w.chars, folded, starts, 0, dead) {
                return false;
            }
        }
        true
    }
}

/// Whether `word` is used up by prefixes of the parts at `starts[from..]`, in order. `dead`
/// remembers the (word offset, part index) states that failed, so the walk is bounded by
/// word length x parts x part length.
fn prefixes_match(
    word: &[char],
    name: &[char],
    starts: &[usize],
    from: usize,
    dead: &mut [bool],
) -> bool {
    if word.is_empty() {
        return true;
    }
    let slot = |word: &[char], from: usize| (word.len() - 1) * (starts.len() + 1) + from;
    // `word` is a suffix of the whole word, so its length identifies the offset.
    if dead[slot(word, from)] {
        return false;
    }
    for (k, &s) in starts.iter().enumerate().skip(from) {
        let end = starts.get(k + 1).copied().unwrap_or(name.len());
        let max = word
            .iter()
            .zip(&name[s..end])
            .take_while(|(a, b)| a == b)
            .count();
        for len in (1..=max).rev() {
            if prefixes_match(&word[len..], name, starts, k + 1, dead) {
                return true;
            }
        }
    }
    dead[slot(word, from)] = true;
    false
}

/// Case-insensitive order in which digit runs compare as numbers (`file2` before `file10`).
/// A preorder: names that differ only in case compare equal, so callers break ties. The
/// search compares [`natural_key`]s with [`natural_cmp_keys`] instead.
#[cfg(test)]
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    natural_cmp_keys(&natural_key(a), &natural_key(b))
}

/// A name as `natural_cmp_keys` compares it: lowercased. Computed once per name by callers
/// that compare it many times.
#[cfg(test)]
pub(crate) fn natural_key(s: &str) -> Vec<char> {
    let mut key = Vec::new();
    natural_key_into(s, &mut key);
    key
}

/// [`natural_key`] into `key`, whose old contents go.
pub(crate) fn natural_key_into(s: &str, key: &mut Vec<char>) {
    key.clear();
    if s.is_ascii() {
        key.extend(s.bytes().map(|b| char::from(b.to_ascii_lowercase())));
    } else {
        key.extend(s.chars().flat_map(char::to_lowercase));
    }
}

/// `natural_cmp` on [`natural_key`]s: digit runs compare as numbers.
pub(crate) fn natural_cmp_keys(a: &[char], b: &[char]) -> Ordering {
    // The end of the digit run at `from`, and where its leading zeros stop.
    let run = |s: &[char], from: usize| {
        let end = s[from..]
            .iter()
            .position(|c| !c.is_ascii_digit())
            .map_or(s.len(), |p| from + p);
        let zeros = s[from..end].iter().take_while(|c| **c == '0').count();
        (end, from + zeros)
    };
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let (ie, is) = run(a, i);
            let (je, js) = run(b, j);
            let ord = (ie - is)
                .cmp(&(je - js))
                .then_with(|| a[is..ie].cmp(&b[js..je]));
            if ord != Ordering::Equal {
                return ord;
            }
            (i, j) = (ie, je);
        } else {
            let ord = a[i].cmp(&b[j]);
            if ord != Ordering::Equal {
                return ord;
            }
            i += 1;
            j += 1;
        }
    }
    (a.len() - i).cmp(&(b.len() - j))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Where,
    Kind,
    Date,
    Size,
    Sort,
}

fn kind_name(k: FileKind) -> &'static str {
    match k {
        FileKind::Folder => "Folder",
        FileKind::Document => "Document",
        FileKind::Pdf => "PDF",
        FileKind::Image => "Image",
        FileKind::Video => "Video",
        FileKind::Audio => "Audio",
        FileKind::Archive => "Archive",
        FileKind::Spreadsheet => "Spreadsheet",
        FileKind::Presentation => "Presentation",
        FileKind::TextCode => "Text & Code",
        FileKind::Other => "Other",
    }
}

fn path_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_else(|| OsStr::new("/"))
        .to_string_lossy()
        .into_owned()
}

fn day_label(d: NaiveDate) -> String {
    d.format("%-d %b").to_string()
}

/// `bytes` in MB, without trailing zeros: 500 000 is "0.5", 10 000 000 is "10".
pub(crate) fn mb_text(bytes: u64) -> String {
    let (whole, part) = (bytes / MB, bytes % MB);
    if part == 0 {
        return whole.to_string();
    }
    let part = format!("{part:06}");
    format!("{whole}.{}", part.trim_end_matches('0'))
}

/// The text of a filter bar button.
pub(crate) fn label(button: Button, f: &Filters) -> String {
    // The Date button shows the raw switch, so it agrees with the menu's.
    let field = f.date.field;
    let f = &f.normalized();
    match button {
        Button::Where => match &f.where_ {
            Where::Everywhere => "Everywhere".into(),
            Where::Home => "Home".into(),
            Where::ICloud => "iCloud Drive".into(),
            Where::Root(p) | Where::Folder(p) => path_name(p),
        },
        Button::Kind => match f.kind {
            KindFilter::Any => "Any kind".into(),
            KindFilter::Is(k) => kind_name(k).into(),
        },
        Button::Date => {
            let range = match f.date.range {
                DateRange::Any
                | DateRange::Custom {
                    from: None,
                    to: None,
                } => "Any time".into(),
                DateRange::Today => "Today".into(),
                DateRange::Last7 => "Last 7 days".into(),
                DateRange::Last30 => "Last 30 days".into(),
                DateRange::ThisYear => "This year".into(),
                DateRange::Custom {
                    from: Some(a),
                    to: Some(b),
                } => format!("{} – {}", day_label(a), day_label(b)),
                DateRange::Custom {
                    from: Some(a),
                    to: None,
                } => format!("From {}", day_label(a)),
                DateRange::Custom {
                    from: None,
                    to: Some(b),
                } => format!("Until {}", day_label(b)),
            };
            match field {
                DateField::Modified => range,
                DateField::Created => format!("Created: {range}"),
            }
        }
        Button::Size => match f.size {
            SizeFilter::Any
            | SizeFilter::Custom {
                min: None,
                max: None,
            } => "Any size".into(),
            SizeFilter::Under1M => "Under 1 MB".into(),
            SizeFilter::M1To100 => "1–100 MB".into(),
            SizeFilter::M100To1G => "100 MB – 1 GB".into(),
            SizeFilter::Over1G => "Over 1 GB".into(),
            SizeFilter::Custom {
                min: Some(a),
                max: Some(b),
            } => format!("{}–{} MB", mb_text(a), mb_text(b)),
            SizeFilter::Custom {
                min: Some(a),
                max: None,
            } => format!("Over {} MB", mb_text(a)),
            SizeFilter::Custom {
                min: None,
                max: Some(b),
            } => format!("Under {} MB", mb_text(b)),
        },
        Button::Sort => match (f.sort.key, f.sort.reversed) {
            (SortKey::Relevance, _) => "Relevance".into(),
            (SortKey::Date, false) => "Newest ↓".into(),
            (SortKey::Date, true) => "Oldest ↑".into(),
            (SortKey::Name, false) => "Name A–Z".into(),
            (SortKey::Name, true) => "Name Z–A".into(),
            (SortKey::Size, false) => "Largest ↓".into(),
            (SortKey::Size, true) => "Smallest ↑".into(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    /// Local time 2026-12-08 00:30 at UTC+3.
    fn clock() -> Clock {
        let off = 3 * 3600;
        let now = ymd(2026, 12, 8)
            .and_hms_opt(0, 30, 0)
            .unwrap()
            .and_utc()
            .timestamp()
            - i64::from(off);
        Clock {
            now,
            utc_offset: off,
        }
    }

    /// A local time as epoch seconds under `clock()`.
    fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
        ymd(y, m, d)
            .and_hms_opt(h, min, 0)
            .unwrap()
            .and_utc()
            .timestamp()
            - 3 * 3600
    }

    fn entry(
        name: &str,
        is_dir: bool,
        mtime: i64,
        size: u64,
        created: Option<i64>,
    ) -> EntryView<'_> {
        EntryView {
            name: OsStr::new(name),
            is_dir,
            mtime,
            size,
            created,
            kind: if is_dir {
                FileKind::Folder
            } else {
                kind_of_name(OsStr::new(name))
            },
            depth: 1,
            cloud: false,
        }
    }

    fn date_filter(range: DateRange, field: DateField) -> Filters {
        Filters {
            date: DateFilter { field, range },
            ..Filters::default()
        }
    }

    fn pass(f: &Filters, e: &EntryView) -> bool {
        passes(f, e, || false, &clock())
    }

    #[test]
    fn date_edges() {
        let c = clock();
        let at = |t: i64| entry("a.txt", false, t, 1, None);
        let today = date_filter(DateRange::Today, DateField::Modified);
        assert!(pass(&today, &at(local(2026, 12, 8, 0, 5))));
        assert!(!pass(&today, &at(local(2026, 12, 7, 23, 59))));
        let year = date_filter(DateRange::ThisYear, DateField::Modified);
        assert!(pass(&year, &at(local(2026, 1, 1, 0, 0))));
        assert!(!pass(&year, &at(local(2025, 12, 31, 23, 59))));
        let week = date_filter(DateRange::Last7, DateField::Modified);
        assert!(pass(&week, &at(c.now - 7 * DAY + 1)));
        assert!(!pass(&week, &at(c.now - 7 * DAY - 1)));
        let custom = date_filter(
            DateRange::Custom {
                from: Some(ymd(2026, 3, 12)),
                to: Some(ymd(2026, 4, 4)),
            },
            DateField::Modified,
        );
        assert!(pass(&custom, &at(local(2026, 3, 12, 0, 0))));
        assert!(pass(&custom, &at(local(2026, 4, 4, 23, 59))));
        assert!(!pass(&custom, &at(local(2026, 4, 5, 0, 0))));
        assert!(!pass(&custom, &at(local(2026, 3, 11, 23, 59))));
    }

    #[test]
    fn created_none_fails_created_filter_passes_modified() {
        let e = entry("a.txt", false, clock().now, 1, None);
        assert!(!pass(
            &date_filter(DateRange::Last7, DateField::Created),
            &e
        ));
        assert!(pass(
            &date_filter(DateRange::Last7, DateField::Modified),
            &e
        ));
        let e = entry("a.txt", false, 0, 1, Some(clock().now));
        assert!(pass(&date_filter(DateRange::Last7, DateField::Created), &e));
    }

    #[test]
    fn size_filters() {
        let size = |s: SizeFilter| Filters {
            size: s,
            ..Filters::default()
        };
        let at = |n: u64| entry("a.bin", false, 0, n, None);
        let f = size(SizeFilter::M1To100);
        assert!(!pass(&f, &at(999_999)));
        assert!(pass(&f, &at(1_000_000)));
        assert!(pass(&f, &at(99_999_999)));
        assert!(!pass(&f, &at(100_000_000)));
        assert!(pass(&size(SizeFilter::Under1M), &at(0)));
        assert!(!pass(&size(SizeFilter::Under1M), &at(1_000_000)));
        assert!(pass(&size(SizeFilter::M100To1G), &at(100_000_000)));
        assert!(!pass(&size(SizeFilter::Over1G), &at(999_999_999)));
        assert!(pass(&size(SizeFilter::Over1G), &at(1_000_000_000)));
        let min = size(SizeFilter::Custom {
            min: Some(5_000_000),
            max: None,
        });
        assert!(!pass(&min, &at(4_999_999)) && pass(&min, &at(5_000_000)));
        let max = size(SizeFilter::Custom {
            min: None,
            max: Some(5_000_000),
        });
        assert!(pass(&max, &at(5_000_000)) && !pass(&max, &at(5_000_001)));
        let half = size(SizeFilter::Custom {
            min: Some(500_000),
            max: None,
        });
        assert!(!pass(&half, &at(499_999)) && pass(&half, &at(500_000)));
        let dir = entry("d", true, 0, 0, None);
        assert!(!pass(&size(SizeFilter::Under1M), &dir));
        assert!(pass(&size(SizeFilter::Any), &dir));
        let pkg = entry("x.pages", true, 0, 0, None);
        assert!(!passes(&size(SizeFilter::Under1M), &pkg, || true, &clock()));
    }

    #[test]
    fn kind_folder_vs_files() {
        let kind = |k: FileKind| Filters {
            kind: KindFilter::Is(k),
            ..Filters::default()
        };
        let plain = entry("docs", true, 0, 0, None);
        assert!(pass(&kind(FileKind::Folder), &plain));
        assert!(!pass(&kind(FileKind::Pdf), &plain));
        let pkg = entry("x.pages", true, 0, 0, None);
        let with_pkg = |f: &Filters| passes(f, &pkg, || true, &clock());
        assert!(with_pkg(&kind(FileKind::Document)));
        assert!(!with_pkg(&kind(FileKind::Folder)));
        // A dotted folder that is no package is still a folder.
        assert!(pass(&kind(FileKind::Folder), &pkg));
        assert!(!pass(&kind(FileKind::Document), &pkg));
        let file = entry("a.pdf", false, 0, 1, None);
        assert!(pass(&kind(FileKind::Pdf), &file));
        assert!(!pass(&kind(FileKind::Folder), &file));
    }

    #[test]
    fn strict_substring_and_parts() {
        let m = |q: &str, name: &str| strict_match(&Words::new(q, false), name);
        assert!(m("vouch", "54386920_voucher.pdf"));
        assert!(m("vouch", "VoucherOld.txt"));
        assert!(m("ivp", "IMG_vacation_party.jpg"));
        assert!(m("vacpar", "IMG_vacation_party.jpg"));
        assert!(!m("vpz", "IMG_vacation_party.jpg"));
        assert!(!m("vchr", "IMG_vacation_party.jpg"));
        assert!(m("old", "VoucherOld"));
        assert!(m("2", "file2"));
        assert!(m("cafe", "Café.txt"));
        assert!(m("report q3", "Q3 Report.pdf"));
        assert!(!m("report q4", "Q3 Report.pdf"));
        // A shorter prefix of a part is needed.
        assert!(m("aab", "a_ab"));
        assert!(m("abc", "ab_bc"));
        assert!(m("отч", "Отчёт_2024.pdf"));
        assert_eq!(part_starts("ОтчётГод"), vec![0, 5]);
        assert!(m("год", "ОтчётГод"));
        assert_eq!(part_starts("IMG_vacation"), vec![0, 4]);
        assert_eq!(part_starts("VoucherOld"), vec![0, 7]);
        assert_eq!(part_starts("file2"), vec![0, 4]);
    }

    #[test]
    fn words_split_as_relevance_splits_them() {
        let m = |q: &str, name: &str| strict_match(&Words::new(q, false), name);
        assert!(m("my\\ file", "my file.txt"));
        assert!(!m("my\\ file", "file my.txt"));
        assert!(m("my file", "file my.txt"));
        assert!(m("  ", "anything"));
        // A parent part splits at `/` too.
        let p = |q: &str, text: &str| strict_match(&Words::new(q, true), text);
        assert!(p("pr/su", "~/proj/sub"));
        assert!(!m("pr/su", "~/proj/sub"));
        assert!(p("icloud drive/work", "iCloud Drive/Work"));
        // A word beyond ASCII is in no ASCII name; an ASCII word is found in any.
        assert!(!m("отч", "report.txt"));
        assert!(m("rep", "Отчёт report.txt"));
        assert!(m("ot", "Отчёт_OldThing.txt"));
    }

    /// The kind test leaves whether a dotted folder is a package for the search to ask, after
    /// the name test.
    #[test]
    fn kind_test_leaves_the_package_question() {
        let kind = |k: FileKind| Filters {
            kind: KindFilter::Is(k),
            ..Filters::default()
        };
        let at = |f: &Filters, e: &EntryView| admits(f, e, &clock());
        let dotted = entry("x.pages", true, 0, 0, None);
        assert_eq!(
            at(&kind(FileKind::Folder), &dotted),
            Admit::IfPackage(false)
        );
        assert_eq!(
            at(&kind(FileKind::Document), &dotted),
            Admit::IfPackage(true)
        );
        assert_eq!(at(&kind(FileKind::Pdf), &dotted), Admit::No);
        assert_eq!(
            at(&kind(FileKind::Folder), &entry("docs", true, 0, 0, None)),
            Admit::Yes
        );
        assert_eq!(at(&Filters::default(), &dotted), Admit::Yes);
        // A date that fails needs no package test.
        let old = Filters {
            date: DateFilter {
                field: DateField::Modified,
                range: DateRange::Today,
            },
            ..kind(FileKind::Folder)
        };
        assert_eq!(at(&old, &dotted), Admit::No);
    }

    #[test]
    fn strict_match_is_not_exponential() {
        let name = vec!["a"; 100].join("_");
        let words = Words::new("aaaaaaaaaaaaaaaab", false);
        let t = std::time::Instant::now();
        assert!(!strict_match(&words, &name));
        assert!(t.elapsed() < std::time::Duration::from_millis(50));
    }

    #[test]
    fn empty_custom_ranges_are_no_filter() {
        let f = Filters {
            date: DateFilter {
                field: DateField::Created,
                range: DateRange::Custom {
                    from: None,
                    to: None,
                },
            },
            size: SizeFilter::Custom {
                min: None,
                max: None,
            },
            ..Filters::default()
        };
        assert!(!f.any_filter());
        let dir = entry("d", true, 0, 0, None);
        assert!(pass(&f, &dir));
        assert!(f.normalized().date.range == DateRange::Any);
    }

    #[test]
    fn custom_size_labels_read_in_mb_trimmed() {
        let label_of = |min, max| {
            label(
                Button::Size,
                &Filters {
                    size: SizeFilter::Custom { min, max },
                    ..Filters::default()
                },
            )
        };
        assert_eq!(label_of(Some(500_000), Some(10_000_000)), "0.5–10 MB");
        assert_eq!(label_of(Some(500_000), None), "Over 0.5 MB");
        assert_eq!(label_of(None, Some(1_250_000)), "Under 1.25 MB");
        assert_eq!(label_of(Some(0), None), "Over 0 MB");
        assert_eq!(mb_text(1_000_001), "1.000001");
    }

    #[test]
    fn natural_order() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "File11"), Ordering::Less);
        assert_eq!(natural_cmp("File2", "file2"), Ordering::Equal);
        assert_eq!(natural_cmp("a", "a1"), Ordering::Less);
    }

    #[test]
    fn labels() {
        let sort = |key, reversed| Filters {
            sort: Sort { key, reversed },
            ..Filters::default()
        };
        let l = |b, f: &Filters| label(b, f);
        assert_eq!(l(Button::Sort, &sort(SortKey::Date, false)), "Newest ↓");
        assert_eq!(l(Button::Sort, &sort(SortKey::Date, true)), "Oldest ↑");
        assert_eq!(l(Button::Sort, &sort(SortKey::Size, false)), "Largest ↓");
        assert_eq!(l(Button::Sort, &sort(SortKey::Name, true)), "Name Z–A");
        let created = date_filter(DateRange::Last7, DateField::Created);
        assert_eq!(l(Button::Date, &created), "Created: Last 7 days");
        let created_any = date_filter(DateRange::Any, DateField::Created);
        assert_eq!(l(Button::Date, &created_any), "Created: Any time");
        assert!(created_any.is_default());
        let custom = date_filter(
            DateRange::Custom {
                from: Some(ymd(2026, 3, 12)),
                to: Some(ymd(2026, 4, 4)),
            },
            DateField::Modified,
        );
        assert_eq!(l(Button::Date, &custom), "12 Mar – 4 Apr");
        let mut f = Filters::default();
        assert_eq!(l(Button::Where, &f), "Everywhere");
        f.where_ = Where::Folder(PathBuf::from("/a/Projects"));
        assert_eq!(l(Button::Where, &f), "Projects");
        f.kind = KindFilter::Is(FileKind::TextCode);
        assert_eq!(l(Button::Kind, &f), "Text & Code");
        assert!(f.any_filter() && !f.is_default());
        assert!(!sort(SortKey::Name, false).any_filter());
    }
}
