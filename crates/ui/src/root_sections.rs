//! The sections of the root list: which section labels and hits it shows, in
//! which order. Pure, so it is unit-tested apart from the view.

use tomakast_core::ItemKind;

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

/// The root list for `hits` (kind, title, whether the item has usage; in rank
/// order).
///
/// A typed query is one "Results" section in rank order. The empty query
/// shows "Suggestions": up to
/// [`SUGGESTIONS_MAX`] hits with any usage, by rank; then one section per
/// kind for the other hits, by lowercase title. No hit is listed twice, and
/// empty sections are left out.
pub(crate) fn root_rows(hits: &[(ItemKind, &str, bool)], query_empty: bool) -> Vec<RootRow> {
    let mut rows = Vec::with_capacity(hits.len() + 3);
    if !query_empty {
        if !hits.is_empty() {
            rows.push(RootRow::Label(RESULTS));
            rows.extend((0..hits.len()).map(RootRow::Hit));
        }
        return rows;
    }
    let mut suggested = vec![false; hits.len()];
    let suggestions = hits
        .iter()
        .enumerate()
        .filter(|(_, (_, _, used))| *used)
        .take(SUGGESTIONS_MAX);
    for (ix, _) in suggestions {
        if rows.is_empty() {
            rows.push(RootRow::Label(SUGGESTIONS));
        }
        suggested[ix] = true;
        rows.push(RootRow::Hit(ix));
    }
    // The rest by kind section, then by title; the lowercase title is
    // computed once per hit, not once per comparison.
    let mut rest: Vec<((u8, &'static str), String, usize)> = hits
        .iter()
        .enumerate()
        .filter(|(ix, _)| !suggested[*ix])
        .map(|(ix, (kind, title, _))| (kind_section(*kind), title.to_lowercase(), ix))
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
            assert_eq!(root_rows(&hits, query_empty), rows, "{name}");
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
            let mut listed: Vec<usize> = root_rows(&hits, query_empty)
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
}
