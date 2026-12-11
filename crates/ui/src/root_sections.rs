//! The sections of the root list: which section labels and hits it shows, in
//! which order. Pure, so it is unit-tested apart from the view.

use tomakast_core::{ItemId, ItemKind, PinEntry, PinsLayout};

use crate::strip::keys::Key;
use crate::theme::SUGGESTIONS_MAX;

/// One line of the root list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RootRow {
    /// A section label; never selectable.
    Label(&'static str),
    /// Index into the hits the rows were built from.
    Hit(usize),
    /// The pinned hits drawn as tiles, in pin order: indices into the hits.
    PinGrid(Vec<usize>),
}

impl RootRow {
    /// The hits this row shows, in order; none for a label.
    pub(crate) fn hits(&self) -> &[usize] {
        match self {
            RootRow::Hit(ix) => std::slice::from_ref(ix),
            RootRow::PinGrid(hits) => hits,
            RootRow::Label(_) => &[],
        }
    }
}

/// What the root list reads of a hit.
pub(crate) struct RootKey<'a> {
    pub(crate) kind: ItemKind,
    pub(crate) title: &'a str,
    /// Whether the item has usage.
    pub(crate) used: bool,
    /// Its place among the pins; `None`: not pinned.
    pub(crate) pin: Option<usize>,
}

