//! Travel time (`time from Paris to Berlin by car`) through the public OSRM server of FOSSGIS,
//! `routing.openstreetmap.de` (keyless, fair use). Search only: a sheet never waits for the
//! network.
//!
//! A search that answers a route makes it the pending one and waits for the query to rest
//! [`REST_MS`]; then the route is fetched, unless its answer is known or asked for already.
//! A route with no origin (`time to Berlin by car`) asks the launcher where the computer is
//! first, once per rest, and is fetched from there. Answers, good or not, are kept for the
//! session by (mode, from, to) to 4 decimals; a failed one is forgotten when the route is
//! searched again, so that it is retried. Only the pending route's answer redraws its tile.
//! One route request is in flight at a time, so that routes never take all of the host's
//! concurrent requests from the rate feeds: a route due meanwhile is fetched once it answers,
//! or once it is forgotten, [`WATCHDOG_S`] after it started with no answer.
//!
//! A distance from or to the user's location (`distance to Berlin`) asks where the computer
//! is too once its search rests, but only while that is not known: once told, the location
//! is kept for the session, and sheets and Home tiles read it as well (a sheet asks once
//! when it needs one and none was ever told; Home never asks).
//!
//! This module holds the state and decides; `lib.rs` makes the calls (timers, `http`,
//! `location`), so that all of it runs in native tests.

use std::cell::RefCell;
use std::collections::HashMap;

use tomakast_plugin::{RequestId, TimerId};

use crate::engine::places::{self, Point};
use crate::engine::{Mode, Route, km_unit, rounded_distance};
use crate::json::{self, Json};

/// How long the query must rest before its route is fetched, as the weather plugin waits.
pub const REST_MS: u64 = 300;

/// The `user-agent` of every request: OSRM's fair use asks clients to name themselves.
pub const USER_AGENT: &str = concat!("tomakast-calc/", env!("CARGO_PKG_VERSION"));

/// What a route's search tile shows while its answer is awaited.
pub const WAITING: &str = "…";

/// How long a route request may wait for its answer before it is forgotten, in seconds: the
/// host gives up on a request after 30, and its `http-done` could still be lost.
pub const WATCHDOG_S: i64 = 35;

/// What a route whose request was forgotten shows.
const FORGOTTEN: &str = "Routing request failed";

/// The OSRM request of `mode` from `from` to `to` (latitude, longitude; OSRM wants longitude
/// first), the coordinates rounded to 4 decimals (about 11 m).
pub fn url(mode: Mode, from: Point, to: Point) -> String {
    let profile = match mode {
        Mode::Car => "car",
        Mode::Bike => "bike",
        Mode::Foot => "foot",
    };
    let deg = |x: f64| (x * 1e4).round() / 1e4;
    format!(
        "https://routing.openstreetmap.de/routed-{profile}/route/v1/driving/{},{};{},{}?overview=false",
        deg(from.1),
        deg(from.0),
        deg(to.1),
        deg(to.0)
    )
}

/// An OSRM answer: the first route's duration in seconds and distance in metres, or why
/// there is none, in words for the tile.
pub fn parse(status: u16, body: &[u8]) -> Result<(f64, f64), String> {
    let server = || format!("Routing server error {status}");
    let Some(answer) = std::str::from_utf8(body).ok().and_then(json::parse) else {
        return Err(server());
    };
    match answer.get("code") {
        Some(Json::Str(code)) if code == "Ok" && status == 200 => {}
        // No road between the places, or none near one of them.
        Some(Json::Str(code)) if code == "NoRoute" || code == "NoSegment" => {
            return Err("No route".into());
        }
        _ => return Err(server()),
    }
    let first = match answer.get("routes") {
        Some(Json::Arr(routes)) => routes.first(),
        _ => None,
    };
    let Some(route) = first else {
        return Err("No route".into());
    };
    match (route.get("duration"), route.get("distance")) {
        (Some(&Json::Num(seconds)), Some(&Json::Num(metres)))
            if seconds.is_finite() && metres.is_finite() && seconds >= 0.0 && metres >= 0.0 =>
        {
            Ok((seconds, metres))
        }
        _ => Err(server()),
    }
}

