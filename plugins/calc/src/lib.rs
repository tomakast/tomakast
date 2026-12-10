//! Calculator plugin: answers math typed in the launcher search, and keeps scratchpad sheets
//! (with a history of them) in the plugin's storage.
//!
//! - Search: a query that is clearly math gets one double tile, the widget `answer`: the
//!   input on the left and the result on the right, each with a caption. Its params `result`
//!   and `input` are what search computed; `copy` copies the result and `copy-both` the input
//!   and the result (`2+2 = 4`), a route's or a currency answer's as it is now (its travel
//!   time came, the rates were refreshed). Added to Home it evaluates its input afresh on
//!   each render (currencies and times move on), falling back to the stored result when it
//!   cannot.
//! - The "Calculator" command opens the current sheet as a scratchpad, `sheet:<id>`, with one
//!   annotation per non-empty line. Edits are evaluated on every `text-changed` and saved
//!   (see [`sheets`] for when); `closed` saves what is left.
//! - "Calculator History" (and the pad's History action) lists the sheets, newest first.
//! - Exchange rates are fetched at `init` and on a 10-minute timer, in the background (see
//!   [`rates`]), and once more a minute after a failed fetch of a feed calc has none of;
//!   search and sheets read what is in memory. New rates, and a new time zone (the launcher
//!   sends `preferences-changed` when the user picks one), update the open pads unasked.
//! - The zone is the one the launcher tells (the user's `[location] timezone`, else the
//!   computer's), read on every evaluation, else UTC.
//! - A travel time (`time from Paris to Berlin by car`) is fetched from OSRM once its search
//!   rests, its tile redrawn when the answer comes (see [`travel`]); `time to …` asks the
//!   launcher where the computer is first.
//! - A distance from or to the user's location (`distance to Berlin`) reads the last location
//!   the launcher told. Unknown, a search asks for it once the query rests (its tile shows
//!   `…` until then) and a sheet once (its line says `location unknown`); when it comes, the
//!   tile is redrawn and the open pads are evaluated again. Home tiles never ask.

pub mod engine;
pub mod json;
pub mod rates;
#[cfg(test)]
mod sheet_parity;
mod sheets;
mod travel;
mod views;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use tomakast_plugin::{
    ActionChosen, Coordinates, Effect, Event, HttpDone, HttpRequest, Item, Plugin, ScratchpadView,
    SearchAnswer, TextChanged, Toast, View, ViewEvent, ViewTarget, WidgetAction, WidgetContext,
    WidgetEvent, WidgetFrame, WidgetTarget, export_plugin, http, locale, location, log,
    preferences, timers,
};

use engine::zones::ZoneId;
use engine::{Context, Route, Used, zones};
use views::{ANSWER, HISTORY, SHEET_PREFIX};

struct Calc;

thread_local! {
    /// A zone that replaces the launcher's: native tests set it, since only the launcher can
    /// answer `local-time-zone`.
    static ZONE: Cell<Option<ZoneId>> = const { Cell::new(None) };
    /// The same for the `rem-base` preference.
    static REM: Cell<Option<f64>> = const { Cell::new(None) };
    /// The sheets whose pad is on screen, and the revision the launcher last sent for each:
    /// an update that no edit asked for must carry it, or the launcher drops it.
    static OPEN: RefCell<BTreeMap<String, u64>> = RefCell::default();
}

/// The user's zone, as the launcher tells it (asked on every call), else UTC.
fn zone() -> ZoneId {
    ZONE.get()
        .unwrap_or_else(|| zones::find(&locale::local_time_zone()).unwrap_or(zones::utc()))
}

impl Plugin for Calc {
    fn init() -> Result<Vec<Effect>, String> {
        rates::with(rates::Feeds::load);
        match timers::start(rates::TICK_MS, true) {
            Ok(tick) => rates::with(|feeds| feeds.tick = Some(tick)),
            Err(e) => log::warn(&format!("starting the rates timer failed: {e}")),
        }
        rates::with(|feeds| feeds.refresh(sheets::unix_now(), true));
        Ok(Vec::new())
    }

