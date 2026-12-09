//! The "Search Files" screen: a list the module filters itself, drawn as rows or as a grid.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use tomakast_core::{
    Accessory, Action, FieldKind, FieldValue, FormField, FormView, Icon, ListLayout, ListRow,
    ListView, MenuOption, SearchMode, ToolbarButton, ViewId,
};

use crate::filter::{
    Button, DateField, DateRange, Filters, KindFilter, SizeFilter, Sort, SortKey, Where, label,
    mb_text,
};
use crate::kinds::FileKind;
use crate::names::Places;
use crate::state::Layout;

/// The screen's view id.
pub const VIEW_ID: &str = "files/search";
/// At most this many files on the screen.
pub const LIMIT: usize = 100;
/// Tiles per row in the grid.
const GRID_COLUMNS: u8 = 5;
/// Tiles per row in Columns.
const MASONRY_COLUMNS: u8 = 5;
/// The action that cycles the layouts (`ctrl+g`).
pub const TOGGLE: &str = "toggle-layout";
/// The actions that show a given layout.
pub const SHOW_LIST: &str = "show-list";
pub const SHOW_GRID: &str = "show-grid";
pub const SHOW_ROWS: &str = "show-rows";
pub const SHOW_COLUMNS: &str = "show-columns";

/// The filter bar's buttons, in their order: `mod+1` … `mod+5`.
pub(crate) const WHERE: &str = "filter-where";
pub(crate) const KIND: &str = "filter-kind";
pub(crate) const DATE: &str = "filter-date";
pub(crate) const SIZE: &str = "filter-size";
pub(crate) const SORT: &str = "sort";
/// The five, in order.
pub(crate) const FILTER_BUTTONS: [&str; 5] = [WHERE, KIND, DATE, SIZE, SORT];
/// The custom range forms.
pub(crate) const DATE_FORM: &str = "files/date-range";
pub(crate) const SIZE_FORM: &str = "files/size-range";

/// What the Where menu offers besides Everywhere, Home folder and Choose Folder….
#[derive(Clone, Debug, Default)]
pub(crate) struct WhereChoices {
    /// iCloud Drive is indexed.
    pub icloud: bool,
    /// The `[files] roots` entries listed, as `(n, path, title)`: `n` is the entry's place
    /// in the setting, its option id `where:root:<n>`.
    pub roots: Vec<(usize, PathBuf, String)>,
    /// How paths are shown: a chosen folder shows under Choose Folder….
    pub places: Places,
}

/// What choosing a filter option does.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Choice {
    /// The filters are now these.
    Set(Filters),
    /// Custom range…: the form opens.
    DateForm,
    SizeForm,
}

const KINDS: [(&str, &str, FileKind); 10] = [
    ("folder", "Folder", FileKind::Folder),
    ("document", "Document", FileKind::Document),
    ("pdf", "PDF", FileKind::Pdf),
    ("image", "Image", FileKind::Image),
    ("video", "Video", FileKind::Video),
    ("audio", "Audio", FileKind::Audio),
    ("archive", "Archive", FileKind::Archive),
    ("spreadsheet", "Spreadsheet", FileKind::Spreadsheet),
    ("presentation", "Presentation", FileKind::Presentation),
    ("text", "Text & Code", FileKind::TextCode),
];

const DATES: [(&str, &str, DateRange); 5] = [
    ("any", "Any time", DateRange::Any),
    ("today", "Today", DateRange::Today),
    ("7", "Last 7 days", DateRange::Last7),
    ("30", "Last 30 days", DateRange::Last30),
    ("year", "This year", DateRange::ThisYear),
];

const SIZES: [(&str, &str, SizeFilter); 5] = [
    ("any", "Any size", SizeFilter::Any),
    ("lt1m", "Under 1 MB", SizeFilter::Under1M),
    ("1m-100m", "1–100 MB", SizeFilter::M1To100),
    ("100m-1g", "100 MB – 1 GB", SizeFilter::M100To1G),
    ("gt1g", "Over 1 GB", SizeFilter::Over1G),
];

/// The Sort menu: Newest and Oldest are the date key either way round; Name and Largest
/// turn round when chosen again.
const SORTS: [(&str, &str, Sort); 5] = [
    ("relevance", "Relevance", sort(SortKey::Relevance, false)),
    ("newest", "Newest", sort(SortKey::Date, false)),
    ("oldest", "Oldest", sort(SortKey::Date, true)),
    ("name", "Name", sort(SortKey::Name, false)),
    ("largest", "Largest", sort(SortKey::Size, false)),
];

/// What the Sort menu's options are also found by.
fn sort_keywords(id: &str) -> &'static [&'static str] {
    match id {
        "newest" => &["date", "recent", "latest"],
        "oldest" => &["date", "earliest"],
        "name" => &["alphabetical", "a-z"],
        "largest" => &["size", "biggest", "smallest"],
        _ => &[],
    }
}