/// A travel time and road distance: `10 h 47 min · 1 051 km`, `25 min · 4.2 km`.
pub fn format(seconds: f64, metres: f64) -> String {
    let minutes = (seconds / 60.0).round() as u64;
    let time = match (minutes / 60, minutes % 60) {
        (0, 0) => "< 1 min".to_owned(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    };
    format!("{time} · {}", km_text(metres / 1000.0))
}

/// A distance in km: whole km grouped by 3 (`1 051 km`), one decimal below 10 km (`4.2 km`),
/// by the distance rounded to that decimal (9.96 km is `10 km`), as a city distance is shown
/// ([`rounded_distance`]).
pub fn km_text(km: f64) -> String {
    rounded_distance(km, km_unit())
}

/// The mode in words, as the tile's caption.
pub fn mode_words(mode: Mode) -> &'static str {
    match mode {
        Mode::Car => "Driving",
        Mode::Bike => "Cycling",
        Mode::Foot => "Walking",
    }
}

/// A route as the cache knows it: the mode and both ends to 4 decimals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    mode: Mode,
    ends: [i64; 4],
}

impl Key {
    fn new(mode: Mode, from: Point, to: Point) -> Key {
        let q = |x: f64| (x * 1e4).round() as i64;
        Key {
            mode,
            ends: [q(from.0), q(from.1), q(to.0), q(to.1)],
        }
    }

    /// The request of this route.
    pub fn url(&self) -> String {
        let [a, b, c, d] = self.ends.map(|x| x as f64 / 1e4);
        url(self.mode, (a, b), (c, d))
    }
}

/// What to do once the search rested.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Fetch this route.
    Fetch(Key),
    /// Ask the launcher where the computer is; its answer goes to [`Travel::located`].
    Locate,
    Nothing,
}

/// What calc holds about travel times.
#[derive(Default)]
pub struct Travel {
    /// Answers by route, for the session: the time and distance, or why there is none.
    cache: HashMap<Key, Result<(f64, f64), String>>,
    /// The requests that wait for their answer, their routes and when they started (unix
    /// seconds).
    requests: HashMap<RequestId, (Key, i64)>,
    /// The route of the latest search, if it answered one.
    pending: Option<Route>,
    /// The search's rest timer, while it runs.
    pub rest: Option<TimerId>,
    /// The one-shot timer of the request in flight, which [`expire`](Self::expire)s it when
    /// no answer came.
    pub watchdog: Option<TimerId>,
    /// The pending route waits for the location to be fetched.
    locating: bool,
    /// The last location the launcher told, or why it knows none; `None` before any.
    here: Option<Result<Point, String>>,
    /// The latest search answered a distance from or to the user's location.
    needs_here: bool,
    /// A location request is out, its answer not yet come.
    pub asking: bool,
}

thread_local! {
    static STATE: RefCell<Travel> = RefCell::default();
}

/// Runs `f` on the plugin's travel state. `f` must not call `with` again.
pub fn with<R>(f: impl FnOnce(&mut Travel) -> R) -> R {
    STATE.with(|state| f(&mut state.borrow_mut()))
}

impl Travel {
    /// Where the user is, when the launcher has told.
    pub fn here(&self) -> Option<Point> {
        self.here.as_ref().and_then(|here| here.clone().ok())
    }

    /// Whether the launcher never told where the user is (nor that it cannot).
    pub fn never_located(&self) -> bool {
        self.here.is_none()
    }

