//! The generic list view: a filter field over rows with optional section
//! headers and an optional detail pane, or over tiles, which draw neither: a grid
//! ([`ListLayout::Grid`]), or pictures in Rows or Columns ([`ListLayout::Justified`],
//! [`ListLayout::Masonry`], drawn by [`super::tiles_view`]).

use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext as _, Bounds, Context, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, Role, ScrollHandle, ScrollStrategy,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    UniformListScrollHandle, Window, div, point, px, uniform_list,
};
use tomakast_core::{
    ListLayout, ListRow, ListView, Matcher, Pattern, RequestId, Scripts, SearchMode, TextKeys,
    ToolbarButton, View,
};

use crate::chrome;
use crate::icons::IconSpec;
use crate::launcher_view::LauncherView;
use crate::markdown::{self, LinkOpener};
use crate::theme::{self, Palette};
use crate::views::filter_bar::{self, ButtonBounds};
use crate::views::growth::{Frame, Growth};
use crate::views::tiles::{Arrangement, Move};
use crate::views::tiles_view::{self, TilesState};
use crate::views::{self, ViewState};

/// How a list draws its rows.
#[derive(Clone, Copy)]
enum Shape {
    /// A line per row, under section headers.
    Lines,
    /// A grid of this many tiles per row.
    Grid(usize),
    /// Pictures in Rows or Columns.
    Tiles(Arrangement),
}

/// One rendered line: a section header or a row.
enum Line {
    Section(String),
    /// Index into `ListState::visible`.
    Row(usize),
}

pub(crate) struct ListState {
    input: Entity<InputState>,
    /// Indices of the rows that pass the filter, in the module's order.
    visible: Vec<usize>,
    lines: Vec<Line>,
    /// Index into `visible`.
    selected: usize,
    /// The sizes of the selected tile and of the ones it left (tiles only).
    growth: Growth,
    scroll: UniformListScrollHandle,
    /// The view's layout, as of the last `refilter`.
    layout: ListLayout,
    /// Scrolls the tile rows of a grid, which are its children.
    grid_scroll: ScrollHandle,
    /// The placement and scroll of Rows and Columns.
    tiles: TilesState,
    /// Scrolls the detail pane; back to the top when the selection moves to another row.
    detail_scroll: ScrollHandle,
    matcher: Matcher,
    /// Match keys of the row titles, rebuilt by `reindex` when the rows change.
    row_keys: Vec<TextKeys>,
    /// The scripts of all row titles together.
    row_scripts: Scripts,
    /// Where the filter bar's buttons were painted last, for their menus to hang under them.
    bar_bounds: ButtonBounds,
    /// The filter button the keyboard is on (see [`filter_bar::step`]); `None` while the
    /// keys are the search field's. The field keeps the real focus either way.
    bar_focus: Option<usize>,
    /// A filter was chosen while the list had these filters: the first update with other
    /// filters shows the new rows from the first one rather than keeping the selected row.
    /// Updates with these filters (built before the choice, or a refresh while a range form
    /// is up) keep it. The request is the choice's: its reply with these filters chose
    /// nothing.
    reset_selection: Option<(Vec<ToolbarButton>, Option<RequestId>)>,
    _input_events: Subscription,
}

