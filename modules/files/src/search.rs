//! Search over the index: names matched with the core's matcher (so layouts and scripts work
//! as for apps), ranked with the module's own signals.
//!
//! Every name carries a 64-bit set of its characters (and one of its transliteration
//! skeleton's). A name is scored only when its set holds every letter and digit of the query,
//! of one of the query's layout readings, or (in the skeleton set) of the query's skeleton.
//! Fuzzy matching needs each of those characters somewhere in the text, so the check never
//! drops a match. The scan runs on every core, one matcher per thread.

use std::borrow::Cow;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use nucleo_matcher::chars::{graphemes, normalize, to_lower_case};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use tomakast_core::{
    Matcher, Pattern, ReadingKind, Scripts, TextKeys, is_hidden_char, skeleton, skeleton_alts,
};

use crate::filter::{
    Admit, Clock, DateField, Filters, Sort, SortKey, Where, Words, admits, natural_cmp_keys,
    natural_key_into, strict_match, strict_match_each,
};
use crate::icloud::CloudRoot;
use crate::index::{Entry, EntryId, FileIndex, NO_TIME};
use crate::names::{Places, composed, display_name, slashed};
use crate::shown_as_file;

/// What lifts a result besides its match.
pub struct Signals<'a> {
    /// Paths opened through the launcher, as the module records them.
    pub opened: &'a HashMap<PathBuf, Opened>,
    /// Paths in KDE's recently-used.xbel (Linux), else empty.
    pub recent: &'a HashSet<PathBuf>,
    /// What the parent part of a query (`proj/read`) is matched against: the folder as
    /// subtitles show it (`~/x`, `iCloud Drive › Work`).
    pub places: &'a Places,
    /// Seconds since the Unix epoch.
    pub now: i64,
}

/// How often and when a path was last opened through the launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Opened {
    pub count: u32,
    pub last: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: EntryId,
    /// The match score scaled by the signals (see [`ranked`]); only for ordering the module's
    /// own results, not on the scale of match scores.
    pub score: u32,
}

const DAY: i64 = 86_400;
/// Opened through the launcher: the strongest lift, more with each open (up to
/// `OPENED_MAX_COUNT`) and with a recent last open.
const OPENED_BONUS: u32 = 60;
const OPENED_PER_OPEN: u32 = 6;
const OPENED_MAX_COUNT: u32 = 10;
const OPENED_RECENCY: [(i64, u32); 3] = [(DAY, 30), (7 * DAY, 20), (30 * DAY, 10)];
/// In KDE's recently used list.
const RECENT_LIST_BONUS: u32 = 40;
/// Modified lately.
const MODIFIED_RECENCY: [(i64, u32); 4] = [(DAY, 20), (7 * DAY, 14), (30 * DAY, 8), (365 * DAY, 3)];
/// Shallower: this much at depth 0, one less per level.
const DEPTH_BONUS: u32 = 10;
/// The parent part of a `proj/read` query adds this share of its score.
const PARENT_SHARE: u32 = 4;
/// Lifts scale the match score: each point of lift adds 1/`LIFT_SCALE` of it. All lifts
/// together (at most about 220) add up to about half, so they order comparable matches and
/// let habit win among them, but never lift a scattered match over a clearly better name.
const LIFT_SCALE: u32 = 400;
/// Entries per parallel task.
const CHUNK: usize = 2048;

thread_local! {
    static MATCHER: RefCell<Matcher> = RefCell::new(Matcher::new());
    /// The skeletons of the name the strict match is reading.
    static SKELETONS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Keys that hold nothing: what a name's keys amount to when the query cannot use them.
static NO_KEYS: LazyLock<TextKeys> = LazyLock::new(|| TextKeys::new(""));

/// The match data of one name, kept in the index.
#[derive(Default)]
pub(crate) struct NameKeys {
    /// The characters of the name, as the matcher compares them.
    name_mask: u64,
    /// The characters of the name's transliteration skeletons; all bits for a name in
    /// several scripts.
    skel_mask: u64,
    scripts: Scripts,
}

impl NameKeys {
    /// The keys, and the core's keys when the name has a script other than Latin (the index
    /// keeps those aside). A Latin name's core keys matter only to a query in another script
    /// and are rebuilt for the names such a query reaches.
    pub(crate) fn new(name: &OsStr) -> (NameKeys, Option<TextKeys>) {
        let text = match_text(name);
        let scripts = Scripts::of(&text);
        let skel_mask = if scripts == Scripts::default() {
            0
        } else if scripts.single().is_some() {
            skeleton_alts(&text)
                .iter()
                .fold(haystack_mask(&skeleton(&text)), |m, a| m | haystack_mask(a))
        } else {
            u64::MAX
        };
        let text_keys = (scripts != Scripts::default() && scripts != Scripts::LATIN)
            .then(|| TextKeys::new(&text));
        let keys = NameKeys {
            name_mask: haystack_mask(&text),
            skel_mask,
            scripts,
        };
        (keys, text_keys)
    }

    pub(crate) fn scripts(&self) -> Scripts {
        self.scripts
    }
}

/// The text a name is matched as: its display name in composed form, borrowed when the name
/// is clean and already composed.
fn match_text(name: &OsStr) -> Cow<'_, str> {
    match name.to_str() {
        Some(s) if !s.chars().any(is_hidden_char) => composed(s),
        _ => Cow::Owned(composed(&display_name(name)).into_owned()),
    }
}

/// One bit per letter and digit, the rest folded into the remaining 28 bits.
fn bit(c: char) -> u64 {
    let i = match c {
        'a'..='z' => c as u32 - 'a' as u32,
        '0'..='9' => 26 + (c as u32 - '0' as u32),
        _ => 36 + c as u32 % 28,
    };
    1 << i
}

/// Every character of a text as the matcher may compare it: lowercased, and lowercased after
/// the Latin normalization (on unless the query holds a character it would change).
fn haystack_mask(text: &str) -> u64 {
    text.chars().fold(0, |m, c| {
        m | bit(to_lower_case(c)) | bit(to_lower_case(normalize(c)))
    })
}

/// The characters a match must contain: the letters and digits of the pattern as the matcher
/// keeps them (lowercased, the first of each grapheme). Punctuation and spaces are left out,
/// since whitespace splits words and `\ ` escapes a space.
fn needle_mask(text: &str) -> u64 {
    graphemes(text)
        .filter(|c| c.is_alphanumeric())
        .fold(0, |m, c| m | bit(to_lower_case(c)))
}

/// A parsed query with the characters each of its readings needs.
struct Query {
    pattern: Pattern,
    typed: u64,
    layouts: Vec<(Scripts, u64)>,
    layout_scripts: Scripts,
    /// The query's script and the characters of its skeleton.
    skeleton: Option<(Scripts, u64)>,
}

impl Query {
    fn new(text: &str, scripts: Scripts, m: &mut Matcher) -> Query {
        let pattern = Pattern::across(text, scripts, m);
        let layouts: Vec<(Scripts, u64)> = pattern
            .readings()
            .iter()
            .filter(|r| r.kind == ReadingKind::Layout)
            .map(|r| (r.script, needle_mask(&r.text)))
            .collect();
        let layout_scripts = layouts
            .iter()
            .fold(Scripts::default(), |acc, (s, _)| acc.union(*s));
        // The core reads a skeleton only for a query in one script.
        let skeleton = Scripts::of(text)
            .single()
            .map(|script| (script, needle_mask(&skeleton(text))));
        Query {
            typed: needle_mask(text),
            pattern,
            layouts,
            layout_scripts,
            skeleton,
        }
    }

    /// Whether some reading of the query may match the name: false only when none can.
    fn reaches(&self, k: &NameKeys) -> bool {
        let covers = |need: u64, have: u64| need & !have == 0;
        covers(self.typed, k.name_mask)
            || self
                .layouts
                .iter()
                .any(|(s, need)| k.scripts.contains(*s) && covers(*need, k.name_mask))
            || self.skeleton.is_some_and(|(script, need)| {
                k.scripts.union(script) != script && covers(need, k.skel_mask)
            })
    }

    /// Whether the name's keys can change its score: a layout reading in the name's script,
    /// or a skeleton the name may have in another script.
    fn needs_keys(&self, k: &NameKeys) -> bool {
        k.scripts.contains(self.layout_scripts)
            || self
                .skeleton
                .is_some_and(|(script, _)| k.scripts.union(script) != script)
    }

    /// `kept` are the core keys the index keeps for the name, if any.
    fn score<'k>(
        &self,
        m: &mut Matcher,
        text: &str,
        k: &NameKeys,
        kept: impl FnOnce() -> Option<&'k TextKeys>,
    ) -> Option<u32> {
        if !self.needs_keys(k) {
            return m.score_text(&self.pattern, text, &NO_KEYS);
        }
        match kept() {
            Some(keys) => m.score_text(&self.pattern, text, keys),
            None => m.score_text(&self.pattern, text, &TextKeys::new(text)),
        }
    }
}

/// `proj/read`: the part before the last separator (when it holds more than spaces) and the
/// part after it.
fn split(query: &str) -> (Option<&str>, &str) {
    let is_sep = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    match query.rfind(is_sep) {
        Some(i) => {
            let parent = &query[..i];
            let parent = (!parent.trim().is_empty()).then_some(parent);
            (parent, &query[i + 1..])
        }
        None => (None, query),
    }
}

/// The best `limit` entries whose name matches `query`, best first. A blank query lists
/// [`recent`].
pub fn search(index: &FileIndex, query: &str, limit: usize, signals: &Signals) -> Vec<Found> {
    run(index, query, limit, signals, None)
}

/// Where a search looks: an entry's path must lie under one of `prefixes` (any, when there are
/// none) and under none of `exclude`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Scope {
    prefixes: Vec<PathBuf>,
    exclude: Vec<PathBuf>,
    /// Nothing lies in it (iCloud with no iCloud roots).
    nothing: bool,
    /// The one folder searched in (Home, a root, a chosen folder): not among its own results.
    /// iCloud has none: its app folders are roots of their own, and still folders in it.
    top: Option<PathBuf>,
}

impl Scope {
    /// The scope of a `Where`. Everywhere is empty (no test); Home is the home folder minus the
    /// iCloud roots; iCloud is the iCloud roots, and with none it holds nothing. A root or a
    /// chosen folder carries its path.
    pub(crate) fn of(where_: &Where, cloud: &[CloudRoot], home: &Path) -> Scope {
        let cloud_paths = || cloud.iter().map(|r| r.path.clone()).collect();
        match where_ {
            Where::Everywhere => Scope::default(),
            Where::Home => Scope {
                prefixes: vec![home.to_path_buf()],
                exclude: cloud_paths(),
                nothing: false,
                top: Some(home.to_path_buf()),
            },
            Where::ICloud => Scope {
                prefixes: cloud_paths(),
                exclude: Vec::new(),
                nothing: cloud.is_empty(),
                top: None,
            },
            Where::Root(p) | Where::Folder(p) => Scope {
                prefixes: vec![p.clone()],
                exclude: Vec::new(),
                nothing: false,
                top: Some(p.clone()),
            },
        }
    }