    fn search(query: String) -> Result<SearchAnswer, String> {
        // Called on every keystroke in the launcher: an edit still waiting (after `closed`
        // with the write budget spent) is saved here, without waiting for a user action,
        // unless saving it needs a sheet dropped (that waits for the next other call).
        sheets::with(sheets::Sheets::flush_quietly);
        let (answer, used) = with_context(|ctx| views::answer(&query, ctx));
        note_rates_used(used);
        let answer = answer?;
        let here = answer.is_some() && views::last_needs_here();
        travel_searched(answer.as_ref().and_then(|_| views::last_route()), here);
        Ok(SearchAnswer {
            items: Vec::new(),
            widgets: answer.into_iter().collect(),
        })
    }

    fn run(item: Item, action_id: String) -> Result<Vec<Effect>, String> {
        match (item.id.as_str(), action_id.as_str()) {
            ("calc/calculator", "run") => with_sheets(|s| {
                let mut effects = s.flush();
                let pushed = s.open_current().and_then(|id| push_sheet(s, &id));
                effects.push(pushed.unwrap_or_else(failed));
                Ok(effects)
            }),
            ("calc/history", "run") => with_sheets(|s| {
                let mut effects = s.flush();
                effects.push(push_history(s));
                Ok(effects)
            }),
            _ => Ok(Vec::new()),
        }
    }

    fn on_event(event: Event) -> Result<Vec<Effect>, String> {
        let (view_id, event) = match event {
            Event::View(ViewTarget { view_id, event }) => (view_id, event),
            // The time zone or `rem-base` changed.
            Event::PreferencesChanged => return Ok(open_pad_updates()),
            Event::TimerFired(timer) if travel::with(|t| t.rest_fired(timer)) => {
                return Ok(travel_rested());
            }
            Event::TimerFired(timer) if travel::with(|t| t.watchdog_fired(timer)) => {
                return Ok(routes_expired());
            }
            Event::TimerFired(timer) => {
                rates::with(|feeds| feeds.timer_fired(timer, sheets::unix_now()));
                return Ok(Vec::new());
            }
            Event::Widget(target) => return Ok(answer_event(target)),
            Event::Location(answer) => return Ok(located(answer)),
            // A tile draws from its params alone: nothing to keep fresh while hidden.
            Event::Home(_) => return Ok(Vec::new()),
            Event::HttpDone(done) if travel::with(|t| t.asked(done.request)) => {
                return Ok(route_answered(done));
            }
            Event::HttpDone(done) => {
                // `answered` writes through the sheets: it returns before the pads are drawn.
                let stored = rates::with(|feeds| feeds.answered(done, sheets::unix_now()));
                let mut effects = if stored {
                    open_pad_updates()
                } else {
                    Vec::new()
                };
                // The refresh the user asked for, once every request of it has answered.
                if let Some(outcome) = rates::with(rates::Feeds::manual_done) {
                    effects.push(match outcome {
                        Ok(()) => Effect::toast(Toast::success("Rates updated")),
                        Err(why) => {
                            Effect::toast(Toast::error(format!("Rates not updated: {why}")))
                        }
                    });
                    effects.push(Effect::redraw_widget(ANSWER));
                }
                return Ok(effects);
            }
        };
        if let Some(id) = view_id.strip_prefix(SHEET_PREFIX) {
            if !views::is_sheet_id(id) {
                return Ok(Vec::new());
            }
            return with_sheets(|s| sheet_event(s, id, event));
        }
        match event {
            ViewEvent::ActionChosen(ActionChosen { row_id, action_id }) if view_id == HISTORY => {
                with_sheets(|s| history_action(s, &row_id, &action_id))
            }
            _ => Ok(Vec::new()),
        }
    }

    fn render_widget(id: String, context: WidgetContext) -> Result<WidgetFrame, String> {
        if id != ANSWER {
            return Err(format!("no widget {id}"));
        }
        with_context(|ctx| views::answer_tile(&context, ctx)).0
    }
}

export_plugin!(Calc);