impl ListState {
    /// The input starts with the view's `query`; the view is filtered by it.
    /// `instance`: the stack entry this state belongs to.
    pub(crate) fn new(
        instance: u64,
        view: &ListView,
        window: &mut Window,
        cx: &mut Context<LauncherView>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(view.placeholder.clone())
                .default_value(view.query.clone())
        });
        input.update(cx, |input, cx| input.focus(window, cx));
        let input_events = watch_query(&input, instance, cx);
        let mut state = ListState {
            input,
            visible: Vec::new(),
            lines: Vec::new(),
            selected: 0,
            growth: Growth::default(),
            scroll: UniformListScrollHandle::new(),
            layout: view.layout,
            grid_scroll: ScrollHandle::new(),
            tiles: TilesState::new(),
            detail_scroll: ScrollHandle::new(),
            matcher: Matcher::new(),
            row_keys: Vec::new(),
            row_scripts: Scripts::default(),
            bar_bounds: ButtonBounds::default(),
            bar_focus: None,
            reset_selection: None,
            _input_events: input_events,
        };
        state.reindex(view);
        state.refilter(view, &view.query, None);
        state
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut Context<LauncherView>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Makes the search field again in `window`, with its text and selection (see
    /// [`super::rehome`]).
    pub(crate) fn rehome(
        &mut self,
        instance: u64,
        view: &ListView,
        window: &mut Window,
        cx: &mut Context<LauncherView>,
    ) {
        let placeholder = view.placeholder.clone();
        let input = super::rehome::input(&self.input, |s| s.placeholder(placeholder), window, cx);
        self._input_events = watch_query(&input, instance, cx);
        self.input = input;
    }

    /// The search field.
    pub(crate) fn input(&self) -> &Entity<InputState> {
        &self.input
    }

    pub(crate) fn query(&self, cx: &Context<LauncherView>) -> String {
        self.input.read(cx).value().to_string()
    }

    /// Where filter button `ix` was painted last, in window coordinates.
    pub(crate) fn bar_bounds(&self, ix: usize) -> Option<Bounds<Pixels>> {
        self.bar_bounds.borrow().get(ix).copied().flatten()
    }

    /// The filter button the keyboard is on.
    pub(crate) fn bar_focus(&self) -> Option<usize> {
        self.bar_focus
    }

    pub(crate) fn set_bar_focus(&mut self, focus: Option<usize>) {
        self.bar_focus = focus;
    }

    /// The bar now has `len` buttons: a focus past its end moves to the last one.
    pub(crate) fn clamp_bar_focus(&mut self, len: usize) {
        self.bar_focus = self.bar_focus.filter(|_| len > 0).map(|i| i.min(len - 1));
    }

    /// A filter was chosen, by `request`, while the list had `filters`: the first update with
    /// other filters selects the first row.
    pub(crate) fn reset_selection(
        &mut self,
        filters: Vec<ToolbarButton>,
        request: Option<RequestId>,
    ) {
        self.reset_selection = Some((filters, request));
    }

    /// Whether the selection goes back to the first row at an update to `filters`: it does
    /// once, at the first update whose filters are not those of the choice.
    pub(crate) fn take_reset_selection(&mut self, filters: &[ToolbarButton]) -> bool {
        let changed = self
            .reset_selection
            .as_ref()
            .is_some_and(|(before, _)| before != filters);
        if changed {
            self.reset_selection = None;
        }
        changed
    }

    /// The reply to `request` updates the list to `filters`: when it is the choice's and the
    /// filters are those it was made on, the choice changed nothing and nothing resets later.
    /// A reply that pushes a form (Custom range…) updates nothing and comes to no call.
    pub(crate) fn choice_answered(&mut self, request: RequestId, filters: &[ToolbarButton]) {
        if self
            .reset_selection
            .as_ref()
            .is_some_and(|(before, choice)| *choice == Some(request) && before == filters)
        {
            self.reset_selection = None;
        }
    }

    /// The choice is given up (its form was left): no update selects the first row for it.
    pub(crate) fn keep_selection(&mut self) {
        self.reset_selection = None;
    }

    /// Rebuilds the match keys of the rows. Call it whenever the rows change,
    /// before `refilter`.
    pub(crate) fn reindex(&mut self, view: &ListView) {
        self.row_keys = view
            .rows
            .iter()
            .map(|row| TextKeys::new(&row.title))
            .collect();
        self.row_scripts = self
            .row_keys
            .iter()
            .fold(Scripts::default(), |all, keys| all.union(keys.scripts()));
    }

    /// Recomputes the visible rows. A `CoreFilter` list keeps the rows that
    /// match `query`, in the module's order (so sections stay together); a
    /// `Module` list shows all rows, which the module filtered. The row with
    /// id `keep` stays selected when it is still visible; otherwise the selection
    /// stays at its index, clamped to the new length (the first row when `keep` is `None`).
    pub(crate) fn refilter(&mut self, view: &ListView, query: &str, keep: Option<&str>) {
        debug_assert_eq!(self.row_keys.len(), view.rows.len());
        // Whether the user was looking at the selected tile of Rows or Columns, before the
        // rows change under it.
        let watched = self.tiles.shows(self.selected);
        // An update may switch the layout; the tiles placed for another layout are stale.
        if self.layout != view.layout {
            self.tiles.forget();
        }
        self.layout = view.layout;
        let pattern = Pattern::across(
            match view.search {
                SearchMode::CoreFilter => query,
                SearchMode::Module => "",
            },
            self.row_scripts,
            &mut self.matcher,
        );
        let matcher = &mut self.matcher;
        let keys = &self.row_keys;
        let count = self.visible.len();
        self.visible = view
            .rows
            .iter()
            .enumerate()
            .filter(|(ix, row)| {
                matcher
                    .score_text(&pattern, &row.title, &keys[*ix])
                    .is_some()
            })
            .map(|(ix, _)| ix)
            .collect();
        self.lines.clear();
        let mut section = None;
        for (visible_ix, &row_ix) in self.visible.iter().enumerate() {
            let row = &view.rows[row_ix];
            if row.section.is_some() && row.section != section {
                section.clone_from(&row.section);
                self.lines
                    .push(Line::Section(row.section.clone().unwrap_or_default()));
            }
            self.lines.push(Line::Row(visible_ix));
        }
        let previous = self.selected;
        let kept = keep.and_then(|id| self.visible.iter().position(|&ix| view.rows[ix].id == id));
        self.selected = match (keep, kept) {
            (_, Some(ix)) => ix,
            // The kept row is gone: stay at the same place, clamped to the new length.
            (Some(_), None) => previous.min(self.visible.len().saturating_sub(1)),
            (None, None) => 0,
        };
        // The same row stays where the user read it; another one starts at its top.
        if kept.is_none() {
            self.reset_detail_scroll();
        }
        // A refresh of the same tiles (a thumbnail arrived) lets them finish changing size;
        // other rows show the selection grown at once.
        if kept != Some(previous) || self.visible.len() != count {
            self.growth.forget();
        }
        // Rows and Columns refreshed for the same query (a thumbnail arrived) follow the
        // selected tile only when it was in view, so a user who scrolled away stays there; a
        // new query shows its first tile, and a selection that moved shows too.
        if keep.is_none() || kept.is_none() || watched || !self.shows_pictures() {
            self.scroll_to_selected(ScrollStrategy::Top);
        }
    }

    pub(crate) fn selected_row<'v>(&self, view: &'v ListView) -> Option<&'v ListRow> {
        let ix = *self.visible.get(self.selected)?;
        view.rows.get(ix)
    }

    fn shape(&self) -> Shape {
        match self.layout {
            ListLayout::Rows => Shape::Lines,
            ListLayout::Grid { columns } => Shape::Grid(usize::from(columns).max(1)),
            ListLayout::Justified => Shape::Tiles(Arrangement::Rows),
            ListLayout::Masonry { .. } => Shape::Tiles(Arrangement::Columns),
        }
    }

    /// Whether the rows are drawn as tiles (a grid, Rows or Columns), which Left and Right
    /// move over.
    pub(crate) fn is_grid(&self) -> bool {
        !matches!(self.shape(), Shape::Lines)
    }

    /// Whether the rows are pictures in Rows or Columns, which have no captions.
    pub(crate) fn shows_pictures(&self) -> bool {
        matches!(self.shape(), Shape::Tiles(_))
    }

    /// Up: the previous row, or the tile above in a grid, Rows or Columns.
    pub(crate) fn select_prev(&mut self) {
        match self.shape() {
            Shape::Grid(columns) if self.selected >= columns => {
                self.select(self.selected - columns);
            }
            Shape::Grid(_) => {}
            Shape::Tiles(arrangement) => self.step_tiles(arrangement, Move::Up),
            Shape::Lines => self.step(false),
        }
    }

    /// Down: the next row, or the tile below in a grid (into a short last row
    /// it lands on that row's last tile), Rows or Columns.
    pub(crate) fn select_next(&mut self) {
        let last = self.visible.len().saturating_sub(1);
        match self.shape() {
            Shape::Grid(columns) if self.selected / columns < last / columns => {
                self.select((self.selected + columns).min(last));
            }
            Shape::Grid(_) => {}
            Shape::Tiles(arrangement) => self.step_tiles(arrangement, Move::Down),
            Shape::Lines => self.step(true),
        }
    }

    /// Left over tiles: in a grid the previous tile of the same row (a row's
    /// first tile stays, as in a grid view); in Rows and Columns as they say.
    pub(crate) fn select_left(&mut self) {
        match self.shape() {
            Shape::Grid(columns) if !self.selected.is_multiple_of(columns) => {
                self.select(self.selected - 1);
            }
            Shape::Tiles(arrangement) => self.step_tiles(arrangement, Move::Left),
            Shape::Grid(_) | Shape::Lines => {}
        }
    }

    /// Right over tiles: in a grid the next tile of the same row (a row's last
    /// tile, and the last tile of a short last row, stay); in Rows and Columns as
    /// they say.
    pub(crate) fn select_right(&mut self) {
        let last = self.visible.len().saturating_sub(1);
        match self.shape() {
            Shape::Grid(columns)
                if self.selected % columns < columns - 1 && self.selected < last =>
            {
                self.select(self.selected + 1);
            }
            Shape::Tiles(arrangement) => self.step_tiles(arrangement, Move::Right),
            Shape::Grid(_) | Shape::Lines => {}
        }
    }

    /// An arrow over the tiles of Rows or Columns as the last render placed them; before
    /// that, nothing moves.
    fn step_tiles(&mut self, arrangement: Arrangement, to: Move) {
        let count = self.visible.len();
        if let Some(ix) = self.tiles.step(arrangement, self.selected, to, count) {
            self.select(ix);
        }
    }

    /// The previous (`forward`: next) row of a list of rows, clamped to the ends.
    fn step(&mut self, forward: bool) {
        let last = self.visible.len().saturating_sub(1);
        let ix = match forward {
            true => (self.selected + 1).min(last),
            false => self.selected.saturating_sub(1),
        };
        self.select(ix);
    }

    fn select(&mut self, ix: usize) {
        if ix != self.selected {
            self.reset_detail_scroll();
            if self.is_grid() {
                self.growth.moved(self.selected, ix);
            }
        }
        self.selected = ix;
        self.scroll_to_selected(ScrollStrategy::Nearest);
    }

    fn reset_detail_scroll(&self) {
        self.detail_scroll.set_offset(point(px(0.), px(0.)));
    }

    fn scroll_to_selected(&self, strategy: ScrollStrategy) {
        match self.shape() {
            Shape::Grid(columns) => {
                self.grid_scroll.scroll_to_item(self.selected / columns);
                return;
            }
            Shape::Tiles(_) => {
                self.tiles.reveal();
                return;
            }
            Shape::Lines => {}
        }
        let line = self
            .lines
            .iter()
            .position(|line| matches!(line, Line::Row(ix) if *ix == self.selected));
        // Keep the section header of the first row in view too.
        let line = match strategy {
            ScrollStrategy::Top if self.selected == 0 => Some(0),
            _ => line,
        };
        if let Some(line) = line {
            self.scroll.scroll_to_item(line, strategy);
        }
    }

    fn line(&self, view: &ListView, ix: usize, palette: &Palette) -> Option<AnyElement> {
        match self.lines.get(ix)? {
            Line::Section(name) => {
                Some(views::section_label(("section", ix).into(), name, palette))
            }
            Line::Row(visible_ix) => {
                let row = view.rows.get(*self.visible.get(*visible_ix)?)?;
                let element = views::row(
                    ("row", ix).into(),
                    &row.title,
                    row.subtitle.as_deref(),
                    IconSpec {
                        icon: row.icon.as_ref(),
                        monogram: &row.title,
                    },
                    &row.accessories,
                    row.pinned.then(|| views::pin_glyph(palette)),
                    *visible_ix == self.selected,
                    palette,
                );
                // Dimmed as a missing pin on Home is.
                Some(match row.missing {
                    true => div()
                        .opacity(theme::MISSING_PIN_OPACITY)
                        .child(element)
                        .into_any_element(),
                    false => element,
                })
            }
        }
    }
}