    /// What a tile whose answer needs the user's location shows while it is not known:
    /// [`WAITING`], or `Location unknown` once the launcher said it cannot tell.
    pub fn awaited(&self) -> &'static str {
        if matches!(self.here, Some(Err(_))) {
            "Location unknown"
        } else {
            WAITING
        }
    }

    /// Where `route` starts: its own origin, else the user's location when known.
    pub fn origin(&self, route: &Route) -> Option<Point> {
        route
            .from
            .or_else(|| self.here.as_ref().and_then(|here| here.clone().ok()))
    }

    fn key(&self, route: &Route) -> Option<Key> {
        Some(Key::new(route.mode, self.origin(route)?, route.to))
    }

    /// A search answered `route`, or no route: it becomes the pending one, and a failed
    /// answer of it is forgotten (it is fetched again). Returns whether the search should
    /// rest before a fetch: always without an origin (the location is asked again), else
    /// when no answer is known.
    pub fn searched(&mut self, route: Option<Route>) -> bool {
        self.pending = route;
        self.locating = false;
        self.needs_here = false;
        let Some(route) = route else {
            return false;
        };
        let key = self.key(&route);
        if let Some(key) = key
            && matches!(self.cache.get(&key), Some(Err(_)))
        {
            self.cache.remove(&key);
        }
        route.from.is_none() || key.is_some_and(|key| !self.cache.contains_key(&key))
    }

    /// The search (with no route) answered a distance from or to the user's location.
    /// Returns whether the search should rest before asking where the user is: when that
    /// is not known yet.
    pub fn searched_here(&mut self) -> bool {
        self.needs_here = self.pending.is_none();
        self.needs_here && self.here().is_none()
    }

    /// Whether `timer` is the search's rest timer; if so it no longer runs.
    pub fn rest_fired(&mut self, timer: TimerId) -> bool {
        let fired = self.rest == Some(timer);
        if fired {
            self.rest = None;
        }
        fired
    }

    /// The search rested: what to do for its route.
    pub fn rested(&mut self) -> Next {
        let Some(route) = self.pending else {
            if self.needs_here && self.here().is_none() {
                self.locating = true;
                return Next::Locate;
            }
            return Next::Nothing;
        };
        if route.from.is_none() {
            self.locating = true;
            return Next::Locate;
        }
        self.due(&route).map_or(Next::Nothing, Next::Fetch)
    }

    /// The key of `route` when it should be fetched: it has an origin, no answer is known,
    /// and no request is in flight (its own or another route's).
    fn due(&self, route: &Route) -> Option<Key> {
        let key = self.key(route)?;
        (self.requests.is_empty() && !self.cache.contains_key(&key)).then_some(key)
    }

    /// A request answered: the pending route's key, when it is due and waited only for that
    /// (its search rested, and it is not waiting for the location).
    pub fn next_due(&self) -> Option<Key> {
        if self.rest.is_some() || self.locating {
            return None;
        }
        self.pending.and_then(|route| self.due(&route))
    }

    /// The fetch of `key` started as `request` at `now` (unix seconds).
    pub fn started(&mut self, request: RequestId, key: Key, now: i64) {
        self.requests.insert(request, (key, now));
    }

    /// Whether `timer` is the watchdog's; if so it no longer runs.
    pub fn watchdog_fired(&mut self, timer: TimerId) -> bool {
        let fired = self.watchdog == Some(timer);
        if fired {
            self.watchdog = None;
        }
        fired
    }

    /// The watchdog to cancel, now that no request waits for an answer (it was answered or
    /// forgotten): taken, so that it fires no needless expiry.
    pub fn idle_watchdog(&mut self) -> Option<TimerId> {
        if !self.requests.is_empty() {
            return None;
        }
        self.watchdog.take()
    }

    /// Forgets the requests that have waited [`WATCHDOG_S`] or more at `now`: their routes
    /// failed (until searched again), and the next route may be fetched. Returns whether the
    /// search's tile shows one of them.
    pub fn expire(&mut self, now: i64) -> bool {
        let stale: Vec<RequestId> = self
            .requests
            .iter()
            .filter(|(_, (_, started))| now - started >= WATCHDOG_S)
            .map(|(request, _)| *request)
            .collect();
        let mut shown = false;
        for request in stale {
            if let Some((key, _)) = self.requests.remove(&request) {
                self.cache.insert(key, Err(FORGOTTEN.into()));
                shown |= self.is_pending(key);
            }
        }
        shown
    }

    /// The fetch of `key` could not start: `why` is its answer until the route is searched
    /// again. Returns whether the search's tile shows it.
    pub fn failed(&mut self, key: Key, why: String) -> bool {
        self.cache.insert(key, Err(why));
        self.is_pending(key)
    }

    /// Whether `request` is a route's.
    pub fn asked(&self, request: RequestId) -> bool {
        self.requests.contains_key(&request)
    }

    /// The answer to `request`: kept for its route. `None` when the request is not a
    /// route's, else whether the search's tile shows it.
    pub fn answered(
        &mut self,
        request: RequestId,
        answer: Result<(f64, f64), String>,
    ) -> Option<bool> {
        let (key, _) = self.requests.remove(&request)?;
        self.cache.insert(key, answer);
        Some(self.is_pending(key))
    }

    fn is_pending(&self, key: Key) -> bool {
        self.pending.and_then(|route| self.key(&route)) == Some(key)
    }

    /// The launcher told where the computer is, asked or not (`Err`: it does not know).
    /// Returns the route to fetch, when the pending one waited for it, and whether the
    /// search's tile changes (its route or its distance starts or ends at the location).
    pub fn located(&mut self, answer: Result<Point, String>) -> (Option<Key>, bool) {
        self.here = Some(answer);
        self.asking = false;
        let Some(route) = self.pending.filter(|route| route.from.is_none()) else {
            self.locating = false;
            return (None, self.needs_here);
        };
        let waited = std::mem::take(&mut self.locating);
        (waited.then(|| self.due(&route)).flatten(), true)
    }

    /// What the search tile of `route` shows as its result: the travel time and road
    /// distance, why there is none, `Location unknown`, or [`WAITING`].
    pub fn shown(&self, route: &Route) -> String {
        let Some(key) = self.key(route) else {
            return self.awaited().into();
        };
        match self.cache.get(&key) {
            Some(Ok((seconds, metres))) => format(*seconds, *metres),
            Some(Err(why)) => why.clone(),
            None => WAITING.into(),
        }
    }

    /// What Copy Result copies for `route`: the travel time once fetched, else the
    /// straight-line distance, else what the tile shows.
    pub fn copied(&self, route: &Route) -> String {
        let fetched = self.key(route).and_then(|key| self.cache.get(&key));
        match (fetched, self.origin(route)) {
            (Some(Ok((seconds, metres))), _) => format(*seconds, *metres),
            (_, Some(from)) => km_text(places::km(from, route.to)),
            (_, None) => self.shown(route),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &[u8] = br#"{"code":"Ok","routes":[{"duration":38824.3,"distance":1050893.2}]}"#;
    const PARIS: Point = (48.8566, 2.3522);
    const BERLIN: Point = (52.52, 13.405);

    fn by_car(from: Option<Point>) -> Route {
        Route {
            from,
            to: BERLIN,
            mode: Mode::Car,
        }
    }

    #[test]
    fn answers_are_read() {
        assert_eq!(parse(200, OK), Ok((38824.3, 1050893.2)));
        assert_eq!(
            parse(200, br#"{"code":"NoRoute","routes":[]}"#),
            Err("No route".into())
        );
        // The code says it whatever the status (an OSRM error may come with a 4xx).
        assert_eq!(
            parse(400, br#"{"code":"NoRoute","message":"Impossible route"}"#),
            Err("No route".into())
        );
        assert_eq!(parse(503, b""), Err("Routing server error 503".into()));
        assert_eq!(
            parse(400, br#"{"code":"InvalidQuery"}"#),
            Err("Routing server error 400".into())
        );
        assert_eq!(
            parse(200, b"<html>"),
            Err("Routing server error 200".into())
        );
    }

    #[test]
    fn times_and_distances_are_written() {
        assert_eq!(format(38824.3, 1050893.2), "10 h 47 min · 1 051 km");
        assert_eq!(format(1500.0, 4200.0), "25 min · 4.2 km");
        assert_eq!(format(1500.0, 18_000.0), "25 min · 18 km");
        assert_eq!(format(7200.0, 150_000.0), "2 h · 150 km");
        assert_eq!(format(10.0, 50.0), "< 1 min · 0.1 km");
        // Rounded first, then written: 9.96 km is 10 km, not `10.0 km`.
        assert_eq!(km_text(9.96), "10 km");
        assert_eq!(km_text(9.94), "9.9 km");
        assert_eq!(km_text(9.95), "10 km");
        assert_eq!(km_text(10.4), "10 km");
        assert_eq!(km_text(0.04), "0.0 km");
    }

    /// The watchdog of a request answered in time is cancelled: it would fire a needless
    /// expiry. While a request waits it stays.
    #[test]
    fn an_answered_request_leaves_no_watchdog() {
        let mut t = Travel::default();
        t.searched(Some(by_car(Some(PARIS))));
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        t.started(1, key, 1_000);
        t.watchdog = Some(7);
        assert_eq!(t.idle_watchdog(), None);
        assert_eq!(t.watchdog, Some(7));
        t.answered(1, parse(200, OK));
        assert_eq!(t.idle_watchdog(), Some(7));
        assert_eq!(t.watchdog, None);
        assert_eq!(t.idle_watchdog(), None);
    }

    /// An answer that never comes (a lost `http-done`) would hold every later route back:
    /// a request older than 35 s is forgotten, its route says it failed, and the route the
    /// search waits on is fetched.
    #[test]
    fn a_request_unanswered_for_35_s_is_forgotten() {
        let mut t = Travel::default();
        let first = by_car(Some(PARIS));
        t.searched(Some(first));
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        t.started(1, key, 1_000);
        let second = Route {
            from: Some(BERLIN),
            to: PARIS,
            mode: Mode::Car,
        };
        t.searched(Some(second));
        assert_eq!(t.rested(), Next::Nothing);
        assert!(!t.expire(1_034));
        assert!(t.asked(1));
        assert_eq!(t.next_due(), None);
        // Not the search's route: its tile does not change, but the search's is fetched.
        assert!(!t.expire(1_035));
        assert!(!t.asked(1));
        assert_eq!(t.next_due(), Some(Key::new(Mode::Car, BERLIN, PARIS)));
        assert_eq!(t.shown(&first), "Routing request failed");
        // A late answer is no route's.
        assert_eq!(t.answered(1, parse(200, OK)), None);
        // The search's own route: its tile says so, and a new search retries it.
        let mut t = Travel::default();
        t.searched(Some(first));
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        t.started(2, key, 1_000);
        assert!(t.expire(1_100));
        assert_eq!(t.shown(&first), "Routing request failed");
        assert!(t.searched(Some(first)));
        assert_eq!(t.rested(), Next::Fetch(key));
    }

    #[test]
    fn the_request_names_longitude_first() {
        assert_eq!(
            url(Mode::Car, PARIS, BERLIN),
            "https://routing.openstreetmap.de/routed-car/route/v1/driving/2.3522,48.8566;13.405,52.52?overview=false"
        );
        assert!(url(Mode::Bike, PARIS, BERLIN).contains("/routed-bike/"));
        assert!(url(Mode::Foot, PARIS, BERLIN).contains("/routed-foot/"));
        // Rounded to 4 decimals, as the cache keys.
        let near = (48.856_614_9, 2.352_221_9);
        assert_eq!(url(Mode::Car, near, BERLIN), url(Mode::Car, PARIS, BERLIN));
        assert_eq!(
            Key::new(Mode::Car, near, BERLIN).url(),
            url(Mode::Car, PARIS, BERLIN)
        );
        assert_eq!(USER_AGENT, "tomakast-calc/0.1.0");
    }

    #[test]
    fn a_route_is_fetched_once_its_search_rests() {
        let mut t = Travel::default();
        let route = by_car(Some(PARIS));
        assert!(t.searched(Some(route)));
        assert_eq!(t.shown(&route), WAITING);
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        assert_eq!(key.url(), url(Mode::Car, PARIS, BERLIN));
        t.started(7, key, 0);
        assert!(t.asked(7));
        // Asked already: another rest fetches nothing.
        assert!(t.searched(Some(route)));
        assert_eq!(t.rested(), Next::Nothing);
        assert_eq!(t.answered(8, Ok((1.0, 1.0))), None);
        assert_eq!(t.answered(7, parse(200, OK)), Some(true));
        assert_eq!(t.shown(&route), "10 h 47 min · 1 051 km");
        assert_eq!(t.copied(&route), "10 h 47 min · 1 051 km");
        // Known: a new search needs no rest.
        assert!(!t.searched(Some(route)));
        assert_eq!(t.rested(), Next::Nothing);
    }

    #[test]
    fn an_answer_for_another_route_redraws_nothing() {
        let mut t = Travel::default();
        let route = by_car(Some(PARIS));
        t.searched(Some(route));
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        t.started(1, key, 0);
        t.searched(None);
        assert_eq!(t.rested(), Next::Nothing);
        assert_eq!(t.answered(1, parse(200, OK)), Some(false));
        // Kept all the same.
        assert!(!t.searched(Some(route)));
    }

    #[test]
    fn a_failure_shows_and_is_retried_on_the_next_search() {
        let mut t = Travel::default();
        let route = by_car(Some(PARIS));
        t.searched(Some(route));
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        t.started(1, key, 0);
        assert_eq!(t.answered(1, parse(503, b"")), Some(true));
        assert_eq!(t.shown(&route), "Routing server error 503");
        // Copy falls back to the straight-line distance.
        assert!(t.copied(&route).ends_with(" km"), "{}", t.copied(&route));
        assert!(t.searched(Some(route)));
        assert_eq!(t.shown(&route), WAITING);
        assert_eq!(t.rested(), Next::Fetch(key));
        assert!(t.failed(key, FORGOTTEN.into()));
        assert_eq!(t.shown(&route), "Routing request failed");
    }

    /// One route request at a time (the host's concurrent requests are shared with the rate
    /// feeds): a route that rests while another's request is in flight is fetched once that
    /// answers, if it is still the search's and its search has rested.
    #[test]
    fn one_route_request_at_a_time() {
        let mut t = Travel::default();
        let first = by_car(Some(PARIS));
        let second = Route {
            from: Some(BERLIN),
            to: PARIS,
            mode: Mode::Car,
        };
        t.searched(Some(first));
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        t.started(1, key, 0);
        assert!(t.searched(Some(second)));
        assert_eq!(t.rested(), Next::Nothing);
        assert_eq!(t.answered(1, parse(200, OK)), Some(false));
        let due = t.next_due().expect("the second route");
        assert_eq!(due, Key::new(Mode::Car, BERLIN, PARIS));
        t.started(2, due, 0);
        assert_eq!(t.next_due(), None);
        // A third route searched while the second is in flight waits for its rest first.
        let third = by_car(Some(BERLIN));
        assert!(t.searched(Some(third)));
        t.rest = Some(9);
        assert_eq!(t.answered(2, parse(200, OK)), Some(false));
        assert_eq!(t.next_due(), None);
        assert!(t.rest_fired(9));
        assert!(matches!(t.rested(), Next::Fetch(_)));
        // A route no longer searched is not fetched when the request in flight answers.
        let mut t = Travel::default();
        t.searched(Some(first));
        let Next::Fetch(key) = t.rested() else {
            panic!("a fetch");
        };
        t.started(1, key, 0);
        t.searched(Some(second));
        assert_eq!(t.rested(), Next::Nothing);
        t.searched(None);
        t.answered(1, parse(200, OK));
        assert_eq!(t.next_due(), None);
    }

    #[test]
    fn a_route_from_here_asks_the_location_once_per_rest() {
        let mut t = Travel::default();
        let route = by_car(None);
        assert!(t.searched(Some(route)));
        assert_eq!(t.shown(&route), WAITING);
        assert_eq!(t.copied(&route), WAITING);
        assert_eq!(t.rested(), Next::Locate);
        let (fetch, redraw) = t.located(Ok(PARIS));
        assert!(redraw);
        assert_eq!(fetch, Some(Key::new(Mode::Car, PARIS, BERLIN)));
        // A location told unasked changes the tile but fetches nothing.
        assert_eq!(t.located(Ok(PARIS)), (None, true));
        // No location: the tile says so.
        assert!(t.searched(Some(route)));
        assert_eq!(t.rested(), Next::Locate);
        assert_eq!(t.located(Err("no fix".into())), (None, true));
        assert_eq!(t.shown(&route), "Location unknown");
        // Without a route searched, a location changes nothing.
        t.searched(None);
        assert_eq!(t.located(Ok(PARIS)), (None, false));
    }

    /// A distance from here asks where the user is once its search rests, only while that
    /// is not known; the location's answer redraws its tile. A later search forgets it.
    #[test]
    fn a_distance_from_here_asks_only_while_the_location_is_unknown() {
        let mut t = Travel::default();
        assert_eq!(t.awaited(), WAITING);
        assert!(!t.searched(None));
        assert!(t.searched_here());
        assert_eq!(t.rested(), Next::Locate);
        assert_eq!(t.located(Err("no fix".into())), (None, true));
        assert_eq!((t.awaited(), t.here()), ("Location unknown", None));
        // Refused: asked again on the next rest.
        t.searched(None);
        assert!(t.searched_here());
        assert_eq!(t.rested(), Next::Locate);
        assert_eq!(t.located(Ok(PARIS)), (None, true));
        assert_eq!(t.here(), Some(PARIS));
        // Known: no rest, nothing asked.
        t.searched(None);
        assert!(!t.searched_here());
        assert_eq!(t.rested(), Next::Nothing);
        // Another search: a location redraws nothing.
        t.searched(None);
        assert_eq!(t.located(Ok(PARIS)), (None, false));
        // A route searched does not need it as a distance does.
        t.searched(Some(by_car(Some(PARIS))));
        assert!(!t.searched_here());
    }
}
