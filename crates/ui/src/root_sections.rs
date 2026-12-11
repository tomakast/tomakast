//! The sections of the root list: which section labels and hits it shows, in
//! which order. Pure, so it is unit-tested apart from the view.

use tomakast_core::{ItemId, ItemKind, PinEntry};

use crate::theme::SUGGESTIONS_MAX;

/// One line of the root list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RootRow {
    /// A section label; never selectable.
    Label(&'static str),
    /// Index into the hits the rows were built from.
    Hit(usize),
}

impl RootRow {
    /// The hit this row shows; `None` for a label.
    pub(crate) fn hit(self) -> Option<usize> {
        match self {
            RootRow::Hit(ix) => Some(ix),
            RootRow::Label(_) => None,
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
/// shows, with `pins_on_home`, "Pinned": the pinned hits in pin order. Then
/// "Suggestions": up to [`SUGGESTIONS_MAX`] hits with any usage, by rank; then
/// one section per kind for the other hits, by lowercase title. No hit is
/// listed twice, and empty sections are left out. A pinned hit is in "Pinned"
/// only; with pins off, a pinned file or folder is not listed on the empty
/// query at all.
pub(crate) fn root_rows(hits: &[RootKey], query_empty: bool, pins_on_home: bool) -> Vec<RootRow> {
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
            rows.extend(pinned.into_iter().map(|(_, ix)| RootRow::Hit(ix)));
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

/// The items `pins` pin, one per item in pin order (of several entries for one item the first
/// stays), each with whether it is `indexed` now.
pub(crate) fn pinned_keys(
    pins: &[PinEntry],
    indexed: impl Fn(&ItemId) -> bool,
) -> Vec<(ItemId, bool)> {
    let mut keys: Vec<(ItemId, bool)> = Vec::with_capacity(pins.len());
    for pin in pins {
        let id = pin.item_id();
        if !keys.iter().any(|(seen, _)| *seen == id) {
            let present = indexed(&id);
            keys.push((id, present));
        }
    }
    keys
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
            assert_eq!(root_rows(&keys(&hits), query_empty, true), rows, "{name}");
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
            let mut listed: Vec<usize> = root_rows(&keys(&hits), query_empty, true)
                .into_iter()
                .filter_map(|row| match row {
                    Hit(ix) => Some(ix),
                    Label(_) => None,
                })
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
            root_rows(&pin_hits(), true, true),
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
    fn pins_off_drops_pinned_files() {
        let rows = root_rows(&pin_hits(), true, false);
        assert!(!rows.contains(&Hit(1)));
        assert!(rows.contains(&Hit(2)));
        assert!(!rows.contains(&Label("Pinned")));
    }

    #[test]
    fn pinned_keys_one_per_item() {
        let path = std::path::PathBuf::from("/tomakast-no-such-dir/f");
        let same = file_item_id(&path);
        let other = ItemId::parse("apps/gone.desktop").unwrap();
        let pins = [
            PinEntry::File(path),
            PinEntry::Item(same.clone()),
            PinEntry::Item(other.clone()),
        ];
        let keys = pinned_keys(&pins, |id| *id == same);
        assert_eq!(keys, vec![(same, true), (other, false)]);
    }
}