const fn sort(key: SortKey, reversed: bool) -> Sort {
    Sort { key, reversed }
}

/// The Sort menu's option that shows `s` as current: Oldest for the date key turned round,
/// Name and Largest either way.
fn sort_id(s: Sort) -> &'static str {
    match (s.key, s.reversed) {
        (SortKey::Relevance, _) => "relevance",
        (SortKey::Date, false) => "newest",
        (SortKey::Date, true) => "oldest",
        (SortKey::Name, _) => "name",
        (SortKey::Size, _) => "largest",
    }
}

/// The Date menu's switch, at its top: which date the filter and a date sort read.
const DATE_FIELDS: [(&str, &str, DateField); 2] = [
    ("modified", "Modified", DateField::Modified),
    ("created", "Created", DateField::Created),
];

fn option(id: String, title: &str) -> MenuOption {
    MenuOption {
        id,
        title: title.to_string(),
        subtitle: None,
        icon: None,
        keywords: Vec::new(),
        picks_folder: false,
        keeps_open: false,
        checked: false,
    }
}

/// The id of the option `f` has chosen in the menu of `prefix`, among `table`.
fn chosen<T: PartialEq>(prefix: &str, table: &[(&str, &str, T)], value: &T) -> Option<String> {
    table
        .iter()
        .find(|(_, _, v)| v == value)
        .map(|(id, _, _)| format!("{prefix}:{id}"))
}

fn options<T>(prefix: &str, table: &[(&str, &str, T)]) -> Vec<MenuOption> {
    table
        .iter()
        .map(|(id, title, _)| option(format!("{prefix}:{id}"), title))
        .collect()
}

/// The filter bar for `f`: Where, Kind, Date, Size and Sort on `mod+1` … `mod+5`, each
/// labelled with its choice ([`label`]), its menu's current option selected, and active when
/// it is off its default.
pub(crate) fn bar(f: &Filters, choices: &WhereChoices) -> Vec<ToolbarButton> {
    let n = f.normalized();
    let defaults = Filters::default();

    let mut places = vec![
        option("where:everywhere".into(), "Everywhere"),
        option("where:home".into(), "Home folder"),
    ];
    if choices.icloud {
        places.push(option("where:icloud".into(), "iCloud Drive"));
    }
    places.extend(
        choices
            .roots
            .iter()
            .map(|(k, _, title)| option(format!("where:root:{k}"), title)),
    );
    // The folder chosen shows under it: two folders of the same name differ in the bar.
    let folder = match &f.where_ {
        Where::Folder(p) => Some(choices.places.shown_path(p)),
        _ => None,
    };
    places.push(MenuOption {
        picks_folder: true,
        subtitle: folder,
        ..option("where:choose".into(), "Choose Folder…")
    });
    let place = match &f.where_ {
        Where::Everywhere => Some("where:everywhere".to_string()),
        Where::Home => Some("where:home".into()),
        Where::ICloud => Some("where:icloud".into()),
        Where::Root(p) => choices
            .roots
            .iter()
            .find(|(_, path, _)| path == p)
            .map(|(k, _, _)| format!("where:root:{k}")),
        Where::Folder(_) => Some("where:choose".into()),
    };

    let mut kinds = vec![option("kind:any".into(), "Any")];
    kinds.extend(options("kind", &KINDS));
    let kind = match f.kind {
        KindFilter::Any => Some("kind:any".to_string()),
        KindFilter::Is(k) => KINDS
            .iter()
            .find(|(_, _, v)| *v == k)
            .map(|(id, _, _)| format!("kind:{id}")),
    };

    // The switch first: choosing it flips it with the menu left open. Its current side is
    // checked; the range is the option selected.
    let mut dates: Vec<MenuOption> = DATE_FIELDS
        .iter()
        .map(|(id, title, field)| MenuOption {
            keeps_open: true,
            checked: *field == f.date.field,
            ..option(format!("date:{id}"), title)
        })
        .collect();
    dates.extend(options("date", &DATES));
    dates.push(option("date:custom".into(), "Custom range…"));
    let date = match n.date.range {
        DateRange::Custom { .. } => Some("date:custom".to_string()),
        range => chosen("date", &DATES, &range),
    };

    let mut sizes = options("size", &SIZES);
    sizes.push(option("size:custom".into(), "Custom range…"));
    let size = match n.size {
        SizeFilter::Custom { .. } => Some("size:custom".to_string()),
        size => chosen("size", &SIZES, &size),
    };

    let sort = Some(format!("sort:{}", sort_id(f.sort)));

    let button = |id: &str, which: Button, key: u8, options, selected, active| ToolbarButton {
        id: id.to_string(),
        label: label(which, f),
        icon: None,
        shortcut: Some(format!("mod+{key}")),
        options,
        selected,
        active,
    };
    vec![
        button(
            WHERE,
            Button::Where,
            1,
            places,
            place,
            n.where_ != defaults.where_,
        ),
        button(KIND, Button::Kind, 2, kinds, kind, n.kind != defaults.kind),
        // The Created switch shows in the label, so it counts.
        button(
            DATE,
            Button::Date,
            3,
            dates,
            date,
            n.date.range != DateRange::Any || f.date.field != DateField::Modified,
        ),
        button(SIZE, Button::Size, 4, sizes, size, n.size != defaults.size),
        button(
            SORT,
            Button::Sort,
            5,
            sort_options(),
            sort,
            n.sort != defaults.sort,
        ),
    ]
}