/// The list's filter field, for the header: borderless, like the root search.
pub(crate) fn filter_input(view: &ListView, state: &ListState) -> AnyElement {
    chrome::header_input(&state.input, "list-input", view.title.clone())
}

/// The body of a list drawn as a grid: the visible rows as tiles, `columns`
/// per tile row, in a scrolled column. Sections and the detail pane are not
/// drawn.
fn render_grid(
    view: &ListView,
    state: &ListState,
    columns: usize,
    growth: &Frame,
    palette: &Palette,
) -> AnyElement {
    let tile_rows = state
        .visible
        .chunks(columns)
        .enumerate()
        .map(|(tile_row, rows)| {
            div()
                .flex()
                .gap_2()
                .children(rows.iter().enumerate().filter_map(|(col, &row_ix)| {
                    let row = view.rows.get(row_ix)?;
                    let ix = tile_row * columns + col;
                    let tile = views::grid::tile(
                        ix,
                        row.icon.as_ref(),
                        &row.title,
                        row.aspect,
                        row.pinned,
                        ix == state.selected,
                        growth.progress(ix),
                        palette,
                    );
                    // In a box that takes the tile's share of the line, as the tile itself does.
                    Some(match row.missing {
                        true => div()
                            .flex_1()
                            .min_w_0()
                            .opacity(theme::MISSING_PIN_OPACITY)
                            .child(tile)
                            .into_any_element(),
                        false => tile,
                    })
                }))
                // The last row is padded, so its tiles are as wide as the others.
                .children((rows.len()..columns).map(|_| views::grid::filler()))
        });
    let grid = div()
        .id("list-grid")
        .test_support()
        .track_scroll(&state.grid_scroll)
        .flex()
        .flex_col()
        .gap_2()
        .flex_1()
        .min_h_0()
        .p(px(theme::VIEW_PADDING))
        .text_size(theme::text(theme::BODY_TEXT_SIZE))
        .overflow_y_scroll()
        .children(tile_rows);
    views::with_image_cache("list-grid-images", grid)
}