/// An action on the answer tile: `copy` copies the result of its params (of a route or a
/// currency answer, its result now), `copy-both` the input and the result, `copy-raw` the
/// unrounded result; on a Home tile `copy-live`, `copy-both-live` and `copy-raw-live` copy
/// the same of what it shows now. `refresh-rates` fetches the exchange rates now (the toast
/// comes with the answers, see `on_event`). A colour's `copy-hex`, `copy-rgb`, `copy-hsl`
/// and `copy-oklch` copy its input's colour in that form, on either tile.
fn answer_event(target: WidgetTarget) -> Vec<Effect> {
    let WidgetTarget {
        widget_id,
        params,
        event: WidgetEvent::Action(WidgetAction { action_id, .. }),
    } = target
    else {
        return Vec::new();
    };
    let Some((result, input)) = views::tile_params(&params) else {
        return Vec::new();
    };
    if widget_id != ANSWER {
        return Vec::new();
    }
    // A route's params were set before its travel time came, a currency answer's before
    // the rates last changed: copy what it is now.
    let live_result = with_context(|ctx| views::live_copy(input, ctx)).0;
    let result = live_result.as_deref().unwrap_or(result);
    // A Home tile's actions copy what it shows now.
    let live = || with_context(|ctx| views::home_parts(result, input, ctx)).0;
    match action_id.as_str() {
        "copy" => copy(result, result),
        "copy-both" => copy(result, format!("{input} = {result}")),
        // The unrounded result of the input, else (it is no math now) what was shown.
        "copy-raw" => {
            let raw = with_context(|ctx| views::raw_for(input, ctx)).0;
            copy(result, raw.unwrap_or_else(|| result.to_owned()))
        }
        "copy-raw-live" => {
            let parts = live();
            let raw = with_context(|ctx| views::raw_for(&parts.input, ctx)).0;
            copy(&parts.result, raw.unwrap_or_else(|| parts.result.clone()))
        }
        "refresh-rates" => match rates::with(rates::Feeds::refresh_now) {
            Ok(()) => Vec::new(),
            Err(why) => vec![Effect::toast(Toast::error(format!(
                "Rates not updated: {why}"
            )))],
        },
        "copy-live" => {
            let parts = live();
            copy(&parts.result, parts.result.clone())
        }
        "copy-both-live" => {
            let parts = live();
            copy(&parts.result, format!("{} = {}", parts.input, parts.result))
        }
        id => views::COLOR_ACTIONS
            .iter()
            .find(|(action, _, _)| *action == id)
            .and_then(|&(_, _, form)| with_context(|ctx| views::color_copy(input, form, ctx)).0)
            .map(|text| vec![Effect::copy_text(text)])
            .unwrap_or_default(),
    }
}

/// Copies `text`, made of the tile's `result`; while a route's travel time is awaited (the
/// result is [`travel::WAITING`]) there is nothing to copy yet, and a toast says so.
fn copy(result: &str, text: impl Into<String>) -> Vec<Effect> {
    if result == travel::WAITING {
        return vec![Effect::toast(Toast::error("Nothing to copy yet"))];
    }
    vec![Effect::copy_text(text)]
}

/// A search answered `route`, or no route (`here`: a distance from or to the user's
/// location): it waits for the query to rest before its fetch, or before asking where the
/// user is, in place of the last search's wait.
fn travel_searched(route: Option<Route>, here: bool) {
    if let Some(timer) = travel::with(|t| t.rest.take()) {
        timers::cancel(timer);
    }
    if !travel::with(|t| t.searched(route) | (here && t.searched_here())) {
        return;
    }
    match timers::start(travel::REST_MS, false) {
        Ok(timer) => travel::with(|t| t.rest = Some(timer)),
        Err(e) => log::debug(&format!("starting the travel timer failed: {e}")),
    }
}

/// The search's query rested: its route is fetched, or the location asked for first. A
/// request left without an answer for too long is forgotten first, as on its watchdog.
fn travel_rested() -> Vec<Effect> {
    let expired = travel::with(|t| t.expire(sheets::unix_now()));
    cancel_idle_watchdog();
    let changed = match travel::with(travel::Travel::rested) {
        travel::Next::Fetch(key) => fetch_route(key),
        travel::Next::Locate => match request_location() {
            Ok(()) => false,
            Err(why) => return located(Err(why)),
        },
        travel::Next::Nothing => false,
    };
    redraw_if(expired || changed)
}

/// The watchdog of a route request fired: a request with no answer by now is forgotten, its
/// route says it failed, and the route the search waits on is fetched.
fn routes_expired() -> Vec<Effect> {
    let shown = travel::with(|t| t.expire(sheets::unix_now()));
    let failed = travel::with(|t| t.next_due()).is_some_and(fetch_route);
    redraw_if(shown || failed)
}

/// Cancels the route watchdog once no request waits for it, so that it fires no needless
/// [`routes_expired`].
fn cancel_idle_watchdog() {
    if let Some(timer) = travel::with(travel::Travel::idle_watchdog) {
        timers::cancel(timer);
    }
}