    /// A scope nothing lies in.
    pub(crate) fn nothing() -> Scope {
        Scope {
            nothing: true,
            ..Scope::default()
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.prefixes.is_empty() && self.exclude.is_empty() && !self.nothing
    }

    /// Where each folder of `index` lies, worked out once per search: an entry is then tested
    /// by its folder's id, with no path built.
    fn resolve(&self, index: &FileIndex) -> InScope {
        let ids = |paths: &[PathBuf]| -> Vec<EntryId> {
            paths.iter().filter_map(|p| index.id_of(p)).collect()
        };
        let mut scope = InScope {
            nothing: self.nothing,
            top: self.top.as_deref().and_then(|p| index.id_of(p)),
            prefixes: ids(&self.prefixes),
            exclude: ids(&self.exclude),
            folders: Vec::new(),
        };
        if self.nothing {
            return scope;
        }
        let entries = index.entries();
        let mut folders = vec![UNKNOWN; entries.len()];
        let mut chain = Vec::new();
        for (id, e) in entries.iter().enumerate() {
            // Folders, and a root that is a file.
            if !e.alive || (!e.is_dir && e.parent().is_some()) || folders[id] != UNKNOWN {
                continue;
            }
            // Up to a folder already placed or a root, then down again.
            let mut cur = id as EntryId;
            let mut above = loop {
                chain.push(cur);
                match entries[cur as usize].parent() {
                    Some(p) if folders[p as usize] != UNKNOWN => break folders[p as usize],
                    Some(p) => cur = p,
                    None => {
                        let path = index.path(cur);
                        let under = |ps: &[PathBuf]| ps.iter().any(|p| path.starts_with(p));
                        chain.pop();
                        let mut state = 0;
                        if self.prefixes.is_empty() || under(&self.prefixes) {
                            state |= UNDER_PREFIX;
                        }
                        if under(&self.exclude) {
                            state |= UNDER_EXCLUDE;
                        }
                        folders[cur as usize] = state;
                        break state;
                    }
                }
            };
            while let Some(f) = chain.pop() {
                above = scope.own(f, above);
                folders[f as usize] = above;
            }
        }
        scope.folders = folders;
        scope
    }
}

/// A folder's place is not worked out yet.
const UNKNOWN: u8 = u8::MAX;
/// At or under one of the scope's prefixes (every folder, when there are none).
const UNDER_PREFIX: u8 = 1;
/// At or under one of the folders the scope leaves out.
const UNDER_EXCLUDE: u8 = 2;

/// A [`Scope`] resolved against one index.
struct InScope {
    nothing: bool,
    /// The folder searched in.
    top: Option<EntryId>,
    /// The indexed ones among the prefixes and the folders left out; one above every root
    /// is told by the root's path.
    prefixes: Vec<EntryId>,
    exclude: Vec<EntryId>,
    /// By id, where each folder lies ([`UNDER_PREFIX`], [`UNDER_EXCLUDE`]).
    folders: Vec<u8>,
}

impl InScope {
    /// The place of entry `id` in a folder placed at `above`.
    fn own(&self, id: EntryId, above: u8) -> u8 {
        let mut state = above;
        if self.prefixes.contains(&id) {
            state |= UNDER_PREFIX;
        }
        if self.exclude.contains(&id) {
            state |= UNDER_EXCLUDE;
        }
        state
    }

    /// Whether entry `id` lies in the scope; the folder searched in does not (a search in
    /// `docs` lists what is in it, not `docs`).
    fn contains(&self, id: EntryId, e: &Entry) -> bool {
        if self.nothing || self.top == Some(id) {
            return false;
        }
        let state = match e.parent() {
            Some(p) => self.own(id, self.folders[p as usize]),
            None => self.folders[id as usize],
        };
        state == UNDER_PREFIX
    }
}

/// Whether a folder with an extension is a package: it reads the disk.
pub(crate) type PackageTest<'a> = &'a (dyn Fn(&FileIndex, EntryId, &Entry) -> bool + Sync);

/// The package test of the index: the one the display uses.
fn is_package(index: &FileIndex, id: EntryId, e: &Entry) -> bool {
    shown_as_file(&index.path(id), true, e.cloud)
}

/// The filters and sort of a search, ready for the scan.
struct Ctx<'a> {
    /// The filters without Where (that is the scope's), so testing an entry clones nothing.
    filters: Filters,
    scope: &'a Scope,
    clock: &'a Clock,
    sort: Sort,
    /// The date a date sort reads: the Modified/Created switch as set.
    date_field: DateField,
    package: PackageTest<'a>,
}

impl Ctx<'_> {
    /// What the kind, date and size filters (and a size sort's leaving out of folders and
    /// packages) say of the entry.
    fn admits(&self, index: &FileIndex, id: EntryId, e: &Entry) -> Admit {
        if self.sort.key == SortKey::Size && e.is_dir {
            return Admit::No;
        }
        admits(&self.filters, &index.entry(id), self.clock)
    }
}

/// The words of a query as the strict text match reads them, one set per reading.
struct Strict {
    typed: Words,
    layouts: Vec<(Scripts, Words)>,
    skeleton: Option<(Scripts, Words)>,
}

impl Strict {
    /// `at_slash`: a parent part, whose words split at `/` too.
    fn new(text: &str, q: &Query, at_slash: bool) -> Strict {
        Strict {
            typed: Words::new(text, at_slash),
            layouts: q
                .pattern
                .readings()
                .iter()
                .filter(|r| r.kind == ReadingKind::Layout)
                .map(|r| (r.script, Words::new(&r.text, at_slash)))
                .collect(),
            skeleton: q
                .skeleton
                .map(|(script, _)| (script, Words::new(&skeleton(text), at_slash))),
        }
    }

    /// Whether some reading of the query is found in `text`, whose scripts are `scripts`.
    /// The cheaper readings go first. The skeletons of the text are read from `kept` (the
    /// keys the index keeps for a name in a script other than Latin), else made, only when
    /// the others fail.
    fn matches<'k>(
        &self,
        text: &str,
        scripts: Scripts,
        kept: impl FnOnce() -> Option<&'k TextKeys>,
    ) -> bool {
        strict_match(&self.typed, text)
            || self
                .layouts
                .iter()
                .any(|(s, words)| scripts.contains(*s) && strict_match(words, text))
            || self.skeleton.as_ref().is_some_and(|(script, words)| {
                scripts.union(*script) != *script
                    && match kept() {
                        Some(keys) => SKELETONS.with_borrow_mut(|texts| {
                            texts.clear();
                            texts.extend(keys.skeletons().map(|s| s.chars().collect::<String>()));
                            strict_match_each(words, texts)
                        }),
                        None => {
                            strict_match(words, &skeleton(text))
                                || skeleton_alts(text).iter().any(|a| strict_match(words, a))
                        }
                    }
            })
    }
}

/// A candidate: what it is ordered by, then its relevance, then its id.
#[derive(Clone)]
struct Hit {
    key: i64,
    rel: u32,
    id: EntryId,
    /// Under a Name sort, the name as `natural_cmp_keys` compares it; else empty.
    name: Vec<char>,
}

/// The `limit` first of `hits` in `order`; sorted.
fn pick(mut hits: Vec<Hit>, limit: usize, order: impl Fn(&Hit, &Hit) -> Ordering) -> Vec<Hit> {
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit - 1, &order);
        hits.truncate(limit);
    }
    hits.sort_unstable_by(order);
    hits
}

/// Like [`search`], with the filters and sort of the Search Files screen. Under Relevance the
/// text is matched as `search` does; under another sort every word must be found in the name
/// (see [`strict_match`]) and rows are ordered by the sort, ties by relevance. With the
/// default filters it is `search`.
pub(crate) fn search_with(
    index: &FileIndex,
    query: &str,
    filters: &Filters,
    limit: usize,
    signals: &Signals,
    scope: &Scope,
    clock: &Clock,
) -> Vec<Found> {
    search_scoped(
        index,
        query,
        filters,
        limit,
        signals,
        scope,
        clock,
        &is_package,
    )
}

/// [`search_with`] with the package test given.
#[allow(clippy::too_many_arguments)]
fn search_scoped(
    index: &FileIndex,
    query: &str,
    filters: &Filters,
    limit: usize,
    signals: &Signals,
    scope: &Scope,
    clock: &Clock,
    package: PackageTest,
) -> Vec<Found> {
    if filters.is_default() && scope.is_empty() {
        return search(index, query, limit, signals);
    }
    let blank = {
        let (parent, name) = split(query);
        parent.is_none() && name.trim().is_empty()
    };
    // An empty field under Relevance lists the newest.
    let sort = match filters.sort {
        Sort {
            key: SortKey::Relevance,
            ..
        } if blank => Sort {
            key: SortKey::Date,
            reversed: false,
        },
        s => s,
    };
    let ctx = Ctx {
        filters: Filters {
            where_: Where::Everywhere,
            ..filters.clone()
        },
        scope,
        clock,
        sort,
        date_field: filters.date.field,
        package,
    };
    run(index, query, limit, signals, Some(&ctx))
}