fn sort_options() -> Vec<MenuOption> {
    SORTS
        .iter()
        .map(|(id, title, _)| MenuOption {
            keywords: sort_keywords(id).iter().map(|k| k.to_string()).collect(),
            ..option(format!("sort:{id}"), title)
        })
        .collect()
}

/// What choosing `option` in the menu of `button` does to `f`; `None` for an option that is
/// not in the menu. Under Where, an option that is no menu id is the path of the folder
/// picked by Choose Folder…; it is resolved as the index's paths are.
pub(crate) fn choose(
    f: &Filters,
    button: &str,
    option: &str,
    choices: &WhereChoices,
) -> Option<Choice> {
    let mut f = f.clone();
    match button {
        WHERE => {
            f.where_ = match option.strip_prefix("where:") {
                Some("everywhere") => Where::Everywhere,
                Some("home") => Where::Home,
                Some("icloud") => Where::ICloud,
                Some(rest) => {
                    let k: usize = rest.strip_prefix("root:")?.parse().ok()?;
                    let (_, path, _) = choices.roots.iter().find(|(n, _, _)| *n == k)?;
                    Where::Root(path.clone())
                }
                None => {
                    let path = Path::new(option);
                    if !path.is_absolute() {
                        return None;
                    }
                    Where::Folder(crate::rules::resolve(path.to_path_buf()))
                }
            };
        }
        KIND => {
            let id = option.strip_prefix("kind:")?;
            f.kind = if id == "any" {
                KindFilter::Any
            } else {
                KindFilter::Is(KINDS.iter().find(|(k, _, _)| *k == id)?.2)
            };
        }
        DATE => match option.strip_prefix("date:")? {
            "custom" => return Some(Choice::DateForm),
            id => match DATE_FIELDS.iter().find(|(k, _, _)| *k == id) {
                Some((_, _, field)) => f.date.field = *field,
                None => f.date.range = DATES.iter().find(|(k, _, _)| *k == id)?.2,
            },
        },
        SIZE => match option.strip_prefix("size:")? {
            "custom" => return Some(Choice::SizeForm),
            id => f.size = SIZES.iter().find(|(k, _, _)| *k == id)?.2,
        },
        SORT => {
            let id = option.strip_prefix("sort:")?;
            let chosen = SORTS.iter().find(|(k, _, _)| *k == id)?.2;
            // The current option again turns it round (Newest to Oldest and back, Name to
            // Z–A, Largest to smallest first); Relevance has no direction.
            f.sort = if id == sort_id(f.sort) && chosen.key != SortKey::Relevance {
                Sort {
                    reversed: !f.sort.reversed,
                    ..f.sort
                }
            } else {
                chosen
            };
        }
        _ => return None,
    }
    Some(Choice::Set(f))
}

fn form_field(id: &str, label: &str, kind: FieldKind, error: Option<String>) -> FormField {
    FormField {
        id: id.to_string(),
        label: label.to_string(),
        kind,
        error,
    }
}

/// The values of a submitted form by field id.
fn submitted<'a>(values: &'a [(String, FieldValue)], id: &str) -> Option<&'a FieldValue> {
    values.iter().find(|(k, _)| k == id).map(|(_, v)| v)
}

fn date_fields(from: Option<String>, to: Option<String>, errors: [Option<String>; 2]) -> FormView {
    let [from_error, to_error] = errors;
    FormView {
        id: ViewId(DATE_FORM.to_string()),
        title: "Custom Date Range".to_string(),
        fields: vec![
            form_field("from", "From", FieldKind::Date { value: from }, from_error),
            form_field("to", "To", FieldKind::Date { value: to }, to_error),
        ],
        submit_title: "Apply".to_string(),
    }
}

/// The custom date range form, on `range` when it is a custom one. Either end may be left
/// empty.
pub(crate) fn date_form(range: DateRange) -> FormView {
    let iso = |d: Option<NaiveDate>| d.map(|d| d.format("%Y-%m-%d").to_string());
    let (from, to) = match range {
        DateRange::Custom { from, to } => (iso(from), iso(to)),
        _ => (None, None),
    };
    date_fields(from, to, [None, None])
}