/// Starts the fetch of `key`. A fetch that cannot start is its answer; returns whether the
/// search's tile shows it.
fn fetch_route(key: travel::Key) -> bool {
    let request = HttpRequest::get(key.url())
        .header("accept", "application/json")
        .header("user-agent", travel::USER_AGENT);
    match http::fetch(&request) {
        Ok(id) => {
            travel::with(|t| t.started(id, key, sheets::unix_now()));
            if let Some(old) = travel::with(|t| t.watchdog.take()) {
                timers::cancel(old);
            }
            match timers::start(travel::WATCHDOG_S as u64 * 1000, false) {
                Ok(timer) => travel::with(|t| t.watchdog = Some(timer)),
                // The next rested search forgets the request all the same.
                Err(e) => log::debug(&format!("starting the route watchdog failed: {e}")),
            }
            false
        }
        Err(e) => {
            log::warn(&format!("fetching a route failed: {e}"));
            travel::with(|t| t.failed(key, format!("Routing request failed: {e}")))
        }
    }
}

/// The answer to a route's request: kept, and the search's tile redrawn when it is its. The
/// search's route that waited for this request to finish is fetched now.
fn route_answered(done: HttpDone) -> Vec<Effect> {
    let answer = match &done.response {
        Ok(response) => travel::parse(response.status, &response.body),
        Err(e) => {
            log::warn(&format!("fetching a route failed: {e}"));
            Err("Routing server unreachable".into())
        }
    };
    let shown = travel::with(|t| t.answered(done.request, answer)) == Some(true);
    cancel_idle_watchdog();
    let failed = travel::with(|t| t.next_due()).is_some_and(fetch_route);
    redraw_if(shown || failed)
}

/// Asks the launcher where the computer is; its answer comes as [`Event::Location`].
fn request_location() -> Result<(), String> {
    location::request()?;
    travel::with(|t| t.asking = true);
    Ok(())
}

/// The launcher told where the computer is (or why it cannot): the route waiting for it is
/// fetched, a tile whose route or distance starts or ends there is redrawn, and the open
/// pads are evaluated again when the location is new.
fn located(answer: Result<Coordinates, String>) -> Vec<Effect> {
    if let Err(why) = &answer {
        log::info(&format!("the location is not known: {why}"));
    }
    let answer = answer.map(|at| (at.latitude, at.longitude));
    let before = travel::with(|t| t.here());
    let (fetch, changed) = travel::with(|t| t.located(answer));
    let now = travel::with(|t| t.here());
    let failed = fetch.is_some_and(fetch_route);
    let mut effects = redraw_if(changed || failed);
    if now.is_some() && now != before {
        effects.extend(open_pad_updates());
    }
    effects
}

/// A sheet's evaluation needed the user's location (`used`): when none was ever told and
/// none is asked for, it is asked for, once. Its answer comes as [`Event::Location`], which
/// evaluates the open pads again. A request that cannot start is the answer (no pad is
/// evaluated again: this runs inside [`sheets::with`]).
fn locate_for_sheets(used: Used) {
    if !used.here || !travel::with(|t| t.never_located() && !t.asking) {
        return;
    }
    if let Err(why) = request_location() {
        log::info(&format!("the location is not known: {why}"));
        travel::with(|t| t.located(Err(why)));
    }
}

fn redraw_if(changed: bool) -> Vec<Effect> {
    if changed {
        vec![Effect::redraw_widget(ANSWER)]
    } else {
        Vec::new()
    }
}

/// Runs `f`, a call that may save, on the sheets, and puts the toast naming the sheets
/// dropped to make room (by this call or by searches before it) after `f`'s own effects,
/// so that no toast of `f` replaces it. A call that fails tells them in the next one.
fn with_sheets(
    f: impl FnOnce(&mut sheets::Sheets) -> Result<Vec<Effect>, String>,
) -> Result<Vec<Effect>, String> {
    sheets::with(|s| {
        let mut effects = f(s)?;
        effects.extend(s.drop_notice());
        Ok(effects)
    })
}