fn run(
    index: &FileIndex,
    query: &str,
    limit: usize,
    signals: &Signals,
    ctx: Option<&Ctx>,
) -> Vec<Found> {
    if limit == 0 {
        return Vec::new();
    }
    let query = composed(query);
    let (parent_part, name_part) = split(&query);
    let blank = parent_part.is_none() && name_part.trim().is_empty();
    if blank && ctx.is_none() {
        return recent(index, limit, signals);
    }
    let scripts = index.scripts();
    let (name_q, parent_q) = MATCHER.with_borrow_mut(|m| {
        let name_q = (!blank).then(|| Query::new(name_part, scripts, m));
        let parent_q = parent_part.map(|p| Query::new(p, scripts, m));
        (name_q, parent_q)
    });
    let sort = ctx.map_or(Sort::default(), |c| c.sort);
    let strict = (!blank && sort.key != SortKey::Relevance)
        .then(|| name_q.as_ref().map(|q| Strict::new(name_part, q, false)))
        .flatten();
    // The parent part reads as the name does, its words split at `/` too.
    let parent_strict = strict
        .as_ref()
        .and(parent_part.zip(parent_q.as_ref()))
        .map(|(p, q)| Strict::new(p, q, true));
    let lifts = if blank {
        HashMap::new()
    } else {
        lifts(index, signals)
    };
    // The natural order of two names, in the sort's direction.
    let natural = |a: &Hit, b: &Hit| {
        let ord = natural_cmp_keys(&a.name, &b.name);
        if sort.reversed { ord.reverse() } else { ord }
    };
    // Name needs the names, so its order reads them from the index.
    let order = |a: &Hit, b: &Hit| {
        if sort.key != SortKey::Name {
            return by_key(a, b);
        }
        let entry = |h: &Hit| &index.entries()[h.id as usize];
        natural(a, b)
            .then(b.rel.cmp(&a.rel))
            .then_with(|| index.name(entry(a)).cmp(index.name(entry(b))))
            .then(a.id.cmp(&b.id))
    };
    // Whether `name` comes after `last` under a Name sort, told from their letters up to
    // where they first differ, without making `name`'s key. `false` when that cannot tell:
    // a digit comes first (digit runs compare as numbers) or one is the start of the other.
    let after_by_letters = |name: &str, last: &Hit| {
        let mut mine = name.chars().flat_map(char::to_lowercase);
        for &l in &last.name {
            let Some(c) = mine.next() else {
                return false;
            };
            if c.is_ascii_digit() || l.is_ascii_digit() {
                return false;
            }
            if c != l {
                let ord = c.cmp(&l);
                return (if sort.reversed { ord.reverse() } else { ord }) == Ordering::Greater;
            }
        }
        false
    };
    let in_scope = ctx
        .filter(|cx| !cx.scope.is_empty())
        .map(|cx| cx.scope.resolve(index));
    // Under a sort the relevance only breaks ties: it is worked out for the rows that may be
    // kept, not for every match. The parent part counts nothing there (it only filters).
    let deferred = strict.is_some();
    let relevance = |m: &mut Matcher, id: EntryId, e: &Entry| -> u32 {
        let score = name_q.as_ref().map_or(0, |q| {
            let text = match_text(index.name(e));
            q.score(m, &text, &e.keys, || index.text_keys(id))
                .unwrap_or(0)
        });
        ranked(score, lift(e, id, &lifts, signals.now))
    };
    let hits: Vec<Hit> = index
        .entries()
        .par_chunks(CHUNK)
        .enumerate()
        .map(|(c, chunk)| {
            MATCHER.with_borrow_mut(|m| {
                let mut parents: HashMap<EntryId, Option<u32>> = HashMap::new();
                let mut out = Vec::new();
                // Under Name the chunk keeps its best `limit` as it goes, when that is fewer
                // than it holds: most names are passed over after one comparison.
                let bounded = limit < chunk.len();
                let mut spare: Vec<char> = Vec::new();
                for (i, e) in chunk.iter().enumerate() {
                    if !e.alive {
                        continue;
                    }
                    let id = (c * CHUNK + i) as EntryId;
                    // Whether it must be a package (or not), asked once its name matched.
                    let package = match ctx.map(|cx| cx.admits(index, id, e)) {
                        Some(Admit::No) => continue,
                        Some(Admit::IfPackage(want)) => Some(want),
                        Some(Admit::Yes) | None => None,
                    };
                    if name_q.as_ref().is_some_and(|q| !q.reaches(&e.keys)) {
                        continue;
                    }
                    let text = name_q.as_ref().map(|_| match_text(index.name(e)));
                    if let (Some(st), Some(text)) = (&strict, &text)
                        && !st.matches(text, e.keys.scripts(), || index.text_keys(id))
                    {
                        continue;
                    }
                    let mut score = 0;
                    if let (Some(q), Some(text), false) = (&name_q, &text, deferred) {
                        let kept = || index.text_keys(id);
                        match q.score(m, text, &e.keys, kept) {
                            Some(s) => score = s,
                            None => continue,
                        }
                    }
                    let parent_of = |m: &mut Matcher| match (&parent_strict, &parent_q) {
                        (Some(st), _) => {
                            let text = parent_text(index, id, signals.places);
                            st.matches(&text, Scripts::of(&text), || None).then_some(0)
                        }
                        (None, Some(pq)) => parent_score(m, &pq.pattern, index, id, signals.places),
                        (None, None) => Some(0),
                    };
                    if parent_q.is_some() {
                        let s = match e.parent() {
                            Some(p) => *parents.entry(p).or_insert_with(|| parent_of(m)),
                            None => parent_of(m),
                        };
                        let Some(s) = s else { continue };
                        score += s / PARENT_SHARE;
                    }
                    if let (Some(want), Some(cx)) = (package, ctx)
                        && (cx.package)(index, id, e) != want
                    {
                        continue;
                    }
                    if in_scope.as_ref().is_some_and(|s| !s.contains(id, e)) {
                        continue;
                    }
                    let rel = if blank || deferred {
                        0
                    } else {
                        ranked(score, lift(e, id, &lifts, signals.now))
                    };
                    let key = match sort.key {
                        SortKey::Relevance => i64::from(rel),
                        SortKey::Name => 0,
                        SortKey::Date => {
                            let t = match ctx.map(|cx| cx.date_field) {
                                Some(DateField::Created) => e.created,
                                _ => e.mtime,
                            };
                            // No creation time sorts last in both directions.
                            if t == NO_TIME {
                                i64::MIN
                            } else if sort.reversed {
                                !t
                            } else {
                                t
                            }
                        }
                        SortKey::Size => {
                            let n = e.size.min(i64::MAX as u64) as i64;
                            if sort.reversed { !n } else { n }
                        }
                    };
                    let rel = if sort.key == SortKey::Relevance {
                        0
                    } else {
                        rel
                    };
                    let mut hit = Hit {
                        key,
                        rel,
                        id,
                        name: Vec::new(),
                    };
                    if sort.key == SortKey::Name {
                        let shown = match &text {
                            Some(text) => Cow::Borrowed(text.as_ref()),
                            None => match_text(index.name(e)),
                        };
                        // A full chunk passes over a name its letters put after its last
                        // row's, before making its key.
                        if bounded
                            && out.len() == limit
                            && out
                                .last()
                                .is_some_and(|last| after_by_letters(&shown, last))
                        {
                            continue;
                        }
                        // Made in a spare buffer: only a row that is kept keeps its key.
                        hit.name = std::mem::take(&mut spare);
                        natural_key_into(&shown, &mut hit.name);
                        if bounded {
                            // `out` stays sorted and at most `limit` long, its rows' relevance
                            // known. A name equal to the last one's needs its own to compare.
                            let last = out.last().filter(|_| out.len() == limit);
                            let past = last.map(|last| natural(&hit, last));
                            if past == Some(Ordering::Greater) {
                                spare = hit.name;
                                continue;
                            }
                            if deferred {
                                hit.rel = relevance(m, id, e);
                            }
                            if past == Some(Ordering::Equal)
                                && last.is_some_and(|last| order(&hit, last) != Ordering::Less)
                            {
                                spare = hit.name;
                                continue;
                            }
                            let at = out.partition_point(|h| order(h, &hit) == Ordering::Less);
                            out.insert(at, hit);
                            if out.len() > limit {
                                spare = out.pop().map(|h| h.name).unwrap_or_default();
                            }
                            continue;
                        }
                    }
                    out.push(hit);
                }
                if deferred && !(bounded && sort.key == SortKey::Name) {
                    // Only the rows the key may keep need their relevance: those up to the
                    // `limit`-th key, and every row whose key equals it.
                    let entries = index.entries();
                    let mut keep =
                        |h: &mut Hit| h.rel = relevance(m, h.id, &entries[h.id as usize]);
                    if sort.key == SortKey::Name {
                        out.iter_mut().for_each(&mut keep);
                    } else {
                        if out.len() > limit {
                            out.select_nth_unstable_by(limit - 1, |a, b| b.key.cmp(&a.key));
                            let edge = out[limit - 1].key;
                            out.retain(|h| h.key >= edge);
                        }
                        out.iter_mut().for_each(&mut keep);
                    }
                }
                pick(out, limit, order)
            })
        })
        // Each chunk's rows are sorted: two are merged as far as the limit.
        .reduce(Vec::new, |a, b| merge(a, b, limit, order));
    if sort.key == SortKey::Relevance {
        return hits
            .into_iter()
            .map(|h| Found {
                id: h.id,
                score: h.key as u32,
            })
            .collect();
    }
    let n = hits.len() as u32;
    hits.into_iter()
        .enumerate()
        .map(|(i, h)| Found {
            id: h.id,
            score: n - i as u32,
        })
        .collect()
}

/// The first `limit` of two sorted lists of hits, sorted, in `order`.
fn merge(
    a: Vec<Hit>,
    b: Vec<Hit>,
    limit: usize,
    order: impl Fn(&Hit, &Hit) -> Ordering,
) -> Vec<Hit> {
    let mut out = Vec::with_capacity(limit.min(a.len() + b.len()));
    let (mut a, mut b) = (a.into_iter().peekable(), b.into_iter().peekable());
    while out.len() < limit {
        let next = match (a.peek(), b.peek()) {
            (Some(x), Some(y)) if order(x, y) == Ordering::Greater => b.next(),
            (Some(_), _) => a.next(),
            (None, _) => b.next(),
        };
        let Some(hit) = next else { break };
        out.push(hit);
    }
    out
}

/// Key first (bigger leads), then relevance, then the lower id.
fn by_key(a: &Hit, b: &Hit) -> Ordering {
    b.key
        .cmp(&a.key)
        .then(b.rel.cmp(&a.rel))
        .then(a.id.cmp(&b.id))
}

/// The score of the folder an entry lies in, shown as in subtitles (`~/x/y`, `iCloud Drive ›
/// Work` read as `iCloud Drive/Work`).
fn parent_score(
    m: &mut Matcher,
    pattern: &Pattern,
    index: &FileIndex,
    id: EntryId,
    places: &Places,
) -> Option<u32> {
    let text = parent_text(index, id, places);
    m.score_text(pattern, &text, &TextKeys::new(&text))
}

/// The folder an entry lies in as the parent part of a query reads it: shown as in subtitles,
/// ` › ` read as `/`, composed.
fn parent_text(index: &FileIndex, id: EntryId, places: &Places) -> String {
    let shown = places.shown_parent(&index.path(id));
    composed(&slashed(&shown)).into_owned()
}

/// The `limit` highest by score, then by id; sorted.
fn best<K: Ord + Copy>(mut hits: Vec<(K, EntryId)>, limit: usize) -> Vec<(K, EntryId)> {
    let order = |a: &(K, EntryId), b: &(K, EntryId)| b.0.cmp(&a.0).then(a.1.cmp(&b.1));
    if hits.len() > limit {
        hits.select_nth_unstable_by(limit - 1, order);
        hits.truncate(limit);
    }
    hits.sort_unstable_by(order);
    hits
}

/// The lifts of the opened and recently listed entries, by id.
fn lifts(index: &FileIndex, signals: &Signals) -> HashMap<EntryId, u32> {
    let mut lifts: HashMap<EntryId, u32> = HashMap::new();
    for (path, opened) in signals.opened {
        if let Some(id) = index.id_of(path) {
            let count = opened.count.min(OPENED_MAX_COUNT);
            *lifts.entry(id).or_default() += OPENED_BONUS
                + OPENED_PER_OPEN * count
                + age_bonus(signals.now - opened.last, &OPENED_RECENCY);
        }
    }
    for path in signals.recent {
        if let Some(id) = index.id_of(path) {
            *lifts.entry(id).or_default() += RECENT_LIST_BONUS;
        }
    }
    lifts
}

/// The ranking score of a match: the match score grown by its lifts, in proportion. One is
/// added so a blank name part (`proj/`, score 0) is still ordered by its lifts.
fn ranked(score: u32, lift: u32) -> u32 {
    (score + 1).saturating_mul(LIFT_SCALE + lift)
}

fn lift(e: &Entry, id: EntryId, lifts: &HashMap<EntryId, u32>, now: i64) -> u32 {
    let listed = if lifts.is_empty() {
        0
    } else {
        lifts.get(&id).copied().unwrap_or(0)
    };
    listed
        + age_bonus(now - e.mtime, &MODIFIED_RECENCY)
        + DEPTH_BONUS.saturating_sub(u32::from(e.depth))
}

/// The bonus of the first step the age (seconds, a future time counting as now) is within.
fn age_bonus(age: i64, steps: &[(i64, u32)]) -> u32 {
    steps
        .iter()
        .find(|(within, _)| age <= *within)
        .map_or(0, |(_, bonus)| *bonus)
}