/// The range the date form was submitted with, or the form again with what is wrong: a date
/// that does not read, or `to` before `from`.
pub(crate) fn read_date_form(values: &[(String, FieldValue)]) -> Result<DateRange, FormView> {
    let raw = |id: &str| match submitted(values, id) {
        Some(FieldValue::Date(Some(d))) | Some(FieldValue::Text(d)) if !d.trim().is_empty() => {
            Some(d.trim().to_string())
        }
        _ => None,
    };
    let (from_raw, to_raw) = (raw("from"), raw("to"));
    let parse = |d: &Option<String>| match d {
        None => Ok(None),
        Some(d) => NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map(Some)
            .map_err(|_| "Not a date".to_string()),
    };
    let (from, to) = (parse(&from_raw), parse(&to_raw));
    let errors = match (&from, &to) {
        (Ok(Some(a)), Ok(Some(b))) if b < a => [None, Some("Must not be before From".into())],
        _ => [from.as_ref().err().cloned(), to.as_ref().err().cloned()],
    };
    match (from, to) {
        (Ok(from), Ok(to)) if errors == [None, None] => Ok(DateRange::Custom { from, to }),
        _ => Err(date_fields(from_raw, to_raw, errors)),
    }
}

fn size_fields(min: String, max: String, errors: [Option<String>; 2]) -> FormView {
    let [min_error, max_error] = errors;
    let text = |value: String, placeholder: &str| FieldKind::Text {
        value,
        placeholder: placeholder.to_string(),
    };
    FormView {
        id: ViewId(SIZE_FORM.to_string()),
        title: "Custom Size Range".to_string(),
        fields: vec![
            form_field("min", "Min (MB)", text(min, "No minimum"), min_error),
            form_field("max", "Max (MB)", text(max, "No maximum"), max_error),
        ],
        submit_title: "Apply".to_string(),
    }
}

/// The custom size range form, on `size` when it is a custom one. Either end may be left
/// empty.
pub(crate) fn size_form(size: SizeFilter) -> FormView {
    let text = |bytes: Option<u64>| bytes.map_or(String::new(), mb_text);
    let (min, max) = match size {
        SizeFilter::Custom { min, max } => (text(min), text(max)),
        _ => (String::new(), String::new()),
    };
    size_fields(min, max, [None, None])
}

/// A number of MB as typed, `.` or `,` before the decimals, in bytes (to the nearest byte);
/// `None` for anything else, a sign or an exponent included.
fn mb_bytes(text: &str) -> Option<u64> {
    let text = text.replace(',', ".");
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let points = text.bytes().filter(|b| *b == b'.').count();
    if digits == 0 || points > 1 || digits + points != text.len() {
        return None;
    }
    let bytes = (text.parse::<f64>().ok()? * 1e6).round();
    (bytes < u64::MAX as f64).then_some(bytes as u64)
}

/// The range the size form was submitted with, or the form again with what is wrong: a value
/// that is not a number of MB, or Min above Max.
pub(crate) fn read_size_form(values: &[(String, FieldValue)]) -> Result<SizeFilter, FormView> {
    let raw = |id: &str| match submitted(values, id) {
        Some(FieldValue::Text(t)) => t.clone(),
        _ => String::new(),
    };
    let (min_raw, max_raw) = (raw("min"), raw("max"));
    let parse = |t: &str| match t.trim() {
        "" => Ok(None),
        t => mb_bytes(t)
            .map(Some)
            .ok_or_else(|| "Enter a number of MB".to_string()),
    };
    let (min, max) = (parse(&min_raw), parse(&max_raw));
    let errors = match (&min, &max) {
        (Ok(Some(a)), Ok(Some(b))) if b < a => [None, Some("Must not be below Min".into())],
        _ => [min.as_ref().err().cloned(), max.as_ref().err().cloned()],
    };
    match (min, max) {
        (Ok(min), Ok(max)) if errors == [None, None] => Ok(SizeFilter::Custom { min, max }),
        _ => Err(size_fields(min_raw, max_raw, errors)),
    }
}