/// An event of the pad of sheet `id`.
fn sheet_event(s: &mut sheets::Sheets, id: &str, event: ViewEvent) -> Result<Vec<Effect>, String> {
    match event {
        ViewEvent::TextChanged(TextChanged { revision, text }) => {
            OPEN.with_borrow_mut(|open| open.insert(id.to_owned(), revision));
            let (update, used) = with_context(|ctx| views::pad_update(id, &text, revision, ctx));
            note_rates_used(used);
            locate_for_sheets(used);
            let mut effects = vec![Effect::update_view(update?)];
            effects.extend(s.edited(id, text));
            Ok(effects)
        }
        ViewEvent::Closed => {
            OPEN.with_borrow_mut(|open| open.remove(id));
            Ok(s.closed(id))
        }
        ViewEvent::ActionChosen(ActionChosen { action_id, .. }) => match action_id.as_str() {
            "copy-last" => Ok(copy_last(s, id, views::last_result)),
            "copy-last-raw" => Ok(copy_last(s, id, views::last_raw_result)),
            "new" => {
                let mut effects = s.flush();
                match s.create().and_then(|new| push_sheet(s, &new)) {
                    // The new sheet takes the old one's place on the stack.
                    Ok(pad) => effects.extend([Effect::pop_view(), pad]),
                    Err(e) => effects.push(failed(e)),
                }
                Ok(effects)
            }
            "history" => {
                // Pushed above the pad. Opening this sheet from it does not stack a second
                // pad: the launcher returns to this one (a push of a view id already on the
                // stack, see `push-view` in the WIT).
                let mut effects = s.flush();
                effects.push(push_history(s));
                Ok(effects)
            }
            _ => Ok(Vec::new()),
        },
        ViewEvent::QueryChanged(_) | ViewEvent::FormSubmitted(_) => Ok(Vec::new()),
    }
}

/// Copy Last Result of sheet `id`, its last result written by `written` (shown or raw), after
/// saving what waits.
fn copy_last(
    s: &mut sheets::Sheets,
    id: &str,
    written: fn(&str, &Context) -> Option<String>,
) -> Vec<Effect> {
    let mut effects = s.flush();
    let last = s
        .text(id)
        .map(|text| with_context(|ctx| written(&text, ctx)).0);
    effects.push(match last {
        Ok(Some(result)) => Effect::copy_text(result),
        Ok(None) => Effect::toast(Toast::error("No result to copy")),
        Err(e) => failed(e),
    });
    effects
}

/// An action on the history row of sheet `id`.
fn history_action(
    s: &mut sheets::Sheets,
    id: &str,
    action_id: &str,
) -> Result<Vec<Effect>, String> {
    // Rows are calc's own sheet ids; anything else is not acted on.
    if !views::is_sheet_id(id) {
        return Ok(Vec::new());
    }
    let mut effects = s.flush();
    match action_id {
        "open" => {
            let pushed = s.make_current(id).and_then(|()| push_sheet(s, id));
            effects.push(pushed.unwrap_or_else(failed));
        }
        "delete" => {
            // Rows are filtered by the launcher, so the list's revision never moves.
            let updated = s.delete(id).and_then(|()| history(s));
            effects.push(updated.map_or_else(failed, Effect::update_view));
        }
        _ => {}
    }
    Ok(effects)
}

/// The push of sheet `id`'s pad, noted as open at revision 0: a push of a pad already on
/// the stack replaces it, revision and all.
fn push_sheet(s: &sheets::Sheets, id: &str) -> Result<Effect, String> {
    let text = s.text(id)?;
    let pad = sheet_pad(id, &text)?;
    OPEN.with_borrow_mut(|open| open.insert(id.to_owned(), 0));
    Ok(Effect::push_view(pad))
}

/// Updates of every open pad, evaluated again after new rates or a new zone, which change
/// what its lines show. Unasked: nothing is saved, and no feed counts as used (only the
/// user's edits and opens do, or an open pad would keep the crypto feed due forever).
fn open_pad_updates() -> Vec<Effect> {
    let open: Vec<(String, u64)> =
        OPEN.with_borrow(|open| open.iter().map(|(id, rev)| (id.clone(), *rev)).collect());
    sheets::with(|s| {
        open.into_iter()
            .filter_map(|(id, revision)| {
                let text = s
                    .text(&id)
                    .map_err(|e| log::warn(&format!("reading sheet {id} failed: {e}")))
                    .ok()?;
                let (update, _) = with_context(|ctx| views::pad_update(&id, &text, revision, ctx));
                update.ok().map(Effect::update_view)
            })
            .collect()
    })
}