/// The empty-query list: entries opened through the launcher (latest open first), then those
/// in KDE's recent list (latest modified first), then the latest modified files.
pub fn recent(index: &FileIndex, limit: usize, signals: &Signals) -> Vec<Found> {
    if limit == 0 {
        return Vec::new();
    }
    let mut seen: HashSet<EntryId> = HashSet::new();
    let mut ids: Vec<EntryId> = Vec::new();
    let mut take = |ranked: Vec<(i64, EntryId)>, ids: &mut Vec<EntryId>| {
        for (_, id) in best(ranked, usize::MAX) {
            if ids.len() < limit && seen.insert(id) {
                ids.push(id);
            }
        }
    };
    let opened = signals
        .opened
        .iter()
        .filter_map(|(path, o)| Some((o.last, index.id_of(path)?)))
        .collect();
    take(opened, &mut ids);
    let listed = signals
        .recent
        .iter()
        .filter_map(|path| {
            let id = index.id_of(path)?;
            Some((index.entry(id).mtime, id))
        })
        .collect();
    take(listed, &mut ids);
    if ids.len() < limit {
        // Enough newest files to fill the list after skipping those already listed.
        let want = limit.saturating_add(ids.len());
        let newest: Vec<(i64, EntryId)> = index
            .entries()
            .par_chunks(CHUNK)
            .enumerate()
            .flat_map_iter(|(c, chunk)| {
                let files = chunk
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| e.alive && !e.is_dir)
                    .map(|(i, e)| (e.mtime, (c * CHUNK + i) as EntryId))
                    .collect();
                best(files, want)
            })
            .collect();
        take(best(newest, want), &mut ids);
    }
    let n = ids.len() as u32;
    ids.into_iter()
        .enumerate()
        .map(|(i, id)| Found {
            id,
            score: n - i as u32,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icloud::CloudRoot;
    use crate::names::display_name;
    use crate::rules::{Coverage, Rules};
    use std::fs;
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};
    use tomakast_core::{Matcher, Pattern, Scripts, TextKeys};

    const NOW: i64 = 1_800_000_000;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    /// Creates the file with the given modification time (seconds since the epoch).
    fn touch_at(p: &Path, mtime: i64) {
        touch(p);
        let f = fs::File::options().write(true).open(p).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs(mtime as u64))
            .unwrap();
    }

    fn rules_for(root: &Path) -> Rules {
        let c = Coverage {
            roots: vec![root.to_str().unwrap().to_string()],
            exclude: vec![],
            hidden: false,
            gitignore: true,
            global_ignore: false,
            cloud: Vec::new(),
        };
        Rules::new(&c, Path::new("/nonexistent-home"))
    }

    fn index_of(root: &Path) -> FileIndex {
        FileIndex::walk(&rules_for(root))
    }

    struct Sig {
        opened: HashMap<PathBuf, Opened>,
        recent: HashSet<PathBuf>,
        places: Places,
    }

    impl Sig {
        fn new(home: &Path) -> Sig {
            Sig {
                opened: HashMap::new(),
                recent: HashSet::new(),
                places: Places {
                    home: home.to_path_buf(),
                    cloud: Vec::new(),
                },
            }
        }

        fn get(&self) -> Signals<'_> {
            Signals {
                opened: &self.opened,
                recent: &self.recent,
                places: &self.places,
                now: NOW,
            }
        }
    }

    fn paths(idx: &FileIndex, found: &[Found]) -> Vec<PathBuf> {
        found.iter().map(|f| idx.path(f.id)).collect()
    }

    fn top(idx: &FileIndex, query: &str, sig: &Sig) -> PathBuf {
        let found = search(idx, query, 10, &sig.get());
        assert!(!found.is_empty(), "nothing for {query:?}");
        idx.path(found[0].id)
    }

    #[test]
    fn finds_by_fuzzy_name() {
        let tmp = crate::tempdir();
        touch(&tmp.path().join("proj/src/main.rs"));
        touch(&tmp.path().join("notes.md"));
        touch(&tmp.path().join("a.txt"));
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        assert_eq!(top(&idx, "mnrs", &sig), tmp.path().join("proj/src/main.rs"));
        assert!(search(&idx, "zzzqx", 10, &sig.get()).is_empty());
    }

    #[test]
    fn finds_across_layouts_and_scripts() {
        let tmp = crate::tempdir();
        touch(&tmp.path().join("fire.txt"));
        touch(&tmp.path().join("Отчёт.pdf"));
        touch(&tmp.path().join("other.txt"));
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        assert_eq!(top(&idx, "ашку", &sig), tmp.path().join("fire.txt"));
        assert_eq!(top(&idx, "otchet", &sig), tmp.path().join("Отчёт.pdf"));
    }

    #[test]
    fn separator_matches_the_parent() {
        let tmp = crate::tempdir();
        touch(&tmp.path().join("proj/x/README.md"));
        touch(&tmp.path().join("other/README.md"));
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        let found = paths(&idx, &search(&idx, "proj/read", 10, &sig.get()));
        assert_eq!(found, vec![tmp.path().join("proj/x/README.md")]);
        // Without the separator both match.
        assert_eq!(search(&idx, "read", 10, &sig.get()).len(), 2);
        // An empty name part lists what lies under a matching parent.
        let under = paths(&idx, &search(&idx, "proj/", 10, &sig.get()));
        assert!(under.contains(&tmp.path().join("proj/x")), "{under:?}");
        assert!(!under.contains(&tmp.path().join("other/README.md")));
    }

    /// A home with iCloud Drive and Obsidian's iCloud folder in its Library, indexed as the
    /// module indexes them, and the signals that show their paths as Finder does.
    fn icloud_home(home: &Path) -> (FileIndex, Sig) {
        let mobile = home.join("Library/Mobile Documents");
        let cloud = vec![
            CloudRoot {
                path: mobile.join("com~apple~CloudDocs"),
                shown: "iCloud Drive".into(),
            },
            CloudRoot {
                path: mobile.join("iCloud~md~obsidian/Documents"),
                shown: "iCloud Drive › Obsidian".into(),
            },
        ];
        touch(&cloud[0].path.join("Work/a.pdf"));
        touch(&cloud[0].path.join("Other/a.pdf"));
        touch(&cloud[1].path.join("Notes/x.md"));
        touch(&cloud[1].path.join("Daily/x.md"));
        let c = Coverage {
            roots: Vec::new(),
            exclude: vec![],
            hidden: false,
            gitignore: true,
            global_ignore: false,
            cloud: cloud.clone(),
        };
        let idx = FileIndex::walk(&Rules::new(&c, home));
        let mut sig = Sig::new(home);
        sig.places.cloud = cloud;
        (idx, sig)
    }

    #[test]
    fn slash_query_matches_shown_icloud_path() {
        let tmp = crate::tempdir();
        let (idx, sig) = icloud_home(tmp.path());
        let drive = tmp
            .path()
            .join("Library/Mobile Documents/com~apple~CloudDocs");
        // The parent part reads the shown path, its ` › ` as `/`: `icloud/work` is the
        // folder Work in iCloud Drive, `icloud/work/a` the file in it.
        assert_eq!(top(&idx, "icloud/work", &sig), drive.join("Work"));
        let found = paths(&idx, &search(&idx, "icloud/work/a", 10, &sig.get()));
        assert_eq!(found, vec![drive.join("Work/a.pdf")]);
        let under = paths(&idx, &search(&idx, "icloud drive/work/", 10, &sig.get()));
        assert_eq!(under, vec![drive.join("Work/a.pdf")]);
        // The container path the file really lies under is not what is matched, nor the
        // folder iCloud Drive really lies in.
        assert!(search(&idx, "clouddocs/work/a", 10, &sig.get()).is_empty());
        assert!(search(&idx, "library/icloud", 10, &sig.get()).is_empty());
    }

    #[test]
    fn obsidian_slash_notes_finds_container_file() {
        let tmp = crate::tempdir();
        let (idx, sig) = icloud_home(tmp.path());
        let obsidian = tmp
            .path()
            .join("Library/Mobile Documents/iCloud~md~obsidian/Documents");
        assert_eq!(top(&idx, "obsidian/notes", &sig), obsidian.join("Notes"));
        assert_eq!(top(&idx, "icloud/notes", &sig), obsidian.join("Notes"));
        let found = paths(&idx, &search(&idx, "obsidian/notes/x", 10, &sig.get()));
        assert_eq!(found, vec![obsidian.join("Notes/x.md")]);
        let found = paths(
            &idx,
            &search(&idx, "icloud/obsidian/notes/x", 10, &sig.get()),
        );
        assert_eq!(found, vec![obsidian.join("Notes/x.md")]);
        assert!(search(&idx, "md~obsidian/notes/x", 10, &sig.get()).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn finds_a_name_that_is_not_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = crate::tempdir();
        let raw = tmp
            .path()
            .join(std::ffi::OsStr::from_bytes(b"caf\xe9\xff report.txt"));
        let other = tmp.path().join("other.txt");
        touch(&other);
        #[cfg(not(target_os = "macos"))]
        let idx = {
            touch(&raw);
            index_of(tmp.path())
        };
        // APFS refuses a name that is not UTF-8 (EILSEQ), so no walk finds one there: the
        // entry goes into the index as a walk of another disk (one formatted otherwise,
        // a network share) would add it.
        #[cfg(target_os = "macos")]
        let idx = {
            let mut idx = index_of(tmp.path());
            let meta = crate::index::Meta::of(&fs::metadata(&other).unwrap());
            idx.insert_found(&[(raw.clone(), meta)]);
            idx
        };
        let sig = Sig::new(tmp.path());
        // Found through its lossy text, opened by its real bytes.
        assert_eq!(top(&idx, "caf report", &sig), raw);
    }

    /// Between two equal matches, an opened file beats one on the recent list, which beats a
    /// plain one; either file can win, so the signal decides, not the order.
    #[test]
    fn opened_then_recent_list_beat_an_equal_match() {
        let tmp = crate::tempdir();
        touch_at(&tmp.path().join("a/report.txt"), NOW - 100);
        touch_at(&tmp.path().join("b/report.txt"), NOW - 100);
        let idx = index_of(tmp.path());
        // (opened, on the recent list, the top match)
        let cases = [
            (Some("a"), None, "a"),
            (Some("b"), None, "b"),
            (None, Some("a"), "a"),
            (None, Some("b"), "b"),
            (Some("b"), Some("a"), "b"),
        ];
        for (opened, listed, want) in cases {
            let report = |dir: &str| tmp.path().join(dir).join("report.txt");
            let mut sig = Sig::new(tmp.path());
            if let Some(dir) = opened {
                let last = NOW - 50;
                sig.opened.insert(report(dir), Opened { count: 1, last });
            }
            sig.recent.extend(listed.map(report));
            let got = top(&idx, "report", &sig);
            assert_eq!(got, report(want), "opened {opened:?}, listed {listed:?}");
        }
    }

    #[test]
    fn recently_modified_beats_older_equal_match() {
        let tmp = crate::tempdir();
        touch_at(&tmp.path().join("a/report.txt"), NOW - 400 * 86_400);
        touch_at(&tmp.path().join("b/report.txt"), NOW - 3_600);
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        assert_eq!(top(&idx, "report", &sig), tmp.path().join("b/report.txt"));
    }

    #[test]
    fn shallower_beats_deeper_equal_match() {
        let tmp = crate::tempdir();
        // The deeper file sorts first, so it has the lower id and would win a tie.
        touch_at(&tmp.path().join("a/b/c/report.txt"), NOW - 100);
        touch_at(&tmp.path().join("z/report.txt"), NOW - 100);
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        assert_eq!(top(&idx, "report", &sig), tmp.path().join("z/report.txt"));
    }

    #[test]
    fn exact_name_beats_scattered_kde_listed_match() {
        // The listed file is also fresher and shallower: still the better name leads.
        let tmp = crate::tempdir();
        let exact = tmp.path().join("a/b/notes.md");
        let scattered = tmp.path().join("node_types.ts");
        touch_at(&exact, NOW - 400 * 86_400);
        touch_at(&scattered, NOW - 60);
        let idx = index_of(tmp.path());
        let mut sig = Sig::new(tmp.path());
        sig.recent.insert(scattered.clone());
        let found = paths(&idx, &search(&idx, "notes", 10, &sig.get()));
        assert_eq!(found, vec![exact, scattered]);
    }

    #[test]
    fn exact_name_beats_scattered_once_opened_match() {
        let tmp = crate::tempdir();
        let exact = tmp.path().join("a/b/notes.md");
        let scattered = tmp.path().join("unmounted_files.txt");
        touch_at(&exact, NOW - 400 * 86_400);
        touch_at(&scattered, NOW - 60);
        let idx = index_of(tmp.path());
        let mut sig = Sig::new(tmp.path());
        sig.opened.insert(
            scattered.clone(),
            Opened {
                count: 1,
                last: NOW - 60,
            },
        );
        let found = paths(&idx, &search(&idx, "notes", 10, &sig.get()));
        assert_eq!(found, vec![exact, scattered]);
    }

    #[test]
    fn habit_wins_between_comparable_matches() {
        // `rep_ort.txt` matches `report` a little worse than `report.txt`; opened, it leads.
        let tmp = crate::tempdir();
        let opened = tmp.path().join("rep_ort.txt");
        touch_at(&opened, NOW - 100);
        touch_at(&tmp.path().join("report.txt"), NOW - 100);
        let idx = index_of(tmp.path());
        let mut sig = Sig::new(tmp.path());
        sig.opened.insert(
            opened.clone(),
            Opened {
                count: 1,
                last: NOW - 60,
            },
        );
        assert_eq!(top(&idx, "report", &sig), opened);
    }

    #[test]
    fn limit_is_respected() {
        let tmp = crate::tempdir();
        for i in 0..10 {
            touch(&tmp.path().join(format!("file{i}.txt")));
        }
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        assert_eq!(search(&idx, "file", 3, &sig.get()).len(), 3);
        assert_eq!(search(&idx, "file", 100, &sig.get()).len(), 10);
        assert!(search(&idx, "file", 0, &sig.get()).is_empty());
        assert_eq!(recent(&idx, 3, &sig.get()).len(), 3);
    }

    #[test]
    fn search_follows_upsert_and_remove() {
        let tmp = crate::tempdir();
        touch(&tmp.path().join("old/keep.txt"));
        let rules = rules_for(tmp.path());
        let mut idx = FileIndex::walk(&rules);
        let sig = Sig::new(tmp.path());
        let new = tmp.path().join("old/Отчёт.pdf");
        touch(&new);
        idx.upsert(&new, &rules);
        assert_eq!(top(&idx, "otchet", &sig), new);
        assert_eq!(top(&idx, "jnx`n", &sig), new);
        idx.remove(&tmp.path().join("old"));
        assert!(search(&idx, "otchet", 10, &sig.get()).is_empty());
        assert!(search(&idx, "keep", 10, &sig.get()).is_empty());
    }

    #[test]
    fn recent_orders_opened_then_kde_then_modified() {
        let tmp = crate::tempdir();
        let t = tmp.path();
        touch_at(&t.join("opened-old.txt"), NOW - 10);
        touch_at(&t.join("opened-new.txt"), NOW - 10_000);
        touch_at(&t.join("kde-a.txt"), NOW - 500);
        touch_at(&t.join("kde-b.txt"), NOW - 50);
        touch_at(&t.join("plain-new.txt"), NOW - 5);
        touch_at(&t.join("plain-old.txt"), NOW - 5_000);
        let idx = index_of(t);
        let mut sig = Sig::new(t);
        sig.opened.insert(
            t.join("opened-old.txt"),
            Opened {
                count: 9,
                last: NOW - 300,
            },
        );
        sig.opened.insert(
            t.join("opened-new.txt"),
            Opened {
                count: 1,
                last: NOW - 200,
            },
        );
        // Paths that are not indexed are skipped.
        sig.opened.insert(
            t.join("gone.txt"),
            Opened {
                count: 1,
                last: NOW,
            },
        );
        sig.recent.insert(t.join("kde-a.txt"));
        sig.recent.insert(t.join("kde-b.txt"));
        sig.recent.insert(t.join("opened-new.txt"));
        let found = recent(&idx, 100, &sig.get());
        let names: Vec<PathBuf> = paths(&idx, &found);
        let want: Vec<PathBuf> = [
            "opened-new.txt",
            "opened-old.txt",
            "kde-b.txt",
            "kde-a.txt",
            "plain-new.txt",
            "plain-old.txt",
        ]
        .iter()
        .map(|n| t.join(n))
        .collect();
        // Folders are not listed by modification time; the root is a folder.
        assert_eq!(names, want);
        assert!(found.windows(2).all(|w| w[0].score > w[1].score));
    }

    /// A deterministic generator of names in Latin, Cyrillic, other scripts and mixed.
    fn generated_names(n: usize) -> Vec<String> {
        const PIECES: &[&str] = &[
            "report",
            "Fire",
            "main",
            "notes",
            "Cache",
            "photo",
            "README",
            "invoice",
            "Café",
            "Cafe\u{301}",
            "naïve",
            "résumé",
            "schuka",
            "Chrome",
            "jolka",
            "TODO",
            "config",
            "Отчёт",
            "отчет",
            "Ёлка",
            "е\u{308}лка",
            "щука",
            "Хром",
            "файл",
            "Настройки",
            "йогурт",
            "Привет",
            "ЗАМЕТКИ",
            "Скриншот",
            "ფაილი",
            "Բարեւ",
            "Ελλάδα",
            "日本",
            "2024",
            "v1.2",
            "x",
            "Q",
        ];
        const SEPS: &[&str] = &[" ", "_", "-", ".", ""];
        const EXTS: &[&str] = &[".txt", ".pdf", ".md", "", ".tar.gz"];
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |m: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % m as u64) as usize
        };
        // A few fixed ones: a space inside a name (for `main\ notes`), letters only in
        // their accented form (`Ré`), a Cyrillic name with no plain `е`.
        let mut out: Vec<String> = ["main notes final.md", "Ré.txt", "ЁЖ.md", "Зелёный чай.txt"]
            .map(String::from)
            .to_vec();
        let mut seen: HashSet<String> = out.iter().cloned().collect();
        while out.len() < n {
            let parts = 1 + next(3);
            let mut name = String::new();
            for i in 0..parts {
                if i > 0 {
                    name.push_str(SEPS[next(SEPS.len())]);
                }
                name.push_str(PIECES[next(PIECES.len())]);
            }
            name.push_str(EXTS[next(EXTS.len())]);
            if seen.insert(name.clone()) {
                out.push(name);
            }
        }
        out
    }

    const QUERIES: &[&str] = &[
        "fire",
        "rpt",
        "main",
        "mnrs",
        "notes",
        "cache",
        "kesh",
        "photo",
        "foto",
        "readme",
        "rdm",
        "invoice",
        "cafe",
        "café",
        "CAFÉ",
        "naive",
        "resume",
        "otchet",
        "отчет",
        "отчёт",
        "jnxtn",
        "ашку",
        "ёлка",
        "elka",
        "yolka",
        "щука",
        "shchuka",
        "schuka",
        "хром",
        "chrome",
        "hrom",
        "файл",
        "fajl",
        "fail",
        "настройки",
        "nastrojki",
        "nastroyki",
        "ЗАМЕТКИ",
        "zametki",
        "pfvtnrb",
        "faili",
        "barev",
        "2024",
        "v1",
        ".pdf",
        "fire notes",
        "отчет 2024",
        "main\\ notes",
        "Report",
        "e",
        "скрин",
        "re",
        "ёж",
        "еж",
        "zelyonyj",
        "zelenyj",
    ];

    #[test]
    fn prefilter_never_drops_a_match() {
        let tmp = crate::tempdir();
        let names = generated_names(2000);
        for (i, name) in names.iter().enumerate() {
            touch(&tmp.path().join(format!("d{}", i % 10)).join(name));
        }
        let idx = index_of(tmp.path());
        // A file system that ignores the form of a name (APFS) holds `Café` and `Cafe\u{301}`
        // as one file.
        let on_disk: usize = (0..10)
            .map(|d| {
                fs::read_dir(tmp.path().join(format!("d{d}")))
                    .unwrap()
                    .count()
            })
            .sum();
        assert_eq!(idx.len(), on_disk + 10 + 1);
        let sig = Sig::new(tmp.path());

        // The oracle: every entry, scored with keys built from scratch, in the composed form
        // names are matched in.
        let texts: Vec<(EntryId, String, TextKeys)> = idx
            .ids()
            .map(|id| {
                let text = composed(&display_name(idx.entry(id).name)).into_owned();
                let keys = TextKeys::new(&text);
                (id, text, keys)
            })
            .collect();
        let scripts = texts.iter().fold(Scripts::default(), |acc, (_, _, keys)| {
            acc.union(keys.scripts())
        });
        let mut m = Matcher::new();
        let no_lifts = HashMap::new();
        let mut matched_queries = 0;
        for query in QUERIES {
            let pattern = Pattern::across(query, scripts, &mut m);
            // Every match with its ranking score: the match score and the entry's own lifts.
            let mut want: Vec<(EntryId, u32)> = texts
                .iter()
                .filter_map(|(id, t, keys)| {
                    let score = m.score_text(&pattern, t, keys)?;
                    let e = &idx.entries()[*id as usize];
                    Some((*id, ranked(score, lift(e, *id, &no_lifts, NOW))))
                })
                .collect();
            want.sort_unstable();
            let mut got: Vec<(EntryId, u32)> = search(&idx, query, usize::MAX, &sig.get())
                .iter()
                .map(|f| (f.id, f.score))
                .collect();
            got.sort_unstable();
            assert_eq!(got, want, "query {query:?}");
            matched_queries += usize::from(!want.is_empty());
        }
        assert_eq!(matched_queries, QUERIES.len());
    }

    // ---- filters and sort ----

    use crate::filter::{DateFilter, DateRange, KindFilter, SizeFilter};
    use crate::index::Meta;
    use crate::kinds::FileKind;

    fn clock() -> Clock {
        Clock {
            now: NOW,
            utc_offset: 0,
        }
    }

    /// (path, is_dir, mtime, size, created)
    type Spec<'a> = (&'a str, bool, i64, u64, Option<i64>);

    /// An index built in memory from specs; every parent folder is listed before its files.
    fn mem_index(specs: &[Spec]) -> FileIndex {
        let mut idx = FileIndex::default();
        let found: Vec<(PathBuf, Meta)> = specs
            .iter()
            .map(|&(p, is_dir, mtime, size, created)| {
                (
                    PathBuf::from(p),
                    Meta {
                        is_dir,
                        mtime,
                        size,
                        created,
                        cloud: false,
                    },
                )
            })
            .collect();
        idx.insert_found(&found);
        idx
    }

    fn file(p: &str, mtime: i64) -> Spec<'_> {
        (p, false, mtime, 10, Some(mtime))
    }

    fn sorted(key: SortKey, reversed: bool) -> Filters {
        Filters {
            sort: Sort { key, reversed },
            ..Filters::default()
        }
    }

    fn run_with(idx: &FileIndex, q: &str, f: &Filters, scope: &Scope) -> Vec<PathBuf> {
        let sig = Sig::new(Path::new("/r"));
        paths(
            idx,
            &search_with(idx, q, f, 100, &sig.get(), scope, &clock()),
        )
    }

    fn names(idx: &FileIndex, q: &str, f: &Filters) -> Vec<String> {
        run_with(idx, q, f, &Scope::default())
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn default_filters_equal_search() {
        let tmp = crate::tempdir();
        for n in generated_names(300) {
            touch(&tmp.path().join("d").join(n));
        }
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        for q in ["fire", "otchet", "jnxtn", "proj/", ""] {
            let want = search(&idx, q, 20, &sig.get());
            let got = search_with(
                &idx,
                q,
                &Filters::default(),
                20,
                &sig.get(),
                &Scope::default(),
                &clock(),
            );
            assert_eq!(got, want, "query {q:?}");
        }
    }

    #[test]
    fn kind_pdf_empty_field_lists_newest_pdfs() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file("/r/a.pdf", 100),
            file("/r/b.pdf", 300),
            file("/r/c.txt", 400),
            file("/r/d.pdf", 200),
        ]);
        let f = Filters {
            kind: KindFilter::Is(FileKind::Pdf),
            ..Filters::default()
        };
        // Relevance with a filter and an empty field is the newest first.
        assert_eq!(names(&idx, "", &f), ["b.pdf", "d.pdf", "a.pdf"]);
        let oldest = Filters {
            sort: Sort {
                key: SortKey::Date,
                reversed: true,
            },
            ..f
        };
        assert_eq!(names(&idx, "", &oldest), ["a.pdf", "d.pdf", "b.pdf"]);
    }

    #[test]
    fn nfd_name_found_by_composed_query() {
        let idx = mem_index(&[("/r", true, 1, 0, None), file("/r/Cafe\u{301}.txt", 100)]);
        let f = Filters::default();
        assert_eq!(names(&idx, "caf\u{e9}", &f), ["Cafe\u{301}.txt"]);
        assert_eq!(names(&idx, "cafe", &f), ["Cafe\u{301}.txt"]);
    }

    #[test]
    fn composed_name_found_by_nfd_query() {
        let idx = mem_index(&[("/r", true, 1, 0, None), file("/r/Caf\u{e9}.txt", 100)]);
        let f = Filters::default();
        assert_eq!(names(&idx, "cafe\u{301}", &f), ["Caf\u{e9}.txt"]);
        assert_eq!(
            names(&idx, "cafe\u{301}", &sorted(SortKey::Date, false)),
            ["Caf\u{e9}.txt"]
        );
    }

    #[test]
    fn nfd_parent_folder_found_by_composed_query() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/Cafe\u{301}", true, 1, 0, None),
            file("/r/Cafe\u{301}/report.pdf", 100),
        ]);
        assert_eq!(
            names(&idx, "caf\u{e9}/rep", &Filters::default()),
            ["report.pdf"]
        );
    }

    #[test]
    fn prefilter_keeps_an_nfd_name_for_a_composed_query() {
        let (keys, _) = NameKeys::new(OsStr::new("Cafe\u{301}.txt"));
        let mut m = Matcher::new();
        let q = Query::new("caf\u{e9}", Scripts::default(), &mut m);
        assert!(q.reaches(&keys));
    }

    #[test]
    fn nfd_cyrillic_short_i() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file(
                "/r/\u{41e}\u{442}\u{447}\u{451}\u{442}_\u{438}\u{306}\u{43e}\u{434}.pdf",
                100,
            ),
        ]);
        let q = "\u{439}\u{43e}\u{434}";
        assert_eq!(names(&idx, q, &Filters::default()).len(), 1);
        assert_eq!(names(&idx, q, &sorted(SortKey::Date, false)).len(), 1);
    }

    #[test]
    fn nfd_name_strict_part_starts() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file("/r/Cafe\u{301}Menu.pdf", 100),
        ]);
        let f = sorted(SortKey::Date, false);
        assert_eq!(names(&idx, "cm", &f), ["Cafe\u{301}Menu.pdf"]);
        assert_eq!(names(&idx, "menu", &f), ["Cafe\u{301}Menu.pdf"]);
    }

    #[test]
    fn newest_strict_drops_weak_fuzzy() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file("/r/voucher.pdf", NOW - 500),
            file("/r/vxoxuxcxhxexr.go", NOW - 100),
        ]);
        let relevance = Filters {
            kind: KindFilter::Any,
            date: DateFilter {
                range: DateRange::Last30,
                ..DateFilter::default()
            },
            ..Filters::default()
        };
        assert_eq!(
            names(&idx, "vouch", &relevance),
            ["voucher.pdf", "vxoxuxcxhxexr.go"]
        );
        assert_eq!(
            names(&idx, "vouch", &sorted(SortKey::Date, false)),
            ["voucher.pdf"]
        );
    }

    #[test]
    fn newest_finds_wrong_layout_and_translit() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file("/r/отчёт.pdf", 100),
            file("/r/other.txt", 200),
        ]);
        let f = sorted(SortKey::Date, false);
        assert_eq!(names(&idx, "jnxtn", &f), ["отчёт.pdf"]);
        assert_eq!(names(&idx, "otchet", &f), ["отчёт.pdf"]);
        assert_eq!(names(&idx, "отчёт", &f), ["отчёт.pdf"]);
    }

    /// A name in two scripts is read in its transliteration, every word in the script it is
    /// in, as before the skeletons were read from the index.
    #[test]
    fn newest_reads_a_name_in_two_scripts() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file("/r/Отчёт report.pdf", 100),
            file("/r/Отчёт_photo.png", 200),
            file("/r/other.txt", 300),
        ]);
        let f = sorted(SortKey::Date, false);
        assert_eq!(names(&idx, "otchet rep", &f), ["Отчёт report.pdf"]);
        assert_eq!(
            names(&idx, "otchet", &f),
            ["Отчёт_photo.png", "Отчёт report.pdf"]
        );
        assert_eq!(names(&idx, "otchet_ph", &f), ["Отчёт_photo.png"]);
        assert!(names(&idx, "otchet zzz", &f).is_empty());
    }

    #[test]
    fn largest_skips_folders_and_packages_keeps_empty_files() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/big.bin", false, 1, 900, None),
            ("/r/empty.txt", false, 1, 0, None),
            ("/r/small.txt", false, 1, 5, None),
            ("/r/dir", true, 1, 0, None),
            ("/r/Game.app", true, 1, 0, None),
        ]);
        assert_eq!(
            names(&idx, "", &sorted(SortKey::Size, false)),
            ["big.bin", "small.txt", "empty.txt"]
        );
        assert_eq!(
            names(&idx, "", &sorted(SortKey::Size, true)),
            ["empty.txt", "small.txt", "big.bin"]
        );
    }

    #[test]
    fn scope_home_excludes_icloud() {
        let idx = mem_index(&[
            ("/h", true, 1, 0, None),
            ("/h/Library", true, 1, 0, None),
            ("/h/Library/Drive", true, 1, 0, None),
            file("/h/Library/Drive/a.txt", 5),
            file("/h/a.txt", 6),
            ("/other", true, 1, 0, None),
            file("/other/a.txt", 7),
        ]);
        let cloud = [CloudRoot {
            path: PathBuf::from("/h/Library/Drive"),
            shown: "iCloud Drive".into(),
        }];
        let f = sorted(SortKey::Date, false);
        let of = |w: Where| Scope::of(&w, &cloud, Path::new("/h"));
        let got = |w: Where| run_with(&idx, "a.txt", &f, &of(w));
        assert_eq!(got(Where::Home), [PathBuf::from("/h/a.txt")]);
        assert_eq!(
            got(Where::ICloud),
            [PathBuf::from("/h/Library/Drive/a.txt")]
        );
        assert_eq!(got(Where::Everywhere).len(), 3);
    }

    /// A folder searched in is not among its own results; an app's iCloud folder, a root of
    /// its own, is still a folder in iCloud.
    #[test]
    fn scope_leaves_out_only_the_folder_searched_in() {
        let idx = mem_index(&[
            ("/h", true, 1, 0, None),
            ("/h/Notes", true, 1, 0, None),
            ("/h/Library", true, 1, 0, None),
            ("/h/Library/Drive", true, 1, 0, None),
            ("/h/Library/Notes", true, 1, 0, None),
            file("/h/Library/Notes/n.txt", 5),
        ]);
        let cloud = [
            CloudRoot {
                path: PathBuf::from("/h/Library/Drive"),
                shown: "iCloud Drive".into(),
            },
            CloudRoot {
                path: PathBuf::from("/h/Library/Notes"),
                shown: "iCloud Drive › Notes".into(),
            },
        ];
        let f = sorted(SortKey::Name, false);
        let of = |w: Where| Scope::of(&w, &cloud, Path::new("/h"));
        assert_eq!(
            run_with(&idx, "notes", &f, &of(Where::ICloud)),
            [PathBuf::from("/h/Library/Notes")]
        );
        assert_eq!(
            run_with(&idx, "notes", &f, &of(Where::Home)),
            [PathBuf::from("/h/Notes")]
        );
        let folder = of(Where::Folder("/h/Notes".into()));
        assert!(run_with(&idx, "notes", &f, &folder).is_empty());
    }

    /// Roots inside the home folder, which is no entry itself: Home still holds them, minus
    /// the iCloud roots, and a chosen folder deeper than a root holds what is under it.
    #[test]
    fn scope_with_roots_below_an_unindexed_home() {
        let idx = mem_index(&[
            ("/h/Docs", true, 1, 0, None),
            ("/h/Docs/sub", true, 1, 0, None),
            file("/h/Docs/sub/a.txt", 5),
            file("/h/Docs/a.txt", 6),
            ("/h/Library/Drive", true, 1, 0, None),
            ("/h/Library/Drive/w", true, 1, 0, None),
            file("/h/Library/Drive/w/a.txt", 7),
            ("/srv", true, 1, 0, None),
            file("/srv/a.txt", 8),
        ]);
        assert!(idx.id_of(Path::new("/h")).is_none());
        let cloud = [CloudRoot {
            path: PathBuf::from("/h/Library/Drive"),
            shown: "iCloud Drive".into(),
        }];
        let f = sorted(SortKey::Name, false);
        let of = |w: Where| Scope::of(&w, &cloud, Path::new("/h"));
        let got = |q: &str, w: Where| {
            let mut found = run_with(&idx, q, &f, &of(w));
            found.sort();
            found
        };
        let p = PathBuf::from;
        assert_eq!(
            got("a.txt", Where::Home),
            [p("/h/Docs/a.txt"), p("/h/Docs/sub/a.txt")]
        );
        assert_eq!(got("a.txt", Where::ICloud), [p("/h/Library/Drive/w/a.txt")]);
        assert_eq!(
            got("", Where::ICloud),
            [
                p("/h/Library/Drive"),
                p("/h/Library/Drive/w"),
                p("/h/Library/Drive/w/a.txt")
            ]
        );
        assert_eq!(
            got("", Where::Folder(p("/h/Docs/sub"))),
            [p("/h/Docs/sub/a.txt")]
        );
        assert_eq!(got("a.txt", Where::Root(p("/srv"))), [p("/srv/a.txt")]);
        assert!(got("", Where::Folder(p("/nowhere"))).is_empty());
    }

    #[test]
    fn scope_folder_prefix() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/a", true, 1, 0, None),
            file("/r/a/x.txt", 5),
            ("/r/ab", true, 1, 0, None),
            file("/r/ab/x.txt", 6),
        ]);
        let scope = Scope::of(&Where::Folder("/r/a".into()), &[], Path::new("/h"));
        let f = sorted(SortKey::Name, false);
        // `starts_with` compares whole components: `/r/ab` is not under `/r/a`.
        assert_eq!(
            run_with(&idx, "x.txt", &f, &scope),
            [PathBuf::from("/r/a/x.txt")]
        );
        // The folder itself is not in it.
        assert!(run_with(&idx, "a", &f, &scope).is_empty());
    }

    #[test]
    fn parent_part_strict() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/proj", true, 1, 0, None),
            file("/r/proj/README.md", 5),
            ("/r/other", true, 1, 0, None),
            file("/r/other/README.md", 6),
        ]);
        let f = sorted(SortKey::Name, false);
        assert_eq!(
            run_with(&idx, "proj/read", &f, &Scope::default()),
            [PathBuf::from("/r/proj/README.md")]
        );
    }

    #[test]
    fn name_sort_is_natural_and_total() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file("/r/file10.txt", 1),
            file("/r/file2.txt", 1),
            file("/r/File2.txt", 1),
            file("/r/Apple.txt", 1),
        ]);
        let n = names(&idx, "", &sorted(SortKey::Name, false));
        assert_eq!(n[0], "Apple.txt");
        assert_eq!(n[3], "file10.txt");
        assert_eq!(
            names(&idx, "", &sorted(SortKey::Name, true))[1],
            "file10.txt"
        );
        // Equal under natural order: the raw name decides, the same way every time.
        assert_eq!(names(&idx, "", &sorted(SortKey::Name, false)), n);
    }

    /// A chunk that keeps only its best rows as it goes keeps the same ones, in the same
    /// order, as a sort of every row.
    #[test]
    fn a_sort_of_a_few_equals_the_head_of_all() {
        let mut specs: Vec<(String, bool, i64, u64, Option<i64>)> =
            vec![("/r".into(), true, 1, 0, None)];
        for (i, n) in generated_names(400).into_iter().enumerate() {
            specs.push((format!("/r/d{}/{n}", i % 3), false, 1, 1, None));
        }
        for d in 0..3 {
            specs.insert(1, (format!("/r/d{d}"), true, 1, 0, None));
        }
        let specs: Vec<Spec> = specs
            .iter()
            .map(|(p, d, m, s, c)| (p.as_str(), *d, *m, *s, *c))
            .collect();
        let idx = mem_index(&specs);
        let sig = Sig::new(Path::new("/r"));
        // Every row has the same date and size: under those keys relevance decides at the
        // edge, though it is worked out only for the rows the key may keep.
        let sorts = [SortKey::Name, SortKey::Date, SortKey::Size];
        for (key, reversed) in sorts.into_iter().flat_map(|k| [(k, false), (k, true)]) {
            let f = sorted(key, reversed);
            for q in ["", "e", "report", "otchet"] {
                let ids = |limit: usize| -> Vec<EntryId> {
                    search_with(&idx, q, &f, limit, &sig.get(), &Scope::default(), &clock())
                        .iter()
                        .map(|f| f.id)
                        .collect()
                };
                let all = ids(usize::MAX);
                assert!(all.len() > 7, "{q:?}");
                assert_eq!(ids(7), all[..7], "{q:?} {key:?} reversed {reversed}");
            }
        }
    }

    /// Over several chunks, each chunk's bounded best rows, merged, are the head of a sort
    /// of every row, and every row comes in the key's order: under distinct and tied dates
    /// and sizes, and names that share a prefix and differ by digits (`file999` comes after
    /// `file1000` in a chunk, where its letters alone would put it later).
    #[test]
    fn a_sort_of_a_few_across_chunks_equals_the_head_of_all() {
        let mut specs: Vec<(String, bool, i64, u64, Option<i64>)> =
            vec![("/r".into(), true, 1, 0, None)];
        for d in 0..5 {
            specs.push((format!("/r/d{d}"), true, 1, 0, None));
        }
        let names = generated_names(2_000);
        for i in 0..5_000usize {
            let name = match i % 3 {
                0 => format!("file{}.txt", 5_000 - i),
                1 => format!("doc{:05}e.md", i / 7),
                _ => format!("{}{}", names[i % names.len()], i),
            };
            // Half the rows tie in groups, half are distinct.
            let (m, s) = if i % 2 == 0 {
                (10 + (i % 9) as i64, (i % 5) as u64)
            } else {
                (1_000 + i as i64, 7 + i as u64)
            };
            specs.push((format!("/r/d{}/{name}", i % 5), false, m, s, None));
        }
        let specs: Vec<Spec> = specs
            .iter()
            .map(|(p, d, m, s, c)| (p.as_str(), *d, *m, *s, *c))
            .collect();
        assert!(specs.len() > 2 * CHUNK);
        let idx = mem_index(&specs);
        let sig = Sig::new(Path::new("/r"));
        let sorts = [SortKey::Name, SortKey::Date, SortKey::Size];
        for (key, reversed) in sorts.into_iter().flat_map(|k| [(k, false), (k, true)]) {
            let f = sorted(key, reversed);
            // The key's order, told from the entries alone.
            let order = |a: EntryId, b: EntryId| {
                let (ea, eb) = (&idx.entries()[a as usize], &idx.entries()[b as usize]);
                let ord = match key {
                    SortKey::Name => crate::filter::natural_cmp(
                        &match_text(idx.name(ea)),
                        &match_text(idx.name(eb)),
                    ),
                    SortKey::Date => eb.mtime.cmp(&ea.mtime),
                    _ => eb.size.cmp(&ea.size),
                };
                if reversed { ord.reverse() } else { ord }
            };
            for q in ["", "e", "file"] {
                let ids = |limit: usize| -> Vec<EntryId> {
                    search_with(&idx, q, &f, limit, &sig.get(), &Scope::default(), &clock())
                        .iter()
                        .map(|f| f.id)
                        .collect()
                };
                let all = ids(usize::MAX);
                let at_least = if q == "file" { 1_600 } else { 2 * CHUNK };
                assert!(all.len() > at_least, "{q:?} {key:?}: {}", all.len());
                let why = format!("{q:?} {key:?} reversed {reversed}");
                assert!(all.windows(2).all(|w| order(w[0], w[1]).is_le()), "{why}");
                assert_eq!(ids(7), all[..7], "{why}");
            }
        }
    }

    /// Rows with the same key go by relevance, though it is worked out only for the rows
    /// the key may keep.
    #[test]
    fn ties_under_a_sort_go_by_relevance() {
        let mut specs: Vec<(String, bool, i64, u64, Option<i64>)> =
            vec![("/r".into(), true, 1, 0, None)];
        for i in 0..30 {
            specs.push((format!("/r/x_old_report_{i}.txt"), false, 50, 7, None));
        }
        specs.push(("/r/report.txt".into(), false, 50, 7, None));
        specs.push(("/r/older_report.txt".into(), false, 10, 7, None));
        let specs: Vec<Spec> = specs
            .iter()
            .map(|(p, d, m, s, c)| (p.as_str(), *d, *m, *s, *c))
            .collect();
        let idx = mem_index(&specs);
        let sig = Sig::new(Path::new("/r"));
        for key in [SortKey::Date, SortKey::Size] {
            let f = sorted(key, false);
            let first = |limit: usize| {
                let found = search_with(
                    &idx,
                    "report",
                    &f,
                    limit,
                    &sig.get(),
                    &Scope::default(),
                    &clock(),
                );
                idx.path(found[0].id)
            };
            assert_eq!(first(1), PathBuf::from("/r/report.txt"), "{key:?}");
            assert_eq!(first(100), PathBuf::from("/r/report.txt"), "{key:?}");
        }
    }

    #[test]
    fn relevance_with_filter_empty_field_is_newest_by_date_switch() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            (
                "/r/old-made-new-touched.txt",
                false,
                NOW - 10,
                1,
                Some(NOW - 5000),
            ),
            ("/r/new-made.txt", false, NOW - 9000, 1, Some(NOW - 100)),
            ("/r/no-created.txt", false, NOW - 5, 1, None),
        ]);
        let mut f = Filters {
            date: DateFilter {
                field: DateField::Modified,
                range: DateRange::Last7,
            },
            ..Filters::default()
        };
        assert_eq!(
            names(&idx, "", &f),
            ["no-created.txt", "old-made-new-touched.txt", "new-made.txt"]
        );
        f.date.field = DateField::Created;
        assert_eq!(
            names(&idx, "", &f),
            ["new-made.txt", "old-made-new-touched.txt"]
        );
    }

    #[test]
    fn newest_under_created_without_range_sorts_by_created_missing_last() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/a.txt", false, NOW - 10, 1, Some(NOW - 5000)),
            ("/r/b.txt", false, NOW - 9000, 1, Some(NOW - 100)),
            ("/r/none.txt", false, NOW - 5, 1, None),
        ]);
        let f = Filters {
            date: DateFilter {
                field: DateField::Created,
                range: DateRange::Any,
            },
            sort: Sort {
                key: SortKey::Date,
                reversed: false,
            },
            ..Filters::default()
        };
        let n = names(&idx, "txt", &f);
        assert_eq!(n, ["b.txt", "a.txt", "none.txt"]);
        // The root folder has no created date either; nothing is dropped.
        let all = names(&idx, "", &f);
        assert_eq!(all.len(), 4);
        assert_eq!(&all[..2], ["b.txt", "a.txt"]);
    }

    #[test]
    fn oldest_under_created_without_range_puts_missing_last() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/a.txt", false, NOW - 10, 1, Some(NOW - 5000)),
            ("/r/b.txt", false, NOW - 9000, 1, Some(NOW - 100)),
            ("/r/none.txt", false, NOW - 5, 1, None),
        ]);
        let f = Filters {
            date: DateFilter {
                field: DateField::Created,
                range: DateRange::Any,
            },
            sort: Sort {
                key: SortKey::Date,
                reversed: true,
            },
            ..Filters::default()
        };
        assert_eq!(names(&idx, "txt", &f), ["a.txt", "b.txt", "none.txt"]);
        let all = names(&idx, "", &f);
        assert_eq!(all.len(), 4);
        assert_eq!(&all[..2], ["a.txt", "b.txt"]);
    }

    #[test]
    fn icloud_scope_without_icloud_is_nothing() {
        let idx = mem_index(&[("/r", true, 1, 0, None), file("/r/a.txt", 5)]);
        let scope = Scope::of(&Where::ICloud, &[], Path::new("/h"));
        let f = sorted(SortKey::Date, false);
        assert!(run_with(&idx, "", &f, &scope).is_empty());
        assert!(run_with(&idx, "a", &f, &scope).is_empty());
    }

    /// The scan with filters on (a size filter every file passes) finds what `search` finds,
    /// in the same order with the same scores; the filter only leaves out folders.
    #[test]
    fn filtered_scan_equals_search_under_relevance() {
        let tmp = crate::tempdir();
        for (i, n) in generated_names(400).into_iter().enumerate() {
            touch(&tmp.path().join(format!("d{}", i % 5)).join(n));
        }
        let idx = index_of(tmp.path());
        let sig = Sig::new(tmp.path());
        let f = Filters {
            size: SizeFilter::Custom {
                min: Some(0),
                max: None,
            },
            ..Filters::default()
        };
        assert!(!f.is_default());
        for q in ["fire", "report", "otchet", "jnxtn", "d1/notes"] {
            let want: Vec<Found> = search(&idx, q, usize::MAX, &sig.get())
                .into_iter()
                .filter(|f| !idx.entry(f.id).is_dir)
                .collect();
            let got = search_with(
                &idx,
                q,
                &f,
                usize::MAX,
                &sig.get(),
                &Scope::default(),
                &clock(),
            );
            assert!(!want.is_empty(), "nothing for {q:?}");
            assert_eq!(got, want, "query {q:?}");
        }
    }

    /// The package test reads the disk: it is asked only of entries whose name matched.
    #[test]
    fn package_test_only_for_entries_whose_name_matched() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut specs: Vec<(String, bool, i64, u64, Option<i64>)> =
            vec![("/r".into(), true, 1, 0, None)];
        for i in 0..50 {
            specs.push((format!("/r/v{i}.pages"), true, 1, 0, None));
        }
        specs.push(("/r/match.pages".into(), true, 1, 0, None));
        let specs: Vec<Spec> = specs
            .iter()
            .map(|(p, d, m, s, c)| (p.as_str(), *d, *m, *s, *c))
            .collect();
        let idx = mem_index(&specs);
        let sig = Sig::new(Path::new("/r"));
        for kind in [FileKind::Folder, FileKind::Document] {
            for sort in [
                Sort::default(),
                Sort {
                    key: SortKey::Date,
                    reversed: false,
                },
            ] {
                let f = Filters {
                    kind: KindFilter::Is(kind),
                    sort,
                    ..Filters::default()
                };
                let asked = AtomicUsize::new(0);
                let package = |_: &FileIndex, _: EntryId, _: &Entry| {
                    asked.fetch_add(1, Ordering::SeqCst);
                    false
                };
                let run = |q: &str| {
                    asked.store(0, Ordering::SeqCst);
                    let found = search_scoped(
                        &idx,
                        q,
                        &f,
                        100,
                        &sig.get(),
                        &Scope::default(),
                        &clock(),
                        &package,
                    );
                    (found.len(), asked.load(Ordering::SeqCst))
                };
                assert_eq!(run("zzz"), (0, 0), "{kind:?} {sort:?}");
                let want = usize::from(kind == FileKind::Folder);
                assert_eq!(run("match"), (want, 1), "{kind:?} {sort:?}");
            }
        }
    }

    /// Under a sort, the parent part is read in every reading Relevance reads it in, and
    /// across the shown path's ` › `.
    #[test]
    fn strict_parent_part_finds_what_relevance_finds() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/Проект", true, 1, 0, None),
            file("/r/Проект/readme.md", 5),
            ("/r/other", true, 1, 0, None),
            file("/r/other/readme.md", 6),
        ]);
        let newest = sorted(SortKey::Date, false);
        for q in ["проект/readme", "ghjtrn/readme", "proekt/readme"] {
            assert_eq!(names(&idx, q, &Filters::default()), ["readme.md"], "{q}");
            assert_eq!(
                run_with(&idx, q, &newest, &Scope::default()),
                [PathBuf::from("/r/Проект/readme.md")],
                "{q}"
            );
        }

        let tmp = crate::tempdir();
        let (idx, sig) = icloud_home(tmp.path());
        let drive = tmp
            .path()
            .join("Library/Mobile Documents/com~apple~CloudDocs");
        let obsidian = tmp
            .path()
            .join("Library/Mobile Documents/iCloud~md~obsidian/Documents");
        for (q, want) in [
            ("icloud/work/a", drive.join("Work/a.pdf")),
            ("icloud drive/work/a", drive.join("Work/a.pdf")),
            ("obsidian/notes/x", obsidian.join("Notes/x.md")),
            ("icloud/obsidian/notes/x", obsidian.join("Notes/x.md")),
        ] {
            let relevance = paths(&idx, &search(&idx, q, 10, &sig.get()));
            let found = search_with(
                &idx,
                q,
                &newest,
                10,
                &sig.get(),
                &Scope::default(),
                &clock(),
            );
            assert_eq!(relevance, std::slice::from_ref(&want), "{q}");
            assert_eq!(paths(&idx, &found), [want], "{q}");
        }

        let idx = mem_index(&[
            ("/h", true, 1, 0, None),
            ("/h/proj", true, 1, 0, None),
            ("/h/proj/sub", true, 1, 0, None),
            file("/h/proj/sub/readme.md", 5),
        ]);
        let sig = Sig::new(Path::new("/h"));
        let found = search_with(
            &idx,
            "pr/su/read",
            &newest,
            10,
            &sig.get(),
            &Scope::default(),
            &clock(),
        );
        assert_eq!(
            paths(&idx, &found),
            [PathBuf::from("/h/proj/sub/readme.md")]
        );
    }

    /// `\ ` is a space inside a word, under a sort as under Relevance.
    #[test]
    fn strict_escaped_space_is_part_of_the_word() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            file("/r/my file.txt", 5),
            file("/r/file my.txt", 6),
        ]);
        let q = "my\\ file";
        assert_eq!(names(&idx, q, &Filters::default()), ["my file.txt"]);
        assert_eq!(
            names(&idx, q, &sorted(SortKey::Date, false)),
            ["my file.txt"]
        );
    }

    #[test]
    fn size_filter_with_text_under_relevance() {
        let idx = mem_index(&[
            ("/r", true, 1, 0, None),
            ("/r/a.bin", false, 1, 2_000_000, None),
            ("/r/a.txt", false, 1, 10, None),
            ("/r/adir", true, 1, 0, None),
        ]);
        let f = Filters {
            size: SizeFilter::M1To100,
            ..Filters::default()
        };
        assert_eq!(names(&idx, "a", &f), ["a.bin"]);
    }

    /// 500 000 entries built in memory (no disk): `vouch` with Kind=Pdf under Newest must not
    /// cost more than 1.5x a plain `search`.
    #[test]
    #[ignore]
    fn filtered_search_is_fast() {
        use std::time::Instant;
        const WORDS: &[&str] = &[
            "voucher",
            "invoice",
            "photo",
            "notes",
            "Cache",
            "Chrome",
            "outcome",
            "report",
            "vacation",
            "houseplan",
            "unclaimed",
            "Отчёт",
        ];
        const EXTS: &[&str] = &["pdf", "txt", "png", "go", "md"];
        let mut specs: Vec<(String, bool, i64, u64, Option<i64>)> =
            vec![("/r".into(), true, 1, 0, None)];
        for i in 0..500_000usize {
            let name = format!(
                "{}_{}_{}.{}",
                WORDS[i % WORDS.len()],
                WORDS[(i / 7) % WORDS.len()],
                i,
                EXTS[(i / 3) % EXTS.len()]
            );
            specs.push((format!("/r/{name}"), false, NOW - i as i64, 1000, Some(NOW)));
        }
        let t = Instant::now();
        let mut idx = FileIndex::default();
        let found: Vec<(PathBuf, Meta)> = specs
            .iter()
            .map(|(p, d, m, s, c)| {
                (
                    PathBuf::from(p),
                    Meta {
                        is_dir: *d,
                        mtime: *m,
                        size: *s,
                        created: *c,
                        cloud: false,
                    },
                )
            })
            .collect();
        idx.insert_found(&found);
        eprintln!("built {} entries in {:?}", idx.len(), t.elapsed());
        let sig = Sig::new(Path::new("/h"));
        let f = Filters {
            kind: KindFilter::Is(FileKind::Pdf),
            sort: Sort {
                key: SortKey::Date,
                reversed: false,
            },
            ..Filters::default()
        };
        let best_of = |run: &dyn Fn() -> usize| {
            (0..7)
                .map(|_| {
                    let t = Instant::now();
                    assert!(run() > 0);
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let plain = best_of(&|| search(&idx, "vouch", 100, &sig.get()).len());
        let filtered = best_of(&|| {
            search_with(
                &idx,
                "vouch",
                &f,
                100,
                &sig.get(),
                &Scope::default(),
                &clock(),
            )
            .len()
        });
        eprintln!("search: {plain:?}, search_with (Pdf, Newest): {filtered:?}");
        let by_name = Filters {
            sort: Sort {
                key: SortKey::Name,
                reversed: false,
            },
            ..Filters::default()
        };
        let name_sort = best_of(&|| {
            search_with(
                &idx,
                "",
                &by_name,
                100,
                &sig.get(),
                &Scope::default(),
                &clock(),
            )
            .len()
        });
        eprintln!("search_with (empty field, Name): {name_sort:?}");
        // A one-letter query matches most names: the strict test runs on nearly every entry.
        let plain_e = best_of(&|| search(&idx, "e", 100, &sig.get()).len());
        let sorted_e = |key| {
            let f = Filters {
                sort: Sort {
                    key,
                    reversed: false,
                },
                ..Filters::default()
            };
            best_of(&|| {
                search_with(&idx, "e", &f, 100, &sig.get(), &Scope::default(), &clock()).len()
            })
        };
        let (newest_e, name_e) = (sorted_e(SortKey::Date), sorted_e(SortKey::Name));
        eprintln!("search e: {plain_e:?}, Newest e: {newest_e:?}, Name e: {name_e:?}");
        assert!(
            filtered.as_secs_f64() <= plain.as_secs_f64() * 1.5,
            "{filtered:?} vs {plain:?}"
        );
        for (what, t) in [("Newest", newest_e), ("Name", name_e)] {
            assert!(
                t.as_secs_f64() <= plain_e.as_secs_f64() * 1.5,
                "{what} e: {t:?} vs {plain_e:?}"
            );
        }
    }

    #[test]
    #[ignore]
    fn strict_and_scope_costs() {
        use std::time::Instant;
        const WORDS: &[&str] = &[
            "voucher",
            "invoice",
            "photo",
            "notes",
            "Cache",
            "Chrome",
            "outcome",
            "report",
            "vacation",
            "houseplan",
            "unclaimed",
            "report2",
        ];
        const EXTS: &[&str] = &["pdf", "txt", "png", "go", "md"];
        let mut specs: Vec<(String, bool, i64, u64, Option<i64>)> =
            vec![("/h".into(), true, 1, 0, None)];
        let mut n = 0usize;
        for a in 0..10 {
            let pa = format!("/h/Projects{a}");
            specs.push((pa.clone(), true, 1, 0, None));
            for b in 0..10 {
                let pb = format!("{pa}/src_module{b}");
                specs.push((pb.clone(), true, 1, 0, None));
                for c in 0..10 {
                    let pc = format!("{pb}/subfolder{c}");
                    specs.push((pc.clone(), true, 1, 0, None));
                    for d in 0..5 {
                        let pd = format!("{pc}/deeper_dir{d}");
                        specs.push((pd.clone(), true, 1, 0, None));
                        for _ in 0..100 {
                            let i = n;
                            n += 1;
                            let name = format!(
                                "{}_{}_{}.{}",
                                WORDS[i % WORDS.len()],
                                WORDS[(i / 7) % WORDS.len()],
                                i,
                                EXTS[(i / 3) % EXTS.len()]
                            );
                            specs.push((
                                format!("{pd}/{name}"),
                                false,
                                NOW - i as i64,
                                1000 + i as u64,
                                Some(NOW),
                            ));
                        }
                    }
                }
            }
        }
        let mut idx = FileIndex::default();
        let found: Vec<(PathBuf, Meta)> = specs
            .iter()
            .map(|(p, d, m, s, c)| {
                (
                    PathBuf::from(p),
                    Meta {
                        is_dir: *d,
                        mtime: *m,
                        size: *s,
                        created: *c,
                        cloud: false,
                    },
                )
            })
            .collect();
        idx.insert_found(&found);
        eprintln!("entries {}", idx.len());
        let sig = Sig::new(Path::new("/h"));
        let best_of = |run: &dyn Fn() -> usize| {
            (0..7)
                .map(|_| {
                    let t = Instant::now();
                    run();
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let sw = |q: &str, f: &Filters, sc: &Scope| {
            search_with(&idx, q, f, 100, &sig.get(), sc, &clock()).len()
        };
        let none = Scope::default();
        let home = Scope::of(&Where::Home, &[], Path::new("/h"));
        let newest = sorted(SortKey::Date, false);
        let byname = sorted(SortKey::Name, false);
        let pdf = Filters {
            kind: KindFilter::Is(FileKind::Pdf),
            ..Filters::default()
        };
        let home_f = Filters {
            where_: Where::Home,
            ..Filters::default()
        };
        eprintln!(
            "search vouch        {:?}",
            best_of(&|| search(&idx, "vouch", 100, &sig.get()).len())
        );
        eprintln!(
            "search e            {:?}",
            best_of(&|| search(&idx, "e", 100, &sig.get()).len())
        );
        eprintln!(
            "search re           {:?}",
            best_of(&|| search(&idx, "re", 100, &sig.get()).len())
        );
        eprintln!(
            "newest vouch        {:?}",
            best_of(&|| sw("vouch", &newest, &none))
        );
        eprintln!(
            "newest e            {:?}",
            best_of(&|| sw("e", &newest, &none))
        );
        eprintln!(
            "newest re           {:?}",
            best_of(&|| sw("re", &newest, &none))
        );
        eprintln!(
            "newest rep vou      {:?}",
            best_of(&|| sw("rep vou", &newest, &none))
        );
        eprintln!(
            "newest otchet       {:?}",
            best_of(&|| sw("otchet", &newest, &none))
        );
        eprintln!(
            "name  e             {:?}",
            best_of(&|| sw("e", &byname, &none))
        );
        eprintln!("empty pdf           {:?}", best_of(&|| sw("", &pdf, &none)));
        eprintln!(
            "empty name          {:?}",
            best_of(&|| sw("", &byname, &none))
        );
        eprintln!(
            "empty Home          {:?}",
            best_of(&|| sw("", &home_f, &home))
        );
        eprintln!(
            "vouch Home          {:?}",
            best_of(&|| sw("vouch", &home_f, &home))
        );
        eprintln!(
            "e Home newest       {:?}",
            best_of(&|| sw(
                "e",
                &Filters {
                    where_: Where::Home,
                    ..newest.clone()
                },
                &home
            ))
        );
        eprintln!(
            "rel e pdf           {:?}",
            best_of(&|| sw("e", &pdf, &none))
        );
    }

    #[test]
    #[ignore]
    fn kind_folder_package_costs() {
        use std::time::Instant;
        let tmp = crate::tempdir();
        for i in 0..5000 {
            fs::create_dir_all(tmp.path().join(format!("p{}/v{i}.d", i % 50))).unwrap();
        }
        for i in 0..20 {
            fs::create_dir_all(tmp.path().join(format!("App{i}.app/Contents"))).unwrap();
        }
        let idx = index_of(tmp.path());
        eprintln!("entries {}", idx.len());
        let sig = Sig::new(tmp.path());
        let best_of = |run: &dyn Fn() -> usize| {
            (0..5)
                .map(|_| {
                    let t = Instant::now();
                    run();
                    t.elapsed()
                })
                .min()
                .unwrap()
        };
        let folder = Filters {
            kind: KindFilter::Is(FileKind::Folder),
            ..Filters::default()
        };
        eprintln!(
            "search zzz          {:?}",
            best_of(&|| search(&idx, "zzz", 100, &sig.get()).len())
        );
        eprintln!(
            "Folder zzz          {:?}",
            best_of(&|| search_with(
                &idx,
                "zzz",
                &folder,
                100,
                &sig.get(),
                &Scope::default(),
                &clock()
            )
            .len())
        );
        eprintln!(
            "Folder empty        {:?}",
            best_of(&|| search_with(
                &idx,
                "",
                &folder,
                100,
                &sig.get(),
                &Scope::default(),
                &clock()
            )
            .len())
        );
    }
}
