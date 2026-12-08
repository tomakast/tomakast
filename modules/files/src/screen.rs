//! The "Search Files" screen: a list the module filters itself, drawn as rows or as a grid.

use tomakast_core::{Accessory, Action, Icon, ListLayout, ListRow, ListView, SearchMode, ViewId};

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

/// The screen with `rows` (at most [`LIMIT`]) for `query` at `revision`; `busy` while there
/// is no index yet (the busy line shows under the header).
pub fn view(
    query: &str,
    revision: u64,
    mut rows: Vec<ListRow>,
    layout: Layout,
    busy: bool,
) -> ListView {
    rows.truncate(LIMIT);
    ListView {
        filters: Vec::new(),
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
    /// Empty when the time is unknown: then the row shows no date.
    pub modified: String,
}

pub(crate) fn row(shown: Shown, layout: Layout) -> ListRow {
    ListRow {
        id: shown.id,
        section: None,
        title: shown.title,
        subtitle: Some(shown.subtitle),
        icon: Some(shown.icon),
        // No date when the time is unknown.
        accessories: if shown.modified.is_empty() {
            Vec::new()
        } else {
            vec![Accessory::Text(shown.modified)]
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
            modified: String::new(),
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
            modified: "Today 14:05".into(),
        };
        let rows: Vec<ListRow> = (0..LIMIT + 5)
            .map(|n| row(shown(n), Layout::List))
            .collect();
        let list = view("fire", 7, rows, Layout::List, false);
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
        let rows = view("", 0, Vec::new(), Layout::Rows, false);
        assert_eq!(rows.layout, ListLayout::Justified);
        let columns = view("", 0, Vec::new(), Layout::Columns, false);
        assert_eq!(columns.layout, ListLayout::Masonry { columns: 5 });
    }
}