/// The pad of sheet `id` holding `text`. Opening a sheet counts as using the feeds its
/// lines need.
fn sheet_pad(id: &str, text: &str) -> Result<ScratchpadView, String> {
    let (pad, used) = with_context(|ctx| views::pad(id, text, ctx));
    note_rates_used(used);
    locate_for_sheets(used);
    Ok(pad?)
}

/// Runs `f` with the evaluation context: the current time, the user's zone, the stored
/// rates and the last location told. Returns what the evaluation used. `f` must not touch
/// [`rates::with`].
fn with_context<R>(f: impl FnOnce(&Context) -> R) -> (R, Used) {
    let here = travel::with(|t| t.here());
    rates::with(|feeds| {
        let ctx = Context::new(sheets::unix_now(), zone(), &feeds.rates)
            .with_rem(rem_base())
            .with_here(here);
        let result = f(&ctx);
        (result, ctx.used())
    })
}

/// The `rem-base` preference ([`rem_pixels`]).
fn rem_base() -> f64 {
    if let Some(px) = REM.get() {
        return px;
    }
    rem_pixels(preferences::get("rem-base").as_deref())
}

/// What a `rem-base` value says `1 rem` is: a positive number of pixels, else (no value, not
/// a number, zero or less) 16.
fn rem_pixels(value: Option<&str>) -> f64 {
    value
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|px| px.is_finite() && *px > 0.0)
        .unwrap_or(16.0)
}

/// Tells the feeds which of them an evaluation needed (memory only). It runs after
/// [`with_context`] has returned: both borrow the same cell.
fn note_rates_used(used: Used) {
    rates::with(|feeds| feeds.mark_used(used, sheets::unix_now()));
}

fn push_history(s: &sheets::Sheets) -> Effect {
    history(s).map_or_else(failed, Effect::push_view)
}

fn history(s: &sheets::Sheets) -> Result<View, String> {
    Ok(views::history(&s.entries()?, sheets::unix_now())?.into())
}

fn failed(message: String) -> Effect {
    Effect::toast(Toast::error("Could not change the sheets").message(message))
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::currency::Table;

    #[test]
    fn opening_a_sheet_counts_as_using_its_rates() {
        // A native test cannot ask the computer's zone (the import is the launcher's).
        ZONE.set(Some(zones::utc()));
        REM.set(Some(16.0));
        let now = sheets::unix_now();
        // Crypto 15 minutes old: due on a tick only when an answer used it lately.
        rates::with(|feeds| {
            feeds.rates.crypto = Some(Table {
                fetched: now - 900,
                values: [("BTC", 67_000.0)].into_iter().collect(),
            });
        });
        let due = || rates::with(|feeds| feeds.due_at(now, false));
        assert!(!due().crypto);
        // In order: neither plain math nor a fiat conversion makes crypto wanted.
        for (sheet, crypto_due) in [
            ("2 + 2", false),
            ("100 usd in rub", false),
            ("1 btc in usd", true),
        ] {
            sheet_pad("0", sheet).unwrap();
            assert_eq!(due().crypto, crypto_due, "after {sheet:?}");
        }
    }

    /// Copying a route's tile before its answer came copies nothing, and says so.
    #[test]
    fn nothing_is_copied_while_a_route_is_awaited() {
        assert_eq!(
            format!("{:?}", copy(travel::WAITING, travel::WAITING)),
            format!(
                "{:?}",
                vec![Effect::toast(Toast::error("Nothing to copy yet"))]
            )
        );
        assert_eq!(
            format!(
                "{:?}",
                copy(travel::WAITING, format!("x = {}", travel::WAITING))
            ),
            format!(
                "{:?}",
                vec![Effect::toast(Toast::error("Nothing to copy yet"))]
            )
        );
        assert_eq!(
            format!("{:?}", copy("4", "2 + 2 = 4")),
            format!("{:?}", vec![Effect::copy_text("2 + 2 = 4")])
        );
    }

    #[test]
    fn rem_base_values() {
        for (value, px) in [
            (None, 16.0),
            (Some("10"), 10.0),
            (Some(" 18.5 "), 18.5),
            (Some("0"), 16.0),
            (Some("-4"), 16.0),
            (Some("big"), 16.0),
            (Some("inf"), 16.0),
            (Some("NaN"), 16.0),
        ] {
            assert_eq!(rem_pixels(value), px, "{value:?}");
        }
    }
}