/// The root list for `hits` (in rank order).
///
/// A typed query is one "Results" section in rank order. The empty query
/// shows, with `pins_on_home`, "Pinned": the pinned hits in pin order, a row each, or one
/// [`RootRow::PinGrid`] of them all in the Grid `layout`. Then
/// "Suggestions": up to [`SUGGESTIONS_MAX`] hits with any usage, by rank; then
/// one section per kind for the other hits, by lowercase title. No hit is
/// listed twice, and empty sections are left out. A pinned hit is in "Pinned"
/// only; with pins off, a pinned file or folder is not listed on the empty
/// query at all.
pub(crate) fn root_rows(
    hits: &[RootKey],
    query_empty: bool,
    pins_on_home: bool,
    layout: PinsLayout,
) -> Vec<RootRow> {
    let mut rows = Vec::with_capacity(hits.len() + 4);
    if !query_empty {
        if !hits.is_empty() {
            rows.push(RootRow::Label(RESULTS));
            rows.extend((0..hits.len()).map(RootRow::Hit));
        }
        return rows;
    }
    let mut taken: Vec<bool> = hits
        .iter()
        .map(|h| {
            h.pin.is_some() && (pins_on_home || matches!(h.kind, ItemKind::File | ItemKind::Folder))
        })
        .collect();
    if pins_on_home {
        let mut pinned: Vec<(usize, usize)> = hits
            .iter()
            .enumerate()
            .filter_map(|(ix, h)| h.pin.map(|pin| (pin, ix)))
            .collect();
        pinned.sort_unstable();
        if !pinned.is_empty() {
            rows.push(RootRow::Label(PINNED));
            let pinned = pinned.into_iter().map(|(_, ix)| ix);
            match layout {
                PinsLayout::List => rows.extend(pinned.map(RootRow::Hit)),
                PinsLayout::Grid => rows.push(RootRow::PinGrid(pinned.collect())),
            }
        }
    }
    let first_suggestion = rows.len();
    let suggestions = hits
        .iter()
        .enumerate()
        .filter(|(ix, h)| h.used && !taken[*ix])
        .take(SUGGESTIONS_MAX)
        .map(|(ix, _)| ix)
        .collect::<Vec<_>>();
    for ix in suggestions {
        if rows.len() == first_suggestion {
            rows.push(RootRow::Label(SUGGESTIONS));
        }
        taken[ix] = true;
        rows.push(RootRow::Hit(ix));
    }
    // The rest by kind section, then by title; the lowercase title is
    // computed once per hit, not once per comparison.
    let mut rest: Vec<((u8, &'static str), String, usize)> = hits
        .iter()
        .enumerate()
        .filter(|(ix, _)| !taken[*ix])
        .map(|(ix, h)| (kind_section(h.kind), h.title.to_lowercase(), ix))
        .collect();
    rest.sort_unstable();
    let mut section = None;
    for ((_, label), _, ix) in rest {
        if section != Some(label) {
            section = Some(label);
            rows.push(RootRow::Label(label));
        }
        rows.push(RootRow::Hit(ix));
    }
    rows
}

/// Where a key takes the selection from tile `at` of a grid of `count` tiles, `per_line` to
/// a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GridStep {
    /// To tile `usize`.
    To(usize),
    /// Off the grid, up: as Up from the first row of a list.
    Above,
    /// Off the grid, down: to the row under it.
    Below,
}

/// The tile Left, Right, Up or Down (`key`) selects from tile `at`: Left and Right step
/// through the tiles in reading order, Up and Down move a line, and down into a short last
/// line lands on its last tile. Past the first tile or line the selection leaves the grid
/// above, past the last below. Any other key keeps the tile.
pub(crate) fn grid_step(count: usize, per_line: usize, at: usize, key: Key) -> GridStep {
    let per_line = per_line.max(1);
    let last = count.saturating_sub(1);
    match key {
        Key::Left => at.checked_sub(1).map_or(GridStep::Above, GridStep::To),
        Key::Right if at < last => GridStep::To(at + 1),
        Key::Right => GridStep::Below,
        Key::Up if at >= per_line => GridStep::To(at - per_line),
        Key::Up => GridStep::Above,
        Key::Down if at / per_line < last / per_line => GridStep::To((at + per_line).min(last)),
        Key::Down => GridStep::Below,
        _ => GridStep::To(at),
    }
}

/// The title and kind of the row that stands for a pin whose item is not indexed: a file's
/// name and kind File, else the id's fallback title.
pub(crate) fn missing_pin(entry: &PinEntry, id: &ItemId) -> (String, ItemKind) {
    match entry {
        PinEntry::File(path) => (
            path.file_name()
                .map_or_else(|| id.fallback_title(), |n| n.to_string_lossy().into_owned()),
            ItemKind::File,
        ),
        PinEntry::Item(_) => (id.fallback_title(), ItemKind::Command),
    }
}

const PINNED: &str = "Pinned";
const RESULTS: &str = "Results";
const SUGGESTIONS: &str = "Suggestions";
const APPLICATIONS: &str = "Applications";
const COMMANDS: &str = "Commands";
const FILES: &str = "Files";

/// The section of the empty query's list that holds items of `kind`: its
/// place among the kind sections and its label.
fn kind_section(kind: ItemKind) -> (u8, &'static str) {
    match kind {
        ItemKind::Application => (0, APPLICATIONS),
        ItemKind::Command | ItemKind::Fallback => (1, COMMANDS),
        ItemKind::File | ItemKind::Folder => (2, FILES),
    }
}

/// The kind of a root item, as its row shows it on the right.
pub(crate) fn kind_label(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Application => "Application",
        ItemKind::Command | ItemKind::Fallback => "Command",
        ItemKind::File => "File",
        ItemKind::Folder => "Folder",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strip::keys::Key;
    use ItemKind::{Application as App, Command as Cmd};
    use RootRow::{Hit, Label};

    fn key(kind: ItemKind, title: &str, used: bool, pin: Option<usize>) -> RootKey<'_> {
        RootKey {
            kind,
            title,
            used,
            pin,
        }
    }

    fn keys<'a>(hits: &[(ItemKind, &'a str, bool)]) -> Vec<RootKey<'a>> {
        hits.iter().map(|&(k, t, u)| key(k, t, u, None)).collect()
    }

    /// A typed query is one "Results" section; the empty query shows the used items as
    /// "Suggestions" (at most 8; a dynamic hit has no usage, the caller passes `false`), then
    /// a section per kind, each sorted alphabetically ignoring case; empty sections are left
    /// out; files and folders share one section.
    #[test]
    fn root_rows_are_suggestions_then_kind_sections() {
        let ten: Vec<_> = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"]
            .iter()
            .enumerate()
            .map(|(ix, title)| (if ix % 2 == 0 { App } else { Cmd }, *title, true))
            .collect();
        let mut ten_rows = vec![Label("Suggestions")];
        ten_rows.extend((0..8).map(Hit));
        ten_rows.extend([Label("Applications"), Hit(8), Label("Commands"), Hit(9)]);
        // (name, hits, query empty, rows)
        let cases: Vec<(&str, Vec<_>, bool, Vec<RootRow>)> = vec![
            (
                "typed query",
                vec![
                    (Cmd, "Zeta", true),
                    (App, "Alpha", true),
                    (App, "Beta", true),
                ],
                false,
                vec![Label("Results"), Hit(0), Hit(1), Hit(2)],
            ),
            (
                "suggestions then kinds",
                vec![
                    (App, "Firefox", true),
                    (Cmd, "Demo: List", true),
                    (App, "Dolphin", false),
                    (Cmd, "Demo: Form", false),
                ],
                true,
                vec![
                    Label("Suggestions"),
                    Hit(0),
                    Hit(1),
                    Label("Applications"),
                    Hit(2),
                    Label("Commands"),
                    Hit(3),
                ],
            ),
            (
                "kind sections alphabetical ignoring case",
                vec![
                    (Cmd, "zoo", false),
                    (App, "beta", false),
                    (Cmd, "Alpha", false),
                    (App, "Alpha", false),
                ],
                true,
                vec![
                    Label("Applications"),
                    Hit(3),
                    Hit(1),
                    Label("Commands"),
                    Hit(2),
                    Hit(0),
                ],
            ),
            ("suggestions capped at 8", ten, true, ten_rows),
            (
                "a dynamic hit is not a suggestion",
                vec![(Cmd, "2 + 2", false), (App, "Firefox", true)],
                true,
                vec![Label("Suggestions"), Hit(1), Label("Commands"), Hit(0)],
            ),
            ("nothing, empty query", vec![], true, vec![]),
            ("nothing, typed query", vec![], false, vec![]),
            (
                "no usage: no suggestions, no commands: no commands section",
                vec![(App, "Files", false)],
                true,
                vec![Label("Applications"), Hit(0)],
            ),
            (
                "usage only: no kind sections",
                vec![(Cmd, "Demo", true)],
                true,
                vec![Label("Suggestions"), Hit(0)],
            ),
        ];
        for (name, hits, query_empty, rows) in cases {
            assert_eq!(
                root_rows(&keys(&hits), query_empty, true, PinsLayout::List),
                rows,
                "{name}"
            );
        }
        assert_eq!(kind_section(ItemKind::File), (2, "Files"));
        assert_eq!(kind_section(ItemKind::Folder), (2, "Files"));
    }

    #[test]
    fn no_item_twice() {
        let hits: Vec<_> = (0..20)
            .map(|ix| {
                let kind = if ix % 3 == 0 { Cmd } else { App };
                (kind, "same", ix % 2 == 0)
            })
            .collect();

        for query_empty in [true, false] {
            let mut listed: Vec<usize> =
                root_rows(&keys(&hits), query_empty, true, PinsLayout::List)
                    .into_iter()
                    .flat_map(|row| row.hits().to_vec())
                    .collect();
            listed.sort_unstable();
            assert_eq!(listed, (0..20).collect::<Vec<_>>());
        }
    }

    use ItemKind::File;
    use tomakast_core::file_item_id;

    fn pin_hits() -> Vec<RootKey<'static>> {
        vec![
            key(App, "A", true, None),
            key(File, "F", false, Some(1)),
            key(App, "B", false, Some(0)),
        ]
    }

    #[test]
    fn pinned_section_first_in_pin_order() {
        assert_eq!(
            root_rows(&pin_hits(), true, true, PinsLayout::List),
            vec![
                Label("Pinned"),
                Hit(2),
                Hit(1),
                Label("Suggestions"),
                Hit(0)
            ]
        );
    }

    #[test]
    fn grid_layout_tiles_the_pins_in_pin_order() {
        assert_eq!(
            root_rows(&pin_hits(), true, true, PinsLayout::Grid),
            vec![
                Label("Pinned"),
                RootRow::PinGrid(vec![2, 1]),
                Label("Suggestions"),
                Hit(0)
            ]
        );
    }

    #[test]
    fn pins_off_drops_pinned_files() {
        let rows = root_rows(&pin_hits(), true, false, PinsLayout::List);
        assert!(!rows.contains(&Hit(1)));
        assert!(rows.contains(&Hit(2)));
        assert!(!rows.contains(&Label("Pinned")));
    }

    /// Left and Right step through the tiles, Up and Down a line; off the grid's edges the
    /// selection leaves it, above or below. Down into a short last line lands on its last tile.
    #[test]
    fn grid_steps() {
        use Key::{Down, Left, Right, Up};
        // 7 tiles, 3 per line: (at, key, step)
        let cases = [
            (2, Right, GridStep::To(3)),
            (3, Left, GridStep::To(2)),
            (1, Down, GridStep::To(4)),
            (4, Down, GridStep::To(6)),
            (6, Down, GridStep::Below),
            (4, Up, GridStep::To(1)),
            (1, Up, GridStep::Above),
            (0, Left, GridStep::Above),
            (6, Right, GridStep::Below),
        ];
        for (at, key, step) in cases {
            assert_eq!(grid_step(7, 3, at, key), step, "{key:?} from {at}");
        }
    }

    #[test]
    fn a_missing_pin_is_named_after_its_file_or_its_id() {
        let path = std::path::PathBuf::from("/tomakast-no-such-dir/notes.txt");
        let id = file_item_id(&path);
        assert_eq!(
            missing_pin(&PinEntry::File(path), &id),
            ("notes.txt".to_string(), File)
        );
        let id = ItemId::parse("apps/gone.desktop").unwrap();
        assert_eq!(
            missing_pin(&PinEntry::Item(id.clone()), &id),
            (id.fallback_title(), Cmd)
        );
    }
}