/// The body of a list view: its filter bar, if it has filters, over its rows and detail
/// pane, or over its tiles. `links` opens the links of the detail pane's markdown; `still`
/// (the desktop asks for reduced motion): the selection of tiles does not animate.
pub(crate) fn render(
    instance: u64,
    view: &ListView,
    state: &ListState,
    links: Rc<dyn LinkOpener>,
    still: bool,
    window: &mut Window,
    cx: &mut Context<LauncherView>,
) -> AnyElement {
    let rows = render_rows(instance, view, state, links, still, window, cx);
    let Some(bar) = filter_bar::render(
        instance,
        &view.filters,
        &state.bar_bounds,
        state.bar_focus,
        cx,
    ) else {
        return rows;
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(bar)
        .child(rows)
        .into_any_element()
}

/// The rows and detail pane of a list view, or its tiles.
fn render_rows(
    instance: u64,
    view: &ListView,
    state: &ListState,
    links: Rc<dyn LinkOpener>,
    still: bool,
    window: &mut Window,
    cx: &mut Context<LauncherView>,
) -> AnyElement {
    let palette = theme::palette(cx);
    let growth = state
        .growth
        .frame(state.selected, cx.background_executor().now(), still);
    if growth.animating() {
        window.request_animation_frame();
    }
    match state.shape() {
        Shape::Grid(columns) => return render_grid(view, state, columns, &growth, &palette),
        Shape::Tiles(_) => {
            let selection = tiles_view::Selection {
                visible: &state.visible,
                selected: state.selected,
                growth: &growth,
            };
            return tiles_view::render(
                view,
                state.layout,
                selection,
                &state.tiles,
                window,
                &palette,
            );
        }
        Shape::Lines => {}
    }
    let rows = uniform_list(
        "list-rows",
        state.lines.len(),
        cx.processor(move |host, range: std::ops::Range<usize>, _, cx| {
            let palette = theme::palette(cx);
            let Some(entry) = host.stack().get(instance) else {
                return Vec::new();
            };
            let (View::List(view), ViewState::List(state)) = (&entry.view, &entry.state) else {
                return Vec::new();
            };
            range
                .filter_map(|ix| state.line(view, ix, &palette))
                .collect()
        }),
    )
    .track_scroll(&state.scroll)
    .flex_1()
    .min_h_0();
    let main = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(rows);
    if !view.show_detail {
        return main.into_any_element();
    }
    let selected = state.selected_row(view);
    let source = selected
        .and_then(|row| row.detail_markdown.clone())
        .unwrap_or_default();
    let fields = selected.and_then(|row| {
        views::detail_fields(&row.detail_fields, !source.trim().is_empty(), &links, cx)
    });
    // A row with fields has its title above them, as a markdown heading would show it.
    let title = selected
        .filter(|row| !row.detail_fields.is_empty())
        .map(|row| {
            markdown::heading(1)
                .id("list-detail-title")
                .role(Role::Heading)
                .aria_label(row.title.clone())
                .test_support()
                .mb(px(theme::VIEW_GAP))
                .child(row.title.clone())
        });
    let detail = div()
        .id("list-detail")
        .role(Role::Document)
        .aria_label(markdown::plain_text(&source))
        .test_support()
        .w(px(theme::DETAIL_WIDTH))
        .flex_none()
        .p(px(theme::VIEW_PADDING))
        .text_size(theme::text(theme::BODY_TEXT_SIZE))
        .border_l_1()
        .border_color(palette.divider)
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&state.detail_scroll)
        .children(title)
        .children(fields)
        .child(markdown::render_with(&source, links, cx));
    div()
        .flex()
        .flex_row()
        .flex_1()
        .min_h_0()
        .child(main)
        .child(detail)
        .into_any_element()
}

/// Tells the launcher view of each edit of list `instance`'s search field.
fn watch_query(
    input: &Entity<InputState>,
    instance: u64,
    cx: &mut Context<LauncherView>,
) -> Subscription {
    cx.subscribe(input, move |host, _, event: &InputEvent, cx| {
        if let InputEvent::Change = event {
            host.list_query_changed(instance, cx);
        }
    })
}