/// A file size in decimal units: "512 B", "512 KB", "3.4 MB", "1.2 GB".
pub(crate) fn size_label(bytes: u64) -> String {
    if bytes < 1_000 {
        return format!("{bytes} B");
    }
    let kb = (bytes as f64 / 1e3).round();
    if kb < 1_000.0 {
        return format!("{kb} KB");
    }
    let mb = bytes as f64 / 1e6;
    if (mb * 10.0).round() < 10_000.0 {
        return format!("{mb:.1} MB");
    }
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// The layout the action `id` shows, when it is one of the four explicit ones.
pub(crate) fn shown_by(id: &str) -> Option<Layout> {
    match id {
        SHOW_LIST => Some(Layout::List),
        SHOW_GRID => Some(Layout::Grid),
        SHOW_ROWS => Some(Layout::Rows),
        SHOW_COLUMNS => Some(Layout::Columns),
        _ => None,
    }
}

/// The screen with `rows` (at most [`LIMIT`]) for `query` at `revision`, under the filter
/// bar `filters` (see [`bar`]); `busy` while there is no index yet (the busy line shows under
/// the header).
pub fn view(
    query: &str,
    revision: u64,
    mut rows: Vec<ListRow>,
    layout: Layout,
    busy: bool,
    filters: Vec<ToolbarButton>,
) -> ListView {
    rows.truncate(LIMIT);
    ListView {
        filters,
        id: ViewId(VIEW_ID.to_string()),
        title: "Search Files".to_string(),
        placeholder: "Search files…".to_string(),
        search: SearchMode::Module,
        query: query.to_string(),
        revision,
        rows,
        show_detail: false,
        layout: match layout {
            Layout::List => ListLayout::Rows,
            Layout::Grid => ListLayout::Grid {
                columns: GRID_COLUMNS,
            },
            Layout::Rows => ListLayout::Justified,
            Layout::Columns => ListLayout::Masonry {
                columns: MASONRY_COLUMNS,
            },
        },
        footer_action: Some(TOGGLE.to_string()),
        busy,
    }
}

/// The actions of a file or folder row on the screen: those of every file row, then the
/// cycle (`ctrl+g`, named for the layout it leads to), then the other two layouts.
pub(crate) fn row_actions(layout: Layout) -> Vec<Action> {
    let show = |layout: Layout, shortcut: Option<&str>| {
        let (id, name) = match layout {
            Layout::List => (SHOW_LIST, "List"),
            Layout::Grid => (SHOW_GRID, "Grid"),
            Layout::Rows => (SHOW_ROWS, "Rows"),
            Layout::Columns => (SHOW_COLUMNS, "Columns"),
        };
        Action {
            id: shortcut.map_or(id, |_| TOGGLE).to_string(),
            title: format!("Show as {name}"),
            shortcut: shortcut.map(str::to_string),
        }
    };
    let next = layout.next();
    let mut actions = crate::path_actions();
    actions.push(show(next, Some("ctrl+g")));
    actions.extend(
        [Layout::List, Layout::Grid, Layout::Rows, Layout::Columns]
            .into_iter()
            .filter(|other| *other != layout && *other != next)
            .map(|other| show(other, None)),
    );
    actions
}

/// What a row shows of a file or folder.
pub(crate) struct Shown {
    /// The local part of the item id.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    /// The type icon; outside the list, the thumbnail when there is one.
    pub icon: Icon,
    /// Width over height of the thumbnail when `icon` is one; otherwise `None`.
    pub aspect: Option<f32>,
    /// The text at the row's end: the date the sort reads, or the size under a size sort
    /// (see `FilesModule::screen_rows`). Empty when unknown: then the row shows none.
    pub accessory: String,
}

pub(crate) fn row(shown: Shown, layout: Layout) -> ListRow {
    ListRow {
        id: shown.id,
        section: None,
        title: shown.title,
        subtitle: Some(shown.subtitle),
        icon: Some(shown.icon),
        // No date when the time is unknown.
        accessories: if shown.accessory.is_empty() {
            Vec::new()
        } else {
            vec![Accessory::Text(shown.accessory)]
        },
        detail_markdown: None,
        detail_fields: Vec::new(),
        aspect: shown.aspect,
        actions: row_actions(layout),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_modified_time_shows_no_date() {
        let shown = Shown {
            id: "0".repeat(32),
            title: "old.txt".into(),
            subtitle: "~".into(),
            icon: Icon::Named("text-plain".into()),
            aspect: None,
            accessory: String::new(),
        };
        assert!(row(shown, Layout::List).accessories.is_empty());
    }

    #[test]
    fn screen_view_shape() {
        let shown = |n: usize| Shown {
            id: format!("{n:032x}"),
            title: format!("{n}.txt"),
            subtitle: "~".into(),
            icon: Icon::Named("text-plain".into()),
            aspect: None,
            accessory: "Today 14:05".into(),
        };
        let rows: Vec<ListRow> = (0..LIMIT + 5)
            .map(|n| row(shown(n), Layout::List))
            .collect();
        let list = view("fire", 7, rows, Layout::List, false, Vec::new());
        assert_eq!(list.id, ViewId(VIEW_ID.into()));
        assert_eq!(list.title, "Search Files");
        assert_eq!(list.placeholder, "Search files…");
        assert_eq!(list.search, SearchMode::Module);
        assert_eq!(list.query, "fire");
        assert_eq!(list.revision, 7);
        assert_eq!(list.layout, ListLayout::Rows);
        assert!(!list.show_detail);
        assert_eq!(list.rows.len(), LIMIT);
        let first = &list.rows[0];
        assert_eq!(first.id, format!("{:032x}", 0));
        assert_eq!(first.title, "0.txt");
        assert_eq!(first.subtitle.as_deref(), Some("~"));
        assert_eq!(first.icon, Some(Icon::Named("text-plain".into())));
        assert_eq!(first.accessories, [Accessory::Text("Today 14:05".into())]);
        assert_eq!(first.section, None);

        let grid = view(
            "",
            0,
            vec![row(shown(1), Layout::Grid)],
            Layout::Grid,
            false,
            Vec::new(),
        );
        assert_eq!(grid.layout, ListLayout::Grid { columns: 5 });
    }

    #[test]
    fn row_actions_cycle_and_list_the_others() {
        use Layout::{Columns, Grid, List, Rows};
        let expect = |layout: Layout, toggle: &str, others: &[(&str, &str)]| {
            let actions = row_actions(layout);
            let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();
            let mut expected = vec!["open"];
            if cfg!(any(target_os = "linux", target_os = "macos")) {
                expected.push(tomakast_core::PREVIEW_ACTION);
            }
            expected.extend(["reveal", "copy-path"]);
            if cfg!(target_os = "linux") {
                expected.push("open-with");
            }
            expected.push(TOGGLE);
            expected.extend(others.iter().map(|(id, _)| *id));
            assert_eq!(ids, expected, "{layout:?}");
            let n = others.len();
            let tail = &actions[actions.len() - n - 1..];
            assert_eq!(tail[0].title, toggle, "{layout:?}");
            assert_eq!(tail[0].shortcut.as_deref(), Some("ctrl+g"));
            for (action, (_, title)) in tail[1..].iter().zip(others) {
                assert_eq!(action.title, *title, "{layout:?}");
                assert_eq!(action.shortcut, None);
            }
        };
        expect(
            List,
            "Show as Grid",
            &[
                (SHOW_ROWS, "Show as Rows"),
                (SHOW_COLUMNS, "Show as Columns"),
            ],
        );
        expect(
            Grid,
            "Show as Rows",
            &[
                (SHOW_LIST, "Show as List"),
                (SHOW_COLUMNS, "Show as Columns"),
            ],
        );
        expect(
            Rows,
            "Show as Columns",
            &[(SHOW_LIST, "Show as List"), (SHOW_GRID, "Show as Grid")],
        );
        expect(
            Columns,
            "Show as List",
            &[(SHOW_GRID, "Show as Grid"), (SHOW_ROWS, "Show as Rows")],
        );
    }

    #[test]
    fn rows_and_columns_map_to_their_list_layouts() {
        let rows = view("", 0, Vec::new(), Layout::Rows, false, Vec::new());
        assert_eq!(rows.layout, ListLayout::Justified);
        let columns = view("", 0, Vec::new(), Layout::Columns, false, Vec::new());
        assert_eq!(columns.layout, ListLayout::Masonry { columns: 5 });
    }

    #[test]
    fn screen_has_five_filter_buttons_with_labels_and_shortcuts() {
        let buttons = bar(&Filters::default(), &WhereChoices::default());
        let ids: Vec<&str> = buttons.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, [WHERE, KIND, DATE, SIZE, SORT]);
        assert_eq!(
            ids,
            [
                "filter-where",
                "filter-kind",
                "filter-date",
                "filter-size",
                "sort"
            ]
        );
        let labels: Vec<&str> = buttons.iter().map(|b| b.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Everywhere",
                "Any kind",
                "Any time",
                "Any size",
                "Relevance"
            ]
        );
        for (n, b) in buttons.iter().enumerate() {
            let keys = format!("mod+{}", n + 1);
            assert_eq!(b.shortcut.as_deref(), Some(keys.as_str()));
            // The keys are ones an action may take.
            let action = Action {
                id: b.id.clone(),
                title: b.label.clone(),
                shortcut: b.shortcut.clone(),
            };
            assert!(matches!(action.hotkey(), Some(Ok(_))), "{keys}");
            assert!(!b.active, "{}", b.id);
        }
        let selected: Vec<Option<&str>> = buttons.iter().map(|b| b.selected.as_deref()).collect();
        assert_eq!(
            selected,
            [
                Some("where:everywhere"),
                Some("kind:any"),
                Some("date:any"),
                Some("size:any"),
                Some("sort:relevance")
            ]
        );
        let options = |n: usize| -> Vec<(&str, &str)> {
            buttons[n]
                .options
                .iter()
                .map(|o| (o.id.as_str(), o.title.as_str()))
                .collect()
        };
        assert_eq!(
            options(0),
            [
                ("where:everywhere", "Everywhere"),
                ("where:home", "Home folder"),
                ("where:choose", "Choose Folder…")
            ]
        );
        assert!(buttons[0].options[2].picks_folder);
        assert!(
            buttons
                .iter()
                .flat_map(|b| &b.options)
                .filter(|o| o.picks_folder)
                .count()
                == 1
        );
        let ids = |n: usize| -> Vec<&str> { options(n).into_iter().map(|(id, _)| id).collect() };
        assert_eq!(
            ids(1),
            [
                "kind:any",
                "kind:folder",
                "kind:document",
                "kind:pdf",
                "kind:image",
                "kind:video",
                "kind:audio",
                "kind:archive",
                "kind:spreadsheet",
                "kind:presentation",
                "kind:text"
            ]
        );
        assert_eq!(options(1)[0].1, "Any");
        assert_eq!(options(1)[10].1, "Text & Code");
        assert_eq!(
            options(2),
            [
                ("date:modified", "Modified"),
                ("date:created", "Created"),
                ("date:any", "Any time"),
                ("date:today", "Today"),
                ("date:7", "Last 7 days"),
                ("date:30", "Last 30 days"),
                ("date:year", "This year"),
                ("date:custom", "Custom range…"),
            ]
        );
        // Only the switch leaves the menu open.
        let open: Vec<&str> = buttons
            .iter()
            .flat_map(|b| &b.options)
            .filter(|o| o.keeps_open)
            .map(|o| o.id.as_str())
            .collect();
        assert_eq!(open, ["date:modified", "date:created"]);
        assert_eq!(
            options(3),
            [
                ("size:any", "Any size"),
                ("size:lt1m", "Under 1 MB"),
                ("size:1m-100m", "1–100 MB"),
                ("size:100m-1g", "100 MB – 1 GB"),
                ("size:gt1g", "Over 1 GB"),
                ("size:custom", "Custom range…")
            ]
        );
        assert_eq!(
            options(4),
            [
                ("sort:relevance", "Relevance"),
                ("sort:newest", "Newest"),
                ("sort:oldest", "Oldest"),
                ("sort:name", "Name"),
                ("sort:largest", "Largest")
            ]
        );
    }

    /// The Sort menu as the spec gives it: Newest and Oldest are the date key either way
    /// round, the current option again turns it round, and the menu marks the option the
    /// sort is at.
    #[test]
    fn sort_menu_chooses_and_reverses() {
        let pick = |f: &Filters, id: &str| -> Filters {
            match choose(f, SORT, id, &WhereChoices::default()) {
                Some(Choice::Set(f)) => f,
                other => panic!("{id}: {other:?}"),
            }
        };
        let shown = |f: &Filters| {
            let b = &bar(f, &WhereChoices::default())[4];
            (b.label.clone(), b.selected.clone().unwrap())
        };
        let steps = [
            ("sort:newest", "Newest ↓", "sort:newest"),
            ("sort:newest", "Oldest ↑", "sort:oldest"),
            ("sort:oldest", "Newest ↓", "sort:newest"),
            ("sort:oldest", "Oldest ↑", "sort:oldest"),
            ("sort:name", "Name A–Z", "sort:name"),
            ("sort:name", "Name Z–A", "sort:name"),
            ("sort:largest", "Largest ↓", "sort:largest"),
            ("sort:largest", "Smallest ↑", "sort:largest"),
            ("sort:largest", "Largest ↓", "sort:largest"),
            ("sort:newest", "Newest ↓", "sort:newest"),
            ("sort:relevance", "Relevance", "sort:relevance"),
            ("sort:relevance", "Relevance", "sort:relevance"),
        ];
        let mut f = Filters::default();
        for (id, label, selected) in steps {
            f = pick(&f, id);
            assert_eq!(shown(&f), (label.to_string(), selected.to_string()), "{id}");
        }
        assert_eq!(f.sort, Sort::default());
        // The menu's filter finds them by their titles, and by what they sort by.
        let menu = sort_options();
        let found = |text: &str| -> Vec<&str> {
            menu.iter()
                .filter(|o| {
                    std::iter::once(&o.title)
                        .chain(&o.keywords)
                        .any(|t| t.to_lowercase().contains(text))
                })
                .map(|o| o.id.as_str())
                .collect()
        };
        assert_eq!(found("new"), ["sort:newest"]);
        assert_eq!(found("old"), ["sort:oldest"]);
        assert_eq!(found("lar"), ["sort:largest"]);
        assert_eq!(found("size"), ["sort:largest"]);
    }

    /// The switch at the top of the Date menu chooses the date and keeps the range: the range
    /// is selected, the switch's current side checked.
    #[test]
    fn date_switch_is_a_pair_marked_as_current() {
        let pick = |f: &Filters, id: &str| -> Filters {
            match choose(f, DATE, id, &WhereChoices::default()) {
                Some(Choice::Set(f)) => f,
                other => panic!("{id}: {other:?}"),
            }
        };
        let date = |f: &Filters| bar(f, &WhereChoices::default())[2].clone();
        let checked = |f: &Filters| -> Vec<String> {
            date(f)
                .options
                .iter()
                .filter(|o| o.checked)
                .map(|o| o.id.clone())
                .collect()
        };
        let week = pick(&Filters::default(), "date:7");
        assert_eq!(date(&week).selected.as_deref(), Some("date:7"));
        assert_eq!(checked(&week), ["date:modified"]);
        let created = pick(&week, "date:created");
        assert_eq!(created.date.field, DateField::Created);
        assert_eq!(created.date.range, DateRange::Last7);
        assert_eq!(date(&created).label, "Created: Last 7 days");
        assert_eq!(date(&created).selected.as_deref(), Some("date:7"));
        assert_eq!(checked(&created), ["date:created"]);
        // Chosen again it stays.
        assert_eq!(pick(&created, "date:created"), created);
        let back = pick(&created, "date:modified");
        assert_eq!(back, week);
        assert!(choose(&week, DATE, "date:switch", &WhereChoices::default()).is_none());
    }

    /// Two chosen folders of the same name give two bars: Choose Folder… shows the one chosen,
    /// as subtitles show paths, while it stays the option the menu marks.
    #[test]
    fn choose_folder_shows_the_folder_chosen() {
        let choices = WhereChoices {
            places: Places {
                home: PathBuf::from("/h"),
                cloud: Vec::new(),
            },
            ..WhereChoices::default()
        };
        let at = |p: &str| Filters {
            where_: Where::Folder(PathBuf::from(p)),
            ..Filters::default()
        };
        let place = |f: &Filters| bar(f, &choices).swap_remove(0);
        let (a, b) = (place(&at("/h/a/Photos")), place(&at("/srv/Photos")));
        assert_eq!(a.label, b.label);
        assert_ne!(a, b);
        let choose = |b: &ToolbarButton| b.options.last().unwrap().clone();
        assert_eq!(choose(&a).subtitle.as_deref(), Some("~/a/Photos"));
        assert_eq!(choose(&b).subtitle.as_deref(), Some("/srv/Photos"));
        assert_eq!(a.selected.as_deref(), Some("where:choose"));
        assert_eq!(choose(&place(&Filters::default())).subtitle, None);
    }

    #[test]
    fn a_button_off_its_default_is_active() {
        use crate::filter::{DateField, KindFilter, Sort, SortKey, Where};
        use crate::kinds::FileKind;
        let active = |f: &Filters| -> Vec<bool> {
            bar(f, &WhereChoices::default())
                .iter()
                .map(|b| b.active)
                .collect()
        };
        let mut f = Filters {
            where_: Where::Home,
            kind: KindFilter::Is(FileKind::Pdf),
            ..Filters::default()
        };
        assert_eq!(active(&f), [true, true, false, false, false]);
        f = Filters::default();
        // The switch alone shows in the label, so the button is set.
        f.date.field = DateField::Created;
        f.size = SizeFilter::Custom {
            min: None,
            max: None,
        };
        f.sort = Sort {
            key: SortKey::Name,
            reversed: false,
        };
        assert_eq!(active(&f), [false, false, true, false, true]);
    }

    #[test]
    fn size_form_reads_decimal_mb() {
        let read = |min: &str, max: &str| {
            read_size_form(&[
                ("min".into(), FieldValue::Text(min.into())),
                ("max".into(), FieldValue::Text(max.into())),
            ])
        };
        assert_eq!(
            read("0.5", ""),
            Ok(SizeFilter::Custom {
                min: Some(500_000),
                max: None
            })
        );
        // A comma as the decimal separator.
        assert_eq!(
            read("", " 1,5 "),
            Ok(SizeFilter::Custom {
                min: None,
                max: Some(1_500_000)
            })
        );
        assert_eq!(
            read("2", "10"),
            Ok(SizeFilter::Custom {
                min: Some(2_000_000),
                max: Some(10_000_000)
            })
        );
        for bad in ["-1", "abc", "1.2.3", ".", "1e3", "+1", "inf", "NaN"] {
            let form = read(bad, "").unwrap_err();
            assert!(form.fields[0].error.is_some(), "{bad}");
        }
        // The form opens on the range set, in MB.
        let form = size_form(SizeFilter::Custom {
            min: Some(500_000),
            max: Some(10_000_000),
        });
        let values: Vec<&str> = form
            .fields
            .iter()
            .map(|f| match &f.kind {
                FieldKind::Text { value, .. } => value.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(values, ["0.5", "10"]);
    }

    #[test]
    fn sizes_read_in_decimal_units() {
        for (bytes, text) in [
            (0, "0 B"),
            (999, "999 B"),
            (1_000, "1 KB"),
            (512_000, "512 KB"),
            (999_499, "999 KB"),
            (999_500, "1.0 MB"),
            (3_400_000, "3.4 MB"),
            (999_949_999, "999.9 MB"),
            (999_950_000, "1.0 GB"),
            (1_200_000_000, "1.2 GB"),
        ] {
            assert_eq!(size_label(bytes), text, "{bytes}");
        }
    }
}
