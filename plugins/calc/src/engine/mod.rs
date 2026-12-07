//! The calculator's pure expression engine: no WASM, no SDK, no I/O.

pub mod color;
pub mod currency;
mod eval;
mod format;
mod lexer;
mod parser;
pub mod places;
mod time;
mod units;
pub mod zones;

use std::cell::Cell;

use eval::Env;
use parser::{Expr, Stmt};

pub use color::{Color, Form};
pub use currency::{Rates, Table};
pub use format::{format, group, raw, rounded_distance};
pub use places::{Mode, Route};
pub use time::Moment;
pub use units::{Dim, Unit};
pub use zones::ZoneId;

/// What a line evaluates to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    /// A number with an optional unit.
    Num { number: f64, unit: Option<Unit> },
    /// A whole number shown in base 2, 8 or 16 (`255 in hex`); a plain number in arithmetic.
    Based { number: f64, base: Base },
    /// A date, or a date and time, in a zone.
    Moment(Moment),
    /// A week, its first and last dates (`week 44`); shown, not calculated with.
    Span(Moment, Moment),
    /// A colour, with the form it is shown in.
    Color(Color),
    /// A share shown as a percentage (`0.35 as %` is 0.35, printed `35%`); a plain number in
    /// arithmetic, and a percentage wherever it is kept (`prev of 80`).
    Percent(f64),
    /// A plain number shown as a fraction: `1 3/4`, or `7/4` when `improper`.
    Fraction { number: f64, improper: bool },
    /// A plain number shown in scientific notation (`1.5e6`).
    Sci(f64),
    /// A WCAG 2 contrast ratio, shown with its grade (`4.5:1 AA`); a plain number in
    /// arithmetic.
    Contrast(f64),
    /// A quantity shown in parts (`2 h 25 min`, `6 ft 3 in`); its number and unit in
    /// arithmetic, which drops the parts.
    Mixed {
        number: f64,
        unit: Unit,
        parts: Parts,
    },
    /// A trip whose travel time search fetches (`time from Paris to Berlin by car`); in a
    /// sheet the line says it works in search only.
    Route(Route),
    /// A city distance (`distance from Paris to Berlin`), in a length unit: shown rounded as
    /// a travel time's road distance is (`878 km`, `4.2 km`), also once converted to another
    /// length (`in mi`); its number and unit in arithmetic, which drops the rounding.
    Distance { number: f64, unit: Unit },
}

/// The kilometre, the unit a city distance is computed in.
pub fn km_unit() -> Unit {
    units::lookup("km").expect("`km` is a unit")
}

/// The units a [`Value::Mixed`] is shown in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Parts {
    /// A duration in days, hours, minutes and seconds, the parts that are not zero.
    Auto,
    /// Two or three units of one dimension, largest first (`years and months`).
    /// By reference: a unit is 40 bytes, and a `Value` is on every frame of the parser.
    Units([Option<&'static Unit>; 3]),
}

/// What an evaluation may know about the world: the current time, the user's zone and the
/// stored exchange rates. The engine reads no clock and no storage; the caller passes them in.
pub struct Context<'a> {
    /// Unix seconds.
    pub now: i64,
    pub zone: ZoneId,
    pub rates: &'a Rates,
    /// What `1 rem` and `1 em` are in pixels (the `rem-base` preference).
    pub rem: f64,
    /// Where the user is, when the launcher has told (`distance to Berlin`).
    pub here: Option<places::Point>,
    used: Cell<Used>,
}

impl<'a> Context<'a> {
    pub fn new(now: i64, zone: ZoneId, rates: &'a Rates) -> Context<'a> {
        Context {
            now,
            zone,
            rates,
            rem: 16.0,
            here: None,
            used: Cell::new(Used::default()),
        }
    }

    /// The same context with `1 rem` and `1 em` being `px` pixels.
    pub fn with_rem(self, px: f64) -> Self {
        Context { rem: px, ..self }
    }

    /// The same context with the user at `here` (`None`: not known).
    pub fn with_here(self, here: Option<places::Point>) -> Self {
        Context { here, ..self }
    }

    /// Where the user is, noted as needed; an error when it is not known.
    fn location(&self) -> Result<places::Point, String> {
        self.mark(|used| used.here = true);
        self.here.ok_or_else(|| "location unknown".into())
    }

    /// What the evaluations so far relied on.
    pub fn used(&self) -> Used {
        self.used.get()
    }

    /// Notes that an evaluation read `zone`.
    fn mark_zone(&self) {
        self.mark(|used| used.zone = true);
    }

    /// Notes that an evaluation needed the feed that prices `code`; USD needs none.
    fn mark_rate(&self, code: &str) {
        if code == "USD" {
            return;
        }
        if currency::is_crypto(code) {
            self.mark(|used| used.crypto = true);
        } else {
            self.mark(|used| used.fiat = true);
        }
    }

    fn mark(&self, set: impl FnOnce(&mut Used)) {
        let mut used = self.used.get();
        set(&mut used);
        self.used.set(used);
    }
}

/// What an evaluation relied on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Used {
    /// It read the user's time zone (`today`, a date, a clock without a zone, `until` or
    /// `to date`; not `now`, the same instant in every zone).
    pub zone: bool,
    /// It needed the fiat rates, whether or not they were there.
    pub fiat: bool,
    /// It needed the crypto rates, whether or not they were there.
    pub crypto: bool,
    /// It needed the user's location, whether or not it was known.
    pub here: bool,
}

/// A base a whole number can be shown in, 2 to 36.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Base(pub u32);

impl Base {
    pub const BIN: Base = Base(2);
    pub const OCT: Base = Base(8);
    pub const HEX: Base = Base(16);
}

impl Value {
    pub fn plain(number: f64) -> Value {
        Value::Num { number, unit: None }
    }

    pub fn with_unit(number: f64, unit: Option<Unit>) -> Value {
        Value::Num { number, unit }
    }

    /// The number and unit an arithmetic operand stands for (`Based`, `Percent`, `Fraction`
    /// and `Sci` are plain numbers, `Mixed` its number and unit); a moment or a colour is
    /// none.
    pub fn quantity(&self) -> Option<(f64, Option<Unit>)> {
        match *self {
            Value::Num { number, unit } => Some((number, unit)),
            Value::Mixed { number, unit, .. } | Value::Distance { number, unit } => {
                Some((number, Some(unit)))
            }
            Value::Based { number, .. }
            | Value::Percent(number)
            | Value::Fraction { number, .. }
            | Value::Sci(number)
            | Value::Contrast(number) => Some((number, None)),
            Value::Moment(_) | Value::Span(..) | Value::Color(_) | Value::Route(_) => None,
        }
    }
}

/// The outcome of one line of a sheet.
#[derive(Debug, Clone, PartialEq)]
pub enum LineResult {
    Empty,
    Value(Value),
    Assign(String, Value),
    Error(String),
}

/// The longest line that is evaluated, in bytes.
const MAX_LINE_BYTES: usize = 1024;

/// A scratchpad: lines evaluated top to bottom, sharing variables and `prev`.
pub struct Sheet;

impl Sheet {
    /// Evaluates `text` line by line. There is exactly one result per line (`split('\n')`),
    /// so a final newline yields a final `Empty`. `prev` is the last value or assignment;
    /// empty lines and errors leave it alone.
    pub fn eval(text: &str, ctx: &Context) -> Vec<LineResult> {
        let mut env = Env::default();
        text.split('\n')
            .map(|line| eval_line(&mut env, ctx, line.strip_suffix('\r').unwrap_or(line)))
            .collect()
    }
}

/// Evaluates one line of a sheet and keeps what it made in `env`: an assignment's variable,
/// and `prev`, the last value or assignment (empty lines and errors leave it alone). Whether
/// either is a percentage is kept too: a percentage is one wherever it is kept; and so is
/// whether it is a colour written in hex.
fn eval_line(env: &mut Env, ctx: &Context, line: &str) -> LineResult {
    if line.len() > MAX_LINE_BYTES {
        return LineResult::Error("line too long".into());
    }
    // A `#` is a colour only where the whole line then works; otherwise it starts a
    // comment, as it always did. When both readings fail, the colour's error is shown.
    match lexer::lex_colors(line) {
        Ok(toks) if has_color(&toks) => {
            // A colour that does not even parse (`issue #1234`) was meant as a comment.
            let parsed = parse(env, toks.clone()).is_ok();
            match eval_toks(env, ctx, Ok(toks)) {
                LineResult::Error(colored) => match eval_toks(env, ctx, lexer::lex(line)) {
                    LineResult::Error(plain) => {
                        LineResult::Error(if parsed { colored } else { plain })
                    }
                    result => result,
                },
                result => result,
            }
        }
        _ => eval_toks(env, ctx, lexer::lex(line)),
    }
}

/// Parses a sheet line's tokens, where a variable of a word's name wins.
fn parse(env: &Env, toks: Vec<lexer::Tok>) -> Result<Stmt, String> {
    parser::parse_with(toks, &|name| env.vars.contains_key(name))
}

/// Whether the tokens hold a colour written with `#`.
fn has_color(toks: &[lexer::Tok]) -> bool {
    toks.iter().any(|t| matches!(t, lexer::Tok::Hex(_)))
}

/// [`eval_line`] for one reading of the line; `env` changes only when it succeeds.
fn eval_toks(env: &mut Env, ctx: &Context, toks: Result<Vec<lexer::Tok>, String>) -> LineResult {
    let toks = match toks {
        Ok(toks) if toks.is_empty() => return LineResult::Empty,
        Ok(toks) => toks,
        Err(e) => return LineResult::Error(e),
    };
    let (name, e) = match parse(env, toks) {
        Ok(Stmt::Expr(e)) => (None, e),
        Ok(Stmt::Assign(name, e)) => (Some(name), e),
        Err(e) => return LineResult::Error(e),
    };
    let v = match eval::eval(env, ctx, &e) {
        // A sheet is evaluated at once and never waits for the network.
        Ok(Value::Route(_)) => {
            return LineResult::Error("travel time works in search only".into());
        }
        Ok(v) => v,
        Err(e) => return LineResult::Error(e),
    };
    let percent = eval::is_percent(env, &e) || matches!(v, Value::Percent(_));
    let hex = eval::written_hex(env, &e);
    env.prev = Some(v);
    env.prev_percent = percent;
    env.prev_hex = hex;
    let Some(name) = name else {
        return LineResult::Value(v);
    };
    for (set, holds) in [(&mut env.percents, percent), (&mut env.hexes, hex)] {
        if holds {
            set.insert(name.clone());
        } else {
            set.remove(&name);
        }
    }
    env.vars.insert(name.clone(), v);
    LineResult::Assign(name, v)
}

/// Evaluates a search query, or returns `None` unless it is clearly math: it parses
/// completely, evaluates without error, and contains an operator, a function, a percentage
/// or a percentage phrase, a conversion (`in`/`to`/`as`), `until`, the constant `pi`, a
/// time word (`now`, `today`) or a weekday (`monday`), a date phrase (`in 3 days`, `week 44`,
/// `days since march`) or an ISO timestamp (`2024-03-15T14:30Z`). A number
/// alone (`42`), a date (`2026-11-19`, `31 dec`), a clock time (`5pm`), a bare unit value
/// (`10 km`), anything with a `#` and anything that errors give `None`; search never shows
/// an error row. Variables and `prev` do not exist here, so `now` is always the moment.
pub fn eval_query(query: &str, ctx: &Context) -> Option<Value> {
    if query.len() > MAX_LINE_BYTES {
        return None;
    }
    let query = query.trim();
    if query.is_empty() || looks_like_date(query) {
        return None;
    }
    // A `#` that is not a colour starts a comment, and a query with a comment is not math.
    let toks = lexer::lex_colors(query).ok()?;
    let colors = toks
        .iter()
        .filter(|t| matches!(t, lexer::Tok::Hex(_)))
        .count();
    if query.matches('#').count() != colors {
        return None;
    }
    let Stmt::Expr(expr) = parser::parse(toks).ok()? else {
        return None;
    };
    if !is_mathy(&expr) {
        return None;
    }
    eval::eval(&Env::default(), ctx, &expr).ok()
}

/// Whether the expression is more than a number, a unit value, a date, a clock time or a
/// lone word. A literal in another base is a conversion (`0xff` is 255). A bare `e` is not
/// math (it is a letter people type); `pi` alone is, and so are the time words.
fn is_mathy(e: &Expr) -> bool {
    match e {
        // A colour written in hex is a conversion, as `0xff` is.
        Expr::Lit(Value::Color(_)) => true,
        Expr::Lit(_) | Expr::Clock { .. } | Expr::Date { .. } => false,
        Expr::Radix(_)
        | Expr::Until(..)
        | Expr::ColorCall { .. }
        | Expr::ColorOp(..)
        | Expr::Distance(..)
        | Expr::Route(_) => true,
        // The date words and phrases, and a timestamp (shown in the user's zone).
        Expr::Since(..)
        | Expr::Left(..)
        | Expr::WorkdaysIn { .. }
        | Expr::Week { .. }
        | Expr::Weekday(..)
        | Expr::Relative { .. }
        | Expr::Interval(..)
        | Expr::Later(..)
        | Expr::ZoneDiff(_)
        | Expr::Stamp { .. } => true,
        Expr::Name(name) => {
            name == "pi" || eval::time_word(name).is_some() || time::weekday_word(name).is_some()
        }
        Expr::Neg(inner) => is_mathy(inner),
        Expr::Bin(..)
        | Expr::Percent(_)
        | Expr::Factorial(_)
        | Expr::Juxtaposed(_)
        | Expr::Of(..)
        | Expr::Call(..)
        | Expr::CallN(..)
        | Expr::Nearest(..)
        | Expr::Convert(..)
        | Expr::Phrase(..) => true,
    }
}

/// A date or a phone number, not a subtraction or a division (Ruling 6d): only these shapes,
/// with no spaces, give no answer:
/// - a phone number `^\d{3}-\d{4}$` (`555-1234`) or `^\d{3}-\d{3}-\d{4}$` (`555-123-4567`);
/// - a month `^\d{4}-\d{2}$` (`2026-11`);
/// - a date `^\d{4}[-/]\d{1,2}[-/]\d{1,2}$` (`2026-11-19`, `2026/1/5`);
/// - a date `^\d{1,2}/\d{1,2}/\d{4}$` (`11/19/2026`).
///
/// `1000-5`, `1500-300`, `100-200`, `5/1000`, `3/4` and `12/25` are still math.
fn looks_like_date(q: &str) -> bool {
    let digits = |g: &str, min: usize, max: usize| {
        (min..=max).contains(&g.len()) && g.bytes().all(|b| b.is_ascii_digit())
    };
    let dashes: Vec<&str> = q.split('-').collect();
    let slashes: Vec<&str> = q.split('/').collect();
    let groups: Vec<&str> = q.split(['-', '/']).collect();
    let phone = match dashes[..] {
        [a, b] => digits(a, 3, 3) && digits(b, 4, 4),
        [a, b, c] => digits(a, 3, 3) && digits(b, 3, 3) && digits(c, 4, 4),
        _ => false,
    };
    let month = matches!(dashes[..], [y, m] if digits(y, 4, 4) && digits(m, 2, 2));
    let year_first = matches!(groups[..], [y, m, d]
        if digits(y, 4, 4) && digits(m, 1, 2) && digits(d, 1, 2));
    let year_last = matches!(slashes[..], [m, d, y]
        if digits(m, 1, 2) && digits(d, 1, 2) && digits(y, 4, 4));
    phone || month || year_first || year_last
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;
    use std::time::Instant;

    /// Renders one line's result the way a test table reads it.
    fn show(r: &LineResult) -> String {
        match r {
            LineResult::Empty => "empty".into(),
            LineResult::Value(v) => format(v),
            LineResult::Assign(n, v) => format!("{n} = {}", format(v)),
            LineResult::Error(e) => format!("error: {e}"),
        }
    }

    /// Both tables fetched a minute before [`ctx`]'s `now`.
    fn rates() -> &'static Rates {
        static RATES: OnceLock<Rates> = OnceLock::new();
        RATES.get_or_init(|| {
            let table = |pairs: &[(&'static str, f64)]| Table {
                fetched: 1_795_099_320 - 60,
                values: pairs.iter().copied().collect(),
            };
            Rates {
                fiat: Some(table(&[
                    ("USD", 1.0),
                    ("EUR", 0.92),
                    ("RUB", 93.125),
                    ("GBP", 0.79),
                    ("JPY", 150.0),
                ])),
                crypto: Some(table(&[("BTC", 67000.0), ("ETH", 3500.0)])),
            }
        })
    }

    /// 2026-11-19T14:42:00Z, in Moscow, with exchange rates.
    fn ctx() -> Context<'static> {
        Context::new(
            1_795_099_320,
            zones::find("Europe/Moscow").unwrap(),
            rates(),
        )
    }

    /// [`ctx`] without any rates.
    fn bare() -> Context<'static> {
        static NONE: OnceLock<Rates> = OnceLock::new();
        Context::new(
            1_795_099_320,
            zones::find("Europe/Moscow").unwrap(),
            NONE.get_or_init(Rates::default),
        )
    }

    /// Evaluates `text` as a sheet and renders every line.
    fn run(text: &str) -> Vec<String> {
        Sheet::eval(text, &ctx()).iter().map(show).collect()
    }

    /// [`run`] at the same instant in another zone.
    fn run_in(zone: &str, text: &str) -> Vec<String> {
        run_at(1_795_099_320, zone, text)
    }

    /// [`run`] at another instant and zone.
    fn run_at(now: i64, zone: &str, text: &str) -> Vec<String> {
        let ctx = Context::new(now, zones::find(zone).unwrap(), rates());
        Sheet::eval(text, &ctx).iter().map(show).collect()
    }

    #[test]
    fn screen_units() {
        table(&[
            ("2rem in px", "32 px"),
            ("32px in rem", "2 rem"),
            ("1.5 em in px", "24 px"),
            ("2 in in px at 72 ppi", "144 px"),
            ("144 px in in at 72 dpi", "2 in"),
            (
                "2 in in px",
                "error: px needs a resolution: add 'at 96 ppi'",
            ),
        ]);
        let ctx = ctx().with_rem(10.0);
        let shown = |line: &str| Sheet::eval(line, &ctx).iter().map(show).collect::<Vec<_>>();
        assert_eq!(shown("2rem in px"), ["20 px"]);
        assert_eq!(shown("1 rem + 10 px"), ["2 rem"]);
    }

    #[test]
    fn dates_in_another_zone_stay_dates() {
        table(&[
            // Today, tomorrow and yesterday are those of the target zone.
            ("today in Tokyo", "Thu, 19 Nov 2026"),
            ("tomorrow in New York", "Fri, 20 Nov 2026"),
            ("yesterday in Tokyo", "Wed, 18 Nov 2026"),
            // A date keeps its civil date.
            ("31 dec in Tokyo", "Thu, 31 Dec 2026"),
            ("31 dec in New York", "Thu, 31 Dec 2026"),
            ("31 dec in Tokyo to unix", "1798642800"),
        ]);
        assert_eq!(
            run("x = today\nx in Tokyo"),
            ["x = Thu, 19 Nov 2026", "Thu, 19 Nov 2026"]
        );
        // 23:00 in Moscow is already tomorrow in Tokyo.
        let late = 1_795_118_400;
        assert_eq!(
            run_at(late, "Europe/Moscow", "today\ntoday in Tokyo"),
            ["Thu, 19 Nov 2026", "Fri, 20 Nov 2026"]
        );
        assert_eq!(
            run_at(late, "Europe/Moscow", "now in Tokyo"),
            ["Fri, 20 Nov 2026, 05:00 JST"]
        );
    }

    /// Evaluates a single line.
    fn one(line: &str) -> String {
        run(line).remove(0)
    }

    /// The value of every line of `text` as Copy Raw Result copies it, or its error.
    fn run_raw(text: &str) -> Vec<String> {
        Sheet::eval(text, &ctx())
            .iter()
            .map(|r| match r {
                LineResult::Value(v) | LineResult::Assign(_, v) => raw(v),
                r => show(r),
            })
            .collect()
    }

    /// [`one`], unrounded.
    fn one_raw(line: &str) -> String {
        run_raw(line).remove(0)
    }

    fn table(cases: &[(&str, &str)]) {
        for (input, want) in cases {
            assert_eq!(one(input), *want, "input: {input:?}");
        }
    }

    #[test]
    fn distances() {
        let km = |q: &str| one_raw(q).trim_end_matches(" km").parse::<f64>().unwrap();
        assert!((870.0..885.0).contains(&km("distance from Paris to Berlin")));
        assert!((870.0..885.0).contains(&km("distance between Paris and Berlin")));
        assert!((630.0..640.0).contains(&km("distance from Москва to Санкт-Петербург")));
        assert!((5560.0..5590.0).contains(&km("distance from New York to London")));
        assert!(one("distance from Paris to Berlin in mi").ends_with(" mi"));
        // `as` and `to` convert as `in` does.
        let paris_berlin_mi = one("distance from Paris to Berlin in mi");
        for q in [
            "distance from Paris to Berlin as mi",
            "distance from Paris to Berlin to mi",
            "distance between Paris and Berlin to mi",
        ] {
            assert_eq!(one(q), paris_berlin_mi, "{q}");
        }
        assert_eq!(
            eval_query("distance from Paris to Berlin to mi", &ctx()).map(|v| format(&v)),
            Some(paris_berlin_mi)
        );
        let nearest = one("distance from Paris to Berlin to nearest 10");
        assert!(nearest.ends_with("0 km"), "{nearest}");
        table(&[
            (
                "distance from Paris to Nowhereville",
                "error: unknown city 'Nowhereville'",
            ),
            (
                "distance from Paris to Nowhereville to mi",
                "error: unknown city 'Nowhereville'",
            ),
            (
                "distance from Paris to Nowhereville as mi",
                "error: unknown city 'Nowhereville'",
            ),
        ]);
        assert_eq!(run("distance = 5\ndistance * 2"), ["distance = 5", "10"]);
    }

    #[test]
    fn travel_queries() {
        let route = |q: &str| match eval_query(q, &ctx()) {
            Some(Value::Route(route)) => Some(route),
            _ => None,
        };
        for q in [
            "time from Paris to Berlin by car",
            "time from Paris to Berlin by bike",
            "time from Paris to Berlin on foot",
            "driving time between Paris and Berlin",
            "walking time from Paris to Berlin",
            "cycling time between Paris and Berlin",
            "time to Berlin by car",
            // The head words in any case, as `Time to Berlin` is read.
            "Time to Berlin by car",
            "Driving Time from Paris to Berlin",
            // The mode and the other words of the phrase too.
            "TIME FROM PARIS TO BERLIN BY CAR",
            "time from Paris to Berlin By Bicycle",
            "Time To Berlin On Foot",
            "WALKING TIME BETWEEN PARIS AND BERLIN",
            "time from Paris to Berlin Walking",
        ] {
            assert!(route(q).is_some(), "{q}");
        }
        assert_eq!(
            route("TIME FROM PARIS TO BERLIN BY CAR"),
            route("time from Paris to Berlin by car")
        );
        assert!(route("time to Berlin").is_none());
        assert!(route("Time to Berlin").is_none());
        assert_eq!(
            one("time from Paris to Berlin by car"),
            "error: travel time works in search only"
        );
        // The mode, from the suffix or the prefix; `time to …` and a prefix with `to` start
        // at the user's location.
        let mode = |q: &str| route(q).map(|r| (r.mode, r.from.is_some()));
        assert_eq!(
            mode("time from Paris to Berlin by car"),
            Some((Mode::Car, true))
        );
        assert_eq!(
            mode("time from Paris to Berlin by bicycle"),
            Some((Mode::Bike, true))
        );
        assert_eq!(
            mode("time from Paris to Berlin walking"),
            Some((Mode::Foot, true))
        );
        assert_eq!(
            mode("walking time between Paris and Berlin"),
            Some((Mode::Foot, true))
        );
        assert_eq!(mode("time to New York on foot"), Some((Mode::Foot, false)));
        assert_eq!(mode("driving time to Berlin"), Some((Mode::Car, false)));
        // Paris is (lat, lon) ≈ (48.9, 2.3), Berlin ≈ (52.5, 13.4).
        let paris_berlin = route("time from Paris to Berlin by car").unwrap();
        let (from, to) = (paris_berlin.from.unwrap(), paris_berlin.to);
        assert!(
            (48.0..49.5).contains(&from.0) && (2.0..2.7).contains(&from.1),
            "{from:?}"
        );
        assert!(
            (52.0..53.0).contains(&to.0) && (13.0..14.0).contains(&to.1),
            "{to:?}"
        );
        // What worked before keeps its answer.
        table(&[
            ("time to Berlin", "Thu, 19 Nov 2026, 15:42 CET"),
            ("from 1700000000 to 1700003600", "1 h"),
            (
                "time from Paris to Nowhereville by car",
                "error: unknown city 'Nowhereville'",
            ),
            (
                "time to Nowhereville by car",
                "error: unknown city 'Nowhereville'",
            ),
            (
                "driving time to Berlin",
                "error: travel time works in search only",
            ),
        ]);
        // The words are soft.
        for word in ["driving", "walking", "cycling", "time"] {
            assert_eq!(
                run(&format!("{word} = 3\n{word} * 2")),
                [format!("{word} = 3"), "6".into()],
                "{word}"
            );
        }
        // A route is not a number.
        assert!(one("time from Paris to Berlin by car + 1").starts_with("error: "));
        assert!(eval_query("time from Paris to Berlin by car * 2", &ctx()).is_none());
    }

    #[test]
    fn more_functions() {
        table(&[
            ("cbrt(27)", "3"),
            ("cbrt(-8)", "-2"),
            ("cube root of 27", "3"),
            ("log2(8)", "3"),
            ("exp(0)", "1"),
            ("asin(1)", "1.570796327 rad"),
            ("asin(1) in deg", "90 deg"),
            ("acos(1)", "0 rad"),
            ("atan(1) in deg", "45 deg"),
            ("sinh(0)", "0"),
            ("cosh(0)", "1"),
            ("cot(pi/4)", "1"),
            ("sec(0)", "1"),
            ("csc(pi/2)", "1"),
            ("5 sec", "5 s"),
            ("asin(2)", "error: not a number"),
            ("min(3, 5)", "3"),
            ("max(3, 5, 4)", "5"),
            ("sum(1, 2, 3)", "6"),
            ("avg(1, 2, 3)", "2"),
            ("average(2, 4)", "3"),
            ("mean(2, 4)", "3"),
            ("gcd(48, 18)", "6"),
            ("lcm(4, 6)", "12"),
            ("max(150 min, 200 min)", "200 min"),
            ("min(1 km, 500 m)", "500 m"),
            ("sum(1 km, 1 kg)", "error: cannot add km and kg"),
            ("gcd(1.5, 3)", "error: gcd needs whole numbers"),
            ("min()", "error: min needs at least one value"),
            ("5 min", "5 min"),
            ("max(1,000,2)", "2"),
            ("max(50 C, 100 F)", "50 °C"),
            ("min(50 C, 100 F)", "100 °F"),
            ("round(123.456, -1)", "120"),
            ("round(23.456, 1)", "23.5"),
            ("round(2.5)", "3"),
            ("3.14159 to nearest hundredth", "3.14"),
            ("3.3 to nearest quarter", "3.25"),
            ("17 to nearest 5", "15"),
            ("1234 to nearest hundred", "1200"),
            ("1234 to nearest hundreds", "1200"),
            ("2.6 to nearest whole", "3"),
            ("0.123 to nearest tenth", "0.1"),
            ("7 to nearest half", "7"),
        ]);
    }

    #[test]
    fn new_function_names_are_soft() {
        assert_eq!(
            run("sum = 3\nsum + 1\nexp = 2\nexp * 3\nmax = 10\nmax(1, 2) + max\n2 sum\nsum(1, 2)"),
            ["sum = 3", "4", "exp = 2", "6", "max = 10", "12", "6", "3"]
        );
        // A variable before `-` keeps its reading.
        assert_eq!(run("exp = 2\nexp - 1"), ["exp = 2", "1"]);
    }

    #[test]
    fn new_function_names_take_a_bare_number() {
        table(&[
            ("cbrt 27", "3"),
            ("log2 8", "3"),
            ("exp 0", "1"),
            ("asin 1 in deg", "90 deg"),
            ("sinh 0", "0"),
            // After an old name the number before `in` is still inches.
            ("abs 12 in cm", "30.48 cm"),
            ("floor 12.5 in cm", "30.48 cm"),
            ("sqrt 16 in hex", "0x4"),
        ]);
    }

    #[test]
    fn percentage_phrases() {
        table(&[
            ("20% off 80", "64"),
            ("10% on 200", "220"),
            ("15% tip on $80", "92.00 USD"),
            ("750 m as % of 3 km", "25%"),
            ("50 as % of 200", "25%"),
            ("50 is what % of 200", "25%"),
            ("1/8 is what %", "12.5%"),
            ("20 is 10% of what", "200"),
            ("20% vat in 120", "20"),
            ("15% decrease from 813", "691.05"),
            ("15% increase from 813", "934.95"),
            ("25% off $60 split 3", "15.00 USD"),
            ("100 split 4", "25"),
            (
                "$1000 at 5% for 10 years compounded annually",
                "1 628.89 USD",
            ),
            (
                "$1000 at 5% for 10 years compounded monthly",
                "1 647.01 USD",
            ),
            ("0.35 as %", "35%"),
            ("15%", "0.15"),
            ("10% + 5%", "0.15"),
            ("255 as hex", "0xff"),
            ("#f80 as hsl", "hsl(32, 100%, 50%)"),
            ("50 as % of 0", "error: division by zero"),
            ("5 km as % of 3 kg", "error: cannot divide km by kg"),
        ]);
        assert_eq!(run("50 as % of 200\nprev of 80"), ["25%", "20"]);
        assert_eq!(run("split = 3\nsplit * 2"), ["split = 3", "6"]);
    }

    #[test]
    fn percentage_phrase_words_are_soft() {
        assert_eq!(
            run(
                "on = 2\noff = 3\ntip = 4\nvat = 5\nis = 6\nat = 7\non + off + tip + vat + is + at"
            ),
            [
                "on = 2", "off = 3", "tip = 4", "vat = 5", "is = 6", "at = 7", "27"
            ]
        );
        assert_eq!(run("off = 3\n2 off"), ["off = 3", "6"]);
        assert_eq!(run("split = 3 m\n2 split in cm"), ["split = 3 m", "600 cm"]);
        assert_eq!(run("at = 2\n3 at"), ["at = 2", "6"]);
        // A variable holding a percentage starts a phrase, as `15%` does.
        assert_eq!(
            run("discount = 20%\ndiscount off 80\nn = 4\n100 split n"),
            ["discount = 0.2", "64", "n = 4", "25"]
        );
        assert_eq!(run("x = 0.35 as %\n80 + x"), ["x = 35%", "108"]);
        // `x` is an operand like any variable.
        assert_eq!(run("x = 4\n100 split x"), ["x = 4", "25"]);
        assert_eq!(run("x = 80\n20% off x"), ["x = 80", "64"]);
        assert_eq!(run("x = 80\n15% tip on x"), ["x = 80", "92"]);
    }

    #[test]
    fn percentage_phrase_details() {
        table(&[
            ("0.35 to %", "35%"),
            ("0.35 in %", "35%"),
            ("(50 as % of 200) of 80", "20"),
            ("100 + 20% off 80", "164"),
            ("20 off 80", "error: unexpected '80'"),
            ("5 km is what %", "error: a percentage needs a plain number"),
            ("20 is 0% of what", "error: division by zero"),
            ("100 split 0", "error: division by zero"),
            (
                "100 split 2 km",
                "error: split needs a plain number of parts",
            ),
            ("10 km split 4", "2.5 km"),
            ("50 km is what % of 200 km", "25%"),
            (
                "$1000 at 5 for 10 years compounded annually",
                "error: 'at' needs a percentage",
            ),
            (
                "$1000 at 5% for 10 km compounded annually",
                "error: 'for' needs a duration",
            ),
            (
                "$1000 at 5% for 120 months compounded monthly",
                "1 647.01 USD",
            ),
            (
                "$1000 at 5% for 10 years compounded quarterly",
                "1 643.62 USD",
            ),
            ("$1000 at 5% for 10 years compounded weekly", "1 648.33 USD"),
            ("$1000 at 5% for 10 years compounded daily", "1 648.66 USD"),
            (
                "$1000 at 5% for 10 years compounded hourly",
                "error: expected 'annually', 'quarterly', 'monthly', 'weekly' or 'daily'",
            ),
            ("1000 at 5% for 10 compounded annually", "1628.894627"),
            ("20% off 1 dec", "error: 'off' needs numbers"),
            ("0.35 as % as sci", "3.5e-1"),
            ("2 km as %", "error: a percentage needs a plain number"),
            (
                "1500000 m as sci",
                "error: scientific notation needs a plain number",
            ),
            (
                "tomorrow as fraction",
                "error: a fraction needs a plain number",
            ),
        ]);
    }

    #[test]
    fn output_forms() {
        table(&[
            ("1.75 as fraction", "1 3/4"),
            ("1.75 as mixed", "1 3/4"),
            ("1.75 as improper", "7/4"),
            ("7/4 as mixed", "1 3/4"),
            ("0.5 as fraction", "1/2"),
            ("2 as fraction", "2"),
            ("-1.75 as fraction", "-1 3/4"),
            ("1/3 as fraction", "1/3"),
            ("pi as fraction", "error: no simple fraction"),
            ("5 km as fraction", "error: a fraction needs a plain number"),
            ("1500000 as sci", "1.5e6"),
            ("1500000 in scientific", "1.5e6"),
            ("0.00012 as sci", "1.2e-4"),
            ("1.75 as fraction + 1", "2.75"),
        ]);
    }

    #[test]
    fn arithmetic_and_precedence() {
        table(&[
            ("1 + 2", "3"),
            ("2 + 3 * 4", "14"),
            ("(2 + 3) * 4", "20"),
            ("10 / 4", "2.5"),
            ("10 - 2 - 3", "5"),
            ("100 / 10 / 5", "2"),
            ("-3 + 5", "2"),
            ("-2 ^ 2", "-4"),
            ("2 * -3", "-6"),
            ("2 ^ -1", "0.5"),
            ("7 mod 3", "1"),
            ("-7 mod 3", "-1"),
            ("2 + 7 mod 4 * 2", "8"),
            ("1_000 + 1", "1001"),
            ("1e3", "1000"),
            ("2.5e-1 * 4", "1"),
            (".5 + .5", "1"),
            ("0.1 + 0.2", "0.3"),
            ("pi", "3.141592654"),
            ("e", "2.718281828"),
            ("sqrt(16) + abs(-2)", "6"),
            ("round(2.5)", "3"),
            ("floor(-1.5)", "-2"),
            ("ceil(1.2)", "2"),
            ("ln(e)", "1"),
            ("log(1000)", "3"),
            ("sin(0) + cos(0)", "1"),
            ("tan(0)", "0"),
            ("sqrt(2) * sqrt(2)", "2"),
        ]);
    }

    #[test]
    fn power_is_right_associative() {
        table(&[
            ("2 ^ 3 ^ 2", "512"),
            ("(2 ^ 3) ^ 2", "64"),
            ("2 ^ 2 ^ 3", "256"),
            ("2 * 3 ^ 2", "18"),
        ]);
    }

    #[test]
    fn variables_and_prev() {
        assert_eq!(run("x = 5\nx * 2"), ["x = 5", "10"]);
        assert_eq!(run("a = 2\nb = a + 3\na * b"), ["a = 2", "b = 5", "10"]);
        assert_eq!(run("x = 1\nx = x + 1\nx"), ["x = 1", "x = 2", "2"]);
        assert_eq!(run("3 * 4\nprev + 1\nans * 2"), ["12", "13", "26"]);
        // Empty lines, comments and errors do not change `prev`.
        assert_eq!(
            run("2 + 2\n\n# note\n1 / 0\nprev"),
            ["4", "empty", "empty", "error: division by zero", "4"]
        );
        // An assignment is a result, so `prev` sees it.
        assert_eq!(run("x = 7\nprev * 2"), ["x = 7", "14"]);
        // A variable keeps its unit.
        assert_eq!(run("d = 5 km\nd + 500 m"), ["d = 5 km", "5.5 km"]);
        table(&[
            ("prev", "error: no previous result"),
            ("nope + 1", "error: unknown name 'nope'"),
            (
                "km = 5",
                "error: 'km' is a unit name and cannot be a variable",
            ),
            (
                "sqrt = 5",
                "error: 'sqrt' is a function name and cannot be a variable",
            ),
            ("pi = 3", "error: 'pi' is reserved and cannot be a variable"),
            (
                "prev = 3",
                "error: 'prev' is reserved and cannot be a variable",
            ),
            ("x =", "error: expected a value at the end of the line"),
        ]);
    }

    #[test]
    fn percentages() {
        table(&[
            ("15% of 80", "12"),
            ("80 + 15%", "92"),
            ("80 - 15%", "68"),
            ("15%", "0.15"),
            ("200 * 10%", "20"),
            ("50 + 10% + 10%", "60.5"),
            ("15% + 5%", "0.2"),
            ("80 + -10%", "72"),
            ("80 - -10%", "88"),
            ("80 - 10%", "72"),
            ("-10% + 5%", "-0.05"),
            ("-10% of 50", "-5"),
            ("10% of 5 km", "0.5 km"),
            ("80 km + 25%", "100 km"),
            ("5 km%", "error: a percentage needs a plain number"),
            ("5% of", "error: expected a value at the end of the line"),
            ("5 of 3", "error: 'of' needs a percentage on its left"),
        ]);
    }

    #[test]
    fn unit_conversion_and_arithmetic() {
        table(&[
            ("1 mi in km", "1.609344 km"),
            ("3 ft + 20 cm", "3.656167979 ft"),
            ("5 km in mi", "3.106855961 mi"),
            ("5 km to mi", "3.106855961 mi"),
            ("5 km", "5 km"),
            ("1 km in m", "1000 m"),
            ("2 h in min", "120 min"),
            ("1 week in day", "7 days"),
            ("500 g to kg", "0.5 kg"),
            ("1 lb in oz", "16 oz"),
            ("12 in in cm", "30.48 cm"),
            ("12 in cm", "30.48 cm"),
            ("12 in", "12 in"),
            ("2 * 5 km", "10 km"),
            ("5 km * 2", "10 km"),
            ("10 km / 4", "2.5 km"),
            ("10 km / 500 m", "20"),
            ("5 km - 500 m", "4.5 km"),
            ("-5 km", "-5 km"),
            ("abs(-5 km)", "5 km"),
            ("5 km + 2 mi in m", "8218.688 m"),
            ("5 km in mi in km", "5 km"),
        ]);
        assert_eq!(run("x = 3 km\nx in m"), ["x = 3 km", "3000 m"]);
        assert_eq!(run("3 km\nprev in m"), ["3 km", "3000 m"]);
    }

    #[test]
    fn more_units() {
        table(&[
            ("1 ha in m2", "10000 m2"),
            ("1 acre in m2", "4046.856422 m2"),
            ("1 mi2 in km2", "2.58998811 km2"),
            ("1 m² in cm2", "10000 cm2"),
            ("1 gal in l", "3.785411784 l"),
            ("1 cup in ml", "236.5882365 ml"),
            ("3 tsp in tbsp", "1 tbsp"),
            ("2 pt in qt", "1 qt"),
            ("1 m3 in l", "1000 l"),
            ("8 floz in cup", "1 cup"),
            ("100 km/h in mph", "62.13711922 mph"),
            ("10 m/s in km/h", "36 km/h"),
            ("1 kn in km/h", "1.852 km/h"),
            ("10 km / h", "10 km/h"),
            ("10 km / 500 m", "20"),
            ("1 GB in MB", "1000 MB"),
            ("1 GiB in MiB", "1024 MiB"),
            ("1 GB in GiB", "0.9313225746 GiB"),
            ("1 B in bit", "8 bit"),
            ("1 TiB in GiB", "1024 GiB"),
            ("180 deg in rad", "3.141592654 rad"),
            ("1 rad in deg", "57.29577951 deg"),
            ("sin(90 deg)", "1"),
            ("cos(180°)", "-1"),
            ("sin(5 km)", "error: sin needs a plain number"),
            ("1 year in day", "365.2425 days"),
            ("1 month in day", "30.436875 days"),
            ("1 week in day", "7 days"),
            ("1 day in h", "24 h"),
            ("1 week in days", "7 days"),
            ("5 km in GB", "error: cannot convert km to GB"),
        ]);
    }

    #[test]
    fn units_of_one_dimension_make_another() {
        table(&[
            ("10 km / 2 h", "5 km/h"),
            ("100 m / 10 s", "10 m/s"),
            ("1 mi / 1 h", "1 mph"),
            ("1 km / 1 min", "16.66666667 m/s"),
            ("90 km/h * 2 h", "180 km"),
            ("2 h * 90 km/h", "180 km"),
            ("10 m/s * 1 min", "600 m"),
            ("60 mph * 30 min in km", "48.28032 km"),
            ("100 km / 50 km/h", "2 h"),
            ("100 m / 10 m/s", "10 s"),
            ("2 m * 3 m", "6 m2"),
            ("1 km * 1 km", "1 km2"),
            ("1 cm * 1 m", "0.01 m2"),
            ("2 m2 * 3 m", "6 m3"),
            ("1 cm2 * 1 cm", "1 ml"),
            ("2 m * 3 m * 4 m in l", "24000 l"),
            ("6 m2 / 2 m", "3 m"),
            // A litre over a square metre is a millimetre (of rain).
            ("1000 l / 2 m2", "500 mm"),
            ("1000 l / 10 m", "0.1 m2"),
            ("10 km / 2 h / 0", "error: division by zero"),
            ("5 km * 3 kg", "error: cannot multiply km and kg"),
            ("2 m2 * 3 m2", "error: cannot multiply m2 and m2"),
            ("2 h * 3 h", "error: cannot multiply h and h"),
            ("1 GB / 1 s", "1 GB/s"),
            ("20 C * 2 m", "error: cannot multiply °C and m"),
            ("10 km/h / 2 h", "error: cannot divide km/h by h"),
            ("100 usd / 2 h", "error: cannot divide USD by h"),
            ("5 / 2 h", "error: cannot divide a number by h"),
        ]);
    }

    #[test]
    fn temperature_is_affine() {
        table(&[
            ("0 C in F", "32 °F"),
            ("100 °C to °F", "212 °F"),
            ("100 F to C", "37.77777778 °C"),
            ("-40 C in F", "-40 °F"),
            ("300 kelvin in C", "26.85 °C"),
            ("0 kelvin in F", "-459.67 °F"),
            ("20 C + 5 C", "25 °C"),
            ("20 C + 9 F", "25 °C"),
            ("20 C - 5 kelvin", "15 °C"),
            ("100 f to c", "37.77777778 °C"),
            ("20 celsius in fahrenheit", "68 °F"),
            ("5 C in km", "error: cannot convert °C to km"),
            // `K` is a thousand: the error says how to write the unit, shown `K`.
            (
                "20 C in K",
                "error: unknown unit 'K' (K is a thousand; write kelvin)",
            ),
            ("20 C in kelvin", "293.15 K"),
        ]);
    }

    #[test]
    fn syntax_conveniences() {
        table(&[
            ("10k", "10000"),
            ("10K", "10000"),
            ("2.5k", "2500"),
            ("5M", "5000000"),
            ("5 million", "5000000"),
            ("2bn", "2000000000"),
            ("2 billion", "2000000000"),
            ("1T", "1000000000000"),
            ("1 trillion", "1000000000000"),
            ("3 thousand", "3000"),
            ("10k * 2", "20000"),
            ("2B", "2 B"),
            ("5m", "5 m"),
            ("3 x 4", "12"),
            ("3x4", "12"),
            ("3 x 4 m", "12 m"),
            ("3 × 4", "12"),
            ("6 ÷ 2", "3"),
            ("1,000 + 1", "1001"),
            ("1,234,567.5", "1234567.5"),
            ("1,00", "error: unexpected ','"),
            ("2(3+4)", "14"),
            ("(1+2)(3+4)", "21"),
            ("2pi", "6.283185307"),
            ("5!", "120"),
            ("0!", "1"),
            ("2^3!", "64"),
            (
                "171!",
                "error: factorial needs a whole number from 0 to 170",
            ),
            (
                "2.5!",
                "error: factorial needs a whole number from 0 to 170",
            ),
            ("sqrt 16", "4"),
            ("sqrt 16 * 2", "8"),
            ("sqrt 2^2", "2"),
            ("square root of 625", "25"),
            ("cube root of 27", "3"),
            ("2 power 10", "1024"),
            ("2 to the power of 10", "1024"),
            ("300 kelvin in C", "26.85 °C"),
        ]);
        assert_eq!(run("x = 5\nx * 2\n3 x 4\n2x"), ["x = 5", "10", "12", "10"]);
        assert_eq!(run("k = 2\nk * 3"), ["k = 2", "6"]);
        // The edges of each rule.
        table(&[
            // Inside parentheses a comma still separates arguments.
            ("rgb(1,000,0)", "#010000"),
            ("3x4.5", "13.5"),
            ("cube root of -27", "-3"),
            (
                "5 km!",
                "error: factorial needs a whole number from 0 to 170",
            ),
            // A function that is also a colour takes a number after it.
            ("tan 0", "0"),
            ("tan in hex", "#d2b48c"),
            ("1e308T", "error: too large"),
        ]);
        assert_eq!(run("x = 3\n2x^2\n2x!"), ["x = 3", "18", "12"]);
        // Every new node counts towards the depth limit.
        for deep in [
            format!("5{}", "!".repeat(100)),
            "(1)".repeat(200),
            format!("{}4", "sqrt ".repeat(100)),
        ] {
            assert_eq!(one(&deep), "error: too deeply nested");
        }
    }

    #[test]
    fn aliases_and_plurals() {
        table(&[
            ("5 kilometers in miles", "3.106855961 mi"),
            ("2 hours in minutes", "120 min"),
            ("3 feet in inches", "36 in"),
            ("1 kilogram in pounds", "2.204622622 lb"),
            ("90 seconds in min", "1.5 min"),
            ("2 litres in ml", "2000 ml"),
            ("1 gigabyte in megabytes", "1000 MB"),
            ("1 kph in m/s", "0.2777777778 m/s"),
            ("100 km/h", "100 km/h"),
            ("10 km / 500 m", "20"),
            ("1 day", "1 day"),
            ("2 day", "2 days"),
            ("0.5 week", "0.5 weeks"),
        ]);
    }

    #[test]
    fn number_bases() {
        table(&[
            ("0xff", "255"),
            ("0b1010 + 1", "11"),
            ("0o17", "15"),
            ("255 in hex", "0xff"),
            ("255 in bin", "0b11111111"),
            ("255 in oct", "0o377"),
            ("0xff in decimal", "255"),
            ("-255 in hex", "-0xff"),
            ("12 in hex", "0xc"),
            ("0xff in hex + 1", "256"),
            ("12 in", "12 in"),
            ("12 in cm", "30.48 cm"),
            ("2.5 in hex", "error: hex needs a whole number"),
            ("5 km in hex", "error: hex needs a plain number"),
            ("2 ^ 60 in hex", "error: too large for hex"),
            ("0x", "error: unexpected 'x'"),
        ]);
    }

    #[test]
    fn new_unit_names_stay_free_for_variables() {
        assert_eq!(
            run("hours = 40\nrate = 50\nhours * rate"),
            ["hours = 40", "rate = 50", "2000"]
        );
        assert_eq!(run("year = 2026\nyear + 1"), ["year = 2026", "2027"]);
        assert_eq!(run("c = 3\nc * 2\n10 c in f"), ["c = 3", "6", "50 °F"]);
        table(&[
            ("hours", "error: 'hours' is a unit; put a number before it"),
            (
                "day = 5",
                "error: 'day' is a unit name and cannot be a variable",
            ),
        ]);
    }

    #[test]
    fn dimension_mismatch_is_an_error() {
        table(&[
            ("5 km + 3 kg", "error: cannot add km and kg"),
            ("5 km - 3 kg", "error: cannot subtract km and kg"),
            ("5 km + 3", "error: cannot add km and a number"),
            ("3 + 5 km", "error: cannot add a number and km"),
            ("5 km in kg", "error: cannot convert km to kg"),
            ("5 in 3 kg", "error: unexpected '3'"),
            ("5 in 7", "error: unexpected '7'"),
            ("5 to km", "error: cannot convert a plain number to km"),
            ("5 km * 3 kg", "error: cannot multiply km and kg"),
            ("5 km / 3 kg", "error: cannot divide km by kg"),
            ("5 / 3 kg", "error: cannot divide a number by kg"),
            ("5 km ^ 2", "error: cannot raise a unit value to a power"),
            ("2 ^ 5 km", "error: cannot raise to a unit value"),
            ("sqrt(4 km)", "error: sqrt needs a plain number"),
            ("5 km mod 2", "error: mod needs plain numbers"),
            ("5 apples", "error: unexpected 'apples'"),
            ("km", "error: 'km' is a unit; put a number before it"),
            ("5 km in", "error: expected a unit after 'in'"),
            ("5 km in 3", "error: expected a unit after 'in'"),
            ("5 km in banana", "error: unknown unit 'banana'"),
        ]);
    }

    #[test]
    fn comments_and_empty_lines() {
        assert_eq!(run(""), ["empty"]);
        assert_eq!(run("   "), ["empty"]);
        assert_eq!(run("# just a note"), ["empty"]);
        assert_eq!(run("  # indented note"), ["empty"]);
        assert_eq!(run("1 + 1 # two"), ["2"]);
        assert_eq!(run("1\n\n2"), ["1", "empty", "2"]);
        // One result per line, including the empty last line after a final newline.
        assert_eq!(run("1\n"), ["1", "empty"]);
        assert_eq!(run("1\r\n2\r\n"), ["1", "2", "empty"]);
        assert_eq!(run("x = 4 # four\nx"), ["x = 4", "4"]);
    }

    #[test]
    fn syntax_errors_are_messages_not_panics() {
        table(&[
            ("1 +", "error: expected a value at the end of the line"),
            ("(1 + 2", "error: expected ')'"),
            ("1 + 2)", "error: unexpected ')'"),
            ("1 2", "error: unexpected '2'"),
            // `2pi` and `sqrt 4` are values now (`syntax_conveniences`); these stay errors.
            ("2e", "error: unexpected 'e'"),
            ("5 M", "error: unexpected 'M'"),
            ("(1,000)", "error: expected ')'"),
            ("sqrt", "error: expected a value at the end of the line"),
            ("sqrt()", "error: unexpected ')'"),
            ("1.2.3", "error: unexpected '.3'"),
            ("3 @ 4", "error: unexpected character '@'"),
            ("1 = 2", "error: unexpected '='"),
            ("sqrt(-1)", "error: not a number"),
            ("ln(0)", "error: not a number"),
            ("0 ^ -1", "error: division by zero"),
            ("(-8) ^ 0.5", "error: not a number"),
            ("10 mod 0", "error: division by zero"),
        ]);
    }

    #[test]
    fn formatting() {
        table(&[
            ("1 / 3", "0.3333333333"),
            ("2 / 3", "0.6666666667"),
            ("1000000 * 1000000", "1000000000000"),
            ("123456789012345", "123456789012345"),
            ("1e15", "1000000000000000"),
            ("1e16", "1e16"),
            ("1234567890123456", "1.23456789e15"),
            ("123456.789012345", "123456.789"),
            ("12345678901.4", "12345678901"),
            ("98765432109.87", "98765432110"),
            ("12345.6789012345", "12345.6789"),
            ("0.000001", "0.000001"),
            ("0.0000001234", "1.234e-7"),
            ("9.99999999999", "10"),
            ("0 * -1", "0"),
            ("-0.5", "-0.5"),
            ("1e300 * 1e300", "error: too large"),
            ("5 km in mi", "3.106855961 mi"),
        ]);
    }

    #[test]
    fn limits() {
        table(&[
            ("2 ^ 1024", "error: too large"),
            ("10 ^ 308", "1e308"),
            ("10 ^ 309", "error: too large"),
            ("1 / 0", "error: division by zero"),
            ("0 / 0", "error: division by zero"),
            ("5 km / 0", "error: division by zero"),
            ("1e999", "error: too large"),
        ]);
        let nested = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
        assert_eq!(one(&nested(60)), "1");
        assert_eq!(one(&nested(64)), "1");
        assert_eq!(one(&nested(65)), "error: too deeply nested");
        assert_eq!(
            one(&format!("{}1", "-".repeat(100))),
            "error: too deeply nested"
        );
        let long = format!("1{}", "+1".repeat(600));
        assert_eq!(one(&long), "error: line too long");
        // The expression tree is at most 64 deep, whatever its shape.
        assert_eq!(one(&format!("1{}", "+1".repeat(63))), "64");
        assert_eq!(
            one(&format!("1{}", "+1".repeat(64))),
            "error: too deeply nested"
        );
        assert_eq!(
            one(&format!("1{}", "+1".repeat(500))),
            "error: too deeply nested"
        );
        assert_eq!(one(&format!("1{}", "%".repeat(63))), "1e-126");
        assert_eq!(
            one(&format!("1{}", "%".repeat(64))),
            "error: too deeply nested"
        );
        assert_eq!(
            one(&format!("1{}", "%".repeat(1000))),
            "error: too deeply nested"
        );
        assert_eq!(one(&format!("{}1", "-".repeat(63))), "-1");
        assert_eq!(
            one(&format!("{}1", "-".repeat(64))),
            "error: too deeply nested"
        );
        assert_eq!(
            one(&format!("{}1", "-".repeat(1000))),
            "error: too deeply nested"
        );
        assert_eq!(one(&format!("5 km{}", " in m".repeat(62))), "5000 m");
        assert_eq!(
            one(&format!("5 km{}", " in m".repeat(200))),
            "error: too deeply nested"
        );
        assert_eq!(
            one(&format!("1{}", " mod 7".repeat(160))),
            "error: too deeply nested"
        );
        // The limit counts bytes, and a long line does not poison its neighbours.
        assert_eq!(
            run(&format!("{}\n2", "9".repeat(1025))),
            ["error: line too long", "2"]
        );
    }

    #[test]
    fn pathological_inputs_do_not_panic() {
        // A guest wasm stack is small: run on 256 KiB so any recursion past the depth limit
        // overflows here instead of in the plugin. Unoptimised debug frames are several
        // times larger (a depth-64 tree needs 384-512 KiB), so debug gets 1 MiB; unbounded
        // recursion still overflows either.
        let stack = if cfg!(debug_assertions) {
            1024 * 1024
        } else {
            256 * 1024
        };
        std::thread::Builder::new()
            .stack_size(stack)
            .spawn(pathological_inputs)
            .unwrap()
            .join()
            .unwrap();
    }

    /// A `Value` and an `Expr` are on every frame of the recursive parser and evaluator, and
    /// the guest's stack is small (see `pathological_inputs_do_not_panic`): a variant that
    /// grows them grows every frame. Box it rather than raise these.
    #[test]
    fn values_and_expressions_stay_small() {
        assert_eq!(std::mem::size_of::<Value>(), 80);
        assert_eq!(std::mem::size_of::<parser::Expr>(), 80);
    }

    fn pathological_inputs() {
        let inputs = [
            "9^9^9^9".to_string(),
            "(".repeat(10_000),
            ")".repeat(10_000),
            "-".repeat(10_000),
            format!("{}1{}", "(".repeat(10_000), ")".repeat(10_000)),
            "9".repeat(1024),
            "9".repeat(1025),
            "1/0".to_string(),
            "0/0".to_string(),
            "+-*/^%=".to_string(),
            "* / ^ + - mod of in to".to_string(),
            "= = = =".to_string(),
            "% % %".to_string(),
            "1e".to_string(),
            "1e+".to_string(),
            "1e99999999999999999999".to_string(),
            "_".to_string(),
            "1__0".to_string(),
            "\u{0}\u{7f}é日本語🙂".to_string(),
            "9^9^9^9 + 1/0".to_string(),
            "sqrt(sqrt(sqrt(".to_string(),
            format!("1{}", "%".repeat(1000)),
            format!("1{}", "+1".repeat(511)),
            format!("{}1", "-".repeat(1000)),
            format!("5 km{}", " in m".repeat(200)),
            format!("1{}", " mod 7".repeat(170)),
            format!("2{}", "^2".repeat(500)),
            format!("{}1{}", "sqrt(".repeat(63), ")".repeat(63)),
            format!("{}1{}", "2(".repeat(63), ")".repeat(63)),
            format!("{}1{}", "5! * (".repeat(63), ")".repeat(63)),
            format!("{}2{}", "(2)(".repeat(63), ")".repeat(63)),
            format!("0x{}", "f".repeat(1000)),
            "°".repeat(500),
            "x/".repeat(511) + "x",
            "km/".repeat(340) + "h",
            format!("now{}", " in Tokyo".repeat(200)),
            format!("{}31 dec", "days until ".repeat(100)),
            "New York ".repeat(100),
            format!("now{}", " + 1 day".repeat(500)),
            "15:00 ".repeat(200),
            "31 dec ".repeat(100),
            "1 m ".repeat(200),
            "6'".repeat(300),
            "now in gb and mb".to_string(),
            "today in gb and mb and kb".to_string(),
            format!("distance to a{}", " to a".repeat(202)),
            format!("distance from Paris{}", " to mi".repeat(167)),
            format!("distance to Tampa{}", " in mi".repeat(167)),
        ];
        let ctx = ctx();
        for input in &inputs {
            let started = Instant::now();
            let results = Sheet::eval(input, &ctx);
            assert_eq!(results.len(), 1, "input: {:.40?}", input);
            assert!(started.elapsed().as_millis() < 100, "slow: {:.40?}", input);
            // None of these is a valid value: each is an error, an empty line or a number
            // that fits; the point is that they return at all.
            let _ = eval_query(input, &ctx);
        }
        assert_eq!(one("9^9^9^9"), "error: too large");
        assert_eq!(one(&format!("0x{}", "f".repeat(1000))), "error: too large");
        assert_eq!(one("1/0"), "error: division by zero");
        assert_eq!(one("0/0"), "error: division by zero");
        assert_eq!(one("+-*/^%="), "error: unexpected '+'");
        assert_eq!(one(&"9".repeat(1024)), "error: too large");
        // 10 000 bytes is over the line limit; 1000 fits the line and trips the depth limit.
        assert_eq!(one(&"(".repeat(10_000)), "error: line too long");
        assert_eq!(one(&"(".repeat(1000)), "error: too deeply nested");
        assert_eq!(one(&"-(".repeat(500)), "error: too deeply nested");
        assert_eq!(one(&"sqrt(".repeat(200)), "error: too deeply nested");
        assert_eq!(one(&"2^".repeat(500)), "error: too deeply nested");
        // Those two inputs above are over 1 KiB (`line too long`); the same shapes that fit
        // the line trip the depth limit.
        assert_eq!(
            one(&format!("now{}", " in Tokyo".repeat(200))),
            "error: line too long"
        );
        assert_eq!(
            one(&format!("now{}", " in Tokyo".repeat(100))),
            "error: too deeply nested"
        );
        let until = format!("{}31 dec", "days until ".repeat(100));
        assert_eq!(until.len(), 1106);
        assert_eq!(one(&until), "error: line too long");
        assert_eq!(
            one(&format!("{}31 dec", "days until ".repeat(90))),
            "error: too deeply nested"
        );
        assert_eq!(one(&"1 m ".repeat(200)), "error: too deeply nested");
    }

    #[test]
    fn dates_and_durations() {
        table(&[
            ("now", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("time", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("today", "Thu, 19 Nov 2026"),
            ("tomorrow", "Fri, 20 Nov 2026"),
            ("yesterday", "Wed, 18 Nov 2026"),
            ("Now", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("TODAY", "Thu, 19 Nov 2026"),
            ("Now + 1 h", "Thu, 19 Nov 2026, 18:42 MSK"),
            ("now + 2 weeks", "Thu, 3 Dec 2026, 17:42 MSK"),
            ("2 weeks + now", "Thu, 3 Dec 2026, 17:42 MSK"),
            ("today - 3 days", "Mon, 16 Nov 2026"),
            ("today + 1 month", "Sat, 19 Dec 2026"),
            ("today + 1 year", "Fri, 19 Nov 2027"),
            ("today + 1.5 days", "Fri, 20 Nov 2026, 12:00 MSK"),
            ("now + 90 min", "Thu, 19 Nov 2026, 19:12 MSK"),
            ("days until 31 dec", "42 days"),
            ("dec 31 - today", "42 days"),
            ("31 december - today", "42 days"),
            ("days until 5 jan", "47 days"),
            ("weeks until 31 dec", "6 weeks"),
            ("(dec 31 - today) in weeks", "6 weeks"),
            ("now - today", "17.7 h"),
            ("31 dec", "Thu, 31 Dec 2026"),
            ("dec 31 2027", "Fri, 31 Dec 2027"),
            ("now + now", "error: cannot add two dates"),
            ("now * 2", "error: cannot multiply a date"),
            ("today + 3", "error: cannot add a date and a number"),
            ("5 - today", "error: cannot subtract a date from a number"),
            ("31 feb", "error: not a date"),
            ("25:00", "error: not a time"),
            ("13pm", "error: not a time"),
            ("now + 1e300 years", "error: date out of range"),
            ("today in km", "error: cannot convert a date to km"),
        ]);
    }

    #[test]
    fn weekdays_and_relative_dates() {
        table(&[
            ("monday", "Mon, 23 Nov 2026"),
            ("Monday", "Mon, 23 Nov 2026"),
            ("thursday", "Thu, 19 Nov 2026"),
            ("next friday", "Fri, 27 Nov 2026"),
            ("last friday", "Fri, 13 Nov 2026"),
            ("next monday", "Mon, 23 Nov 2026"),
            ("last monday", "Mon, 9 Nov 2026"),
            ("monday in 3 weeks", "Mon, 14 Dec 2026"),
            ("friday in 2 weeks", "Fri, 4 Dec 2026"),
            ("35 days ago", "Thu, 15 Oct 2026"),
            ("2 hours ago", "Thu, 19 Nov 2026, 15:42 MSK"),
            ("in 3 days", "Sun, 22 Nov 2026"),
            ("3 days from now", "Sun, 22 Nov 2026, 17:42 MSK"),
            ("1 week from today", "Thu, 26 Nov 2026"),
            ("2 weeks from monday", "Mon, 7 Dec 2026"),
            ("10pm to 2am", "4 h"),
            ("9am to 5:30pm", "8.5 h"),
            ("from 1700000000 to 1700003600", "1 h"),
            ("time diff Paris", "-2 h"),
            ("diff Tokyo", "6 h"),
            ("2024-03-15T14:30:00Z", "Fri, 15 Mar 2024, 17:30 MSK"),
            ("2024-03-15T14:30+02:00", "Fri, 15 Mar 2024, 15:30 MSK"),
            ("2024-03-15T14:30", "Fri, 15 Mar 2024, 14:30 MSK"),
            ("2026-11-19", "1996"),
            (
                "time in 4 hours in San Francisco",
                "Thu, 19 Nov 2026, 10:42 PST",
            ),
            ("time in Brisbane + 4 hours", "Fri, 20 Nov 2026, 04:42 AEST"),
            ("time to Berlin", "Thu, 19 Nov 2026, 15:42 CET"),
        ]);
        assert_eq!(run("monday = 3\nmonday + 1"), ["monday = 3", "4"]);
        // DST: Europe switches on 28 Mar 2027.
        assert_eq!(
            run_at(1_805_000_000, "Europe/Berlin", "monday in 3 weeks"),
            ["Mon, 5 Apr 2027"]
        );
    }

    #[test]
    fn day_counts_and_weeks() {
        table(&[
            ("days since 1 march", "263 days"),
            ("days since march", "263 days"),
            ("days left in this month", "11 days"),
            ("hours left in today", "6.3 h"),
            ("days left in this year", "42 days"),
            ("workdays left in this month", "7 workdays"),
            ("week 44 2026", "Mon, 26 Oct – Sun, 1 Nov 2026"),
            ("week 47", "Mon, 16 Nov – Sun, 22 Nov 2026"),
            ("week 53 2026", "Mon, 28 Dec 2026 – Sun, 3 Jan 2027"),
            ("week 54 2026", "error: no week 54 in 2026"),
            ("workdays in 2026", "261 workdays"),
            ("workdays in december", "23 workdays"),
            ("workdays until 31 dec", "30 workdays"),
            ("55 h in workdays", "6.875 workdays"),
            ("workhours in 2026", "2088 h"),
        ]);
        // On the last day of a month nothing is left.
        assert_eq!(
            run_at(1_796_036_400, "Europe/Moscow", "days left in this month"),
            ["0 days"]
        );
    }

    #[test]
    fn date_words_are_soft_and_answer_in_search() {
        for (text, want) in [
            ("from = 3\nfrom * 2", ["from = 3", "6"]),
            ("since = 3\nsince * 2", ["since = 3", "6"]),
            ("ago = 3\nago * 2", ["ago = 3", "6"]),
            ("left = 3\nleft * 2", ["left = 3", "6"]),
            ("diff = 3\ndiff * 2", ["diff = 3", "6"]),
            ("next = 3\nnext * 2", ["next = 3", "6"]),
            ("last = 3\nlast * 2", ["last = 3", "6"]),
            ("workhours = 3\nworkhours * 2", ["workhours = 3", "6"]),
            ("workdays = 3\nworkdays * 2", ["workdays = 3", "6"]),
            (
                "workhours = 1 h\nworkhours in min",
                ["workhours = 1 h", "60 min"],
            ),
            (
                "workdays = 1 h\nworkdays in min",
                ["workdays = 1 h", "60 min"],
            ),
            // The variable is no date: `in` is the conversion it was on main.
            (
                "friday = 3\nfriday in 2 weeks",
                ["friday = 3", "error: expected a unit after 'in'"],
            ),
        ] {
            assert_eq!(run(text), want, "sheet: {text:?}");
        }
        let answer = |q: &str| eval_query(q, &ctx()).map(|v| format(&v));
        for (q, want) in [
            ("monday", "Mon, 23 Nov 2026"),
            ("next friday", "Fri, 27 Nov 2026"),
            ("in 3 days", "Sun, 22 Nov 2026"),
            ("35 days ago", "Thu, 15 Oct 2026"),
            ("week 47", "Mon, 16 Nov – Sun, 22 Nov 2026"),
            ("time diff Paris", "-2 h"),
            ("10pm to 2am", "4 h"),
            ("2024-03-15T14:30:00Z", "Fri, 15 Mar 2024, 17:30 MSK"),
            ("days since march", "263 days"),
            ("workdays in 2026", "261 workdays"),
            ("time to Berlin", "Thu, 19 Nov 2026, 15:42 CET"),
        ] {
            assert_eq!(answer(q).as_deref(), Some(want), "query: {q:?}");
        }
        for q in ["2026-11-19", "sun", "sat", "mon"] {
            assert_eq!(answer(q), None, "query: {q:?}");
        }
        table(&[
            // Until and since count the other way from a past or coming date.
            ("days until march", "102 days"),
            ("days since 25 dec", "329 days"),
            ("hours since today", "17.7 h"),
            ("workdays since 16 nov", "3 workdays"),
            ("workhours until 31 dec", "240 h"),
            // Only this month's and this year's day counts leave today out.
            ("days left in today", "1 day"),
            ("from 1 dec to 25 dec", "24 days"),
            ("from 9am to 5pm", "8 h"),
            ("from 1700000000 to 1700005400", "90 min"),
            ("in 3 days in Tokyo", "Sun, 22 Nov 2026"),
            ("in 90 min", "Thu, 19 Nov 2026, 19:12 MSK"),
            ("2024-03-15T14:30-05:30", "Fri, 15 Mar 2024, 23:00 MSK"),
            ("2024-02-30T10:00", "error: not a date"),
            ("week 0", "error: no week 0 in 2026"),
            (
                "week 44 2026 + 1 day",
                "error: cannot calculate with a week",
            ),
            ("week 44 2026 in Tokyo", "error: cannot convert a week"),
            (
                "from 1 dec to 5",
                "error: 'from … to' needs two dates or two numbers",
            ),
            ("in 3 km", "error: 'in' is a unit; put a number before it"),
        ]);
    }

    /// `from A to B` reads numbers only as unix times, a weekday at the end from the start,
    /// and ISO timestamps on both sides.
    #[test]
    fn from_to_reads_only_plausible_ends() {
        table(&[
            ("from monday to friday", "4 days"),
            ("from friday to monday", "3 days"),
            ("from monday to monday", "0 days"),
            ("from 2024-03-15T10:00Z to 2024-03-16T10:00Z", "1 day"),
            ("from 1700000000 to 1700003600", "1 h"),
            (
                "from 2020 to 2026",
                "error: 'from … to' needs two dates or two unix times",
            ),
            (
                "from 1 to 10",
                "error: 'from … to' needs two dates or two unix times",
            ),
        ]);
        for q in ["from 2020 to 2026", "from 1 to 10", "from 5 to 1700000000"] {
            assert_eq!(eval_query(q, &ctx()), None, "query: {q:?}");
        }
    }

    /// `in <duration>` adds only to a moment; after anything else `in` is the conversion it
    /// was, which a duration cannot follow.
    #[test]
    fn in_a_duration_adds_only_to_a_moment() {
        table(&[
            ("monday in 3 weeks", "Mon, 14 Dec 2026"),
            ("now in 2 h", "Thu, 19 Nov 2026, 19:42 MSK"),
            ("today + 1 day in 2 days", "Sun, 22 Nov 2026"),
            ("31 dec in 1 week", "Thu, 7 Jan 2027"),
            ("60 min in 1 h", "error: expected a unit after 'in'"),
            ("1 day in 24 h", "error: expected a unit after 'in'"),
            ("(2 + 3) in 2 h", "error: expected a unit after 'in'"),
        ]);
        assert_eq!(
            run("x = 5\nx in 2 h"),
            ["x = 5", "error: expected a unit after 'in'"]
        );
        // A variable holding a date adds, one holding a duration does not.
        assert_eq!(
            run("d = 31 dec\nd in 1 week\nspan = 60 min\nspan in 1 h"),
            [
                "d = Thu, 31 Dec 2026",
                "Thu, 7 Jan 2027",
                "span = 60 min",
                "error: expected a unit after 'in'"
            ]
        );
        for q in ["60 min in 1 h", "1 day in 24 h"] {
            assert_eq!(eval_query(q, &ctx()), None, "query: {q:?}");
        }
    }

    #[test]
    fn time_zones() {
        table(&[
            ("now in Tokyo", "Thu, 19 Nov 2026, 23:42 JST"),
            ("time in London", "Thu, 19 Nov 2026, 14:42 GMT"),
            ("now in New York", "Thu, 19 Nov 2026, 09:42 EST"),
            ("now in america/los_angeles", "Thu, 19 Nov 2026, 06:42 PST"),
            ("now to UTC", "Thu, 19 Nov 2026, 14:42 UTC"),
            ("5pm London in Moscow", "Thu, 19 Nov 2026, 20:00 MSK"),
            ("15:00 MSK in PST", "Thu, 19 Nov 2026, 04:00 PST"),
            ("5:30 pm in Tokyo", "Thu, 19 Nov 2026, 23:30 JST"),
            ("12am", "Thu, 19 Nov 2026, 00:00 MSK"),
            ("now in Dubai", "Thu, 19 Nov 2026, 18:42 +04"),
            ("now in São Paulo", "Thu, 19 Nov 2026, 11:42 -03"),
            ("now in Narnia", "error: unknown unit 'Narnia'"),
            ("now in pacific", "Thu, 19 Nov 2026, 06:42 PST"),
            ("now in central", "Thu, 19 Nov 2026, 08:42 CST"),
            ("now in mountain", "Thu, 19 Nov 2026, 07:42 MST"),
            ("now in singapore", "Thu, 19 Nov 2026, 22:42 +08"),
            ("now in east", "error: unknown unit 'east'"),
            ("now in north", "error: unknown unit 'north'"),
            ("now in general", "error: unknown unit 'general'"),
            ("5 km in Tokyo", "error: cannot convert km to Asia/Tokyo"),
        ]);
    }

    #[test]
    fn unix_time() {
        table(&[
            ("1700000000 to date", "Wed, 15 Nov 2023, 01:13 MSK"),
            ("now to unix", "1795099320"),
            ("today to unix", "1795035600"),
            ("1700000000 to date in UTC", "Tue, 14 Nov 2023, 22:13 UTC"),
            ("5 km to date", "error: cannot convert km to a date"),
            ("now to hex", "error: hex needs a plain number"),
        ]);
    }

    #[test]
    fn calendar_months_and_dst() {
        table(&[("31 jan 2026 + 1 month", "Sat, 28 Feb 2026")]);
        assert_eq!(
            run_in("Europe/London", "1774745940 to date"),
            ["Sun, 29 Mar 2026, 00:59 GMT"]
        );
        assert_eq!(
            run_in("Europe/London", "1774746000 to date"),
            ["Sun, 29 Mar 2026, 02:00 BST"]
        );
        assert_eq!(
            run_in("Europe/London", "1774699200 to date + 1 day"),
            ["Sun, 29 Mar 2026, 12:00 BST"]
        );
        assert_eq!(
            run_in("Europe/London", "1774699200 to date + 24 h"),
            ["Sun, 29 Mar 2026, 13:00 BST"]
        );
        assert_eq!(
            run_in("Europe/London", "29 mar 2026 - 28 mar 2026"),
            ["1 day"]
        );
    }

    #[test]
    fn date_edges_and_messages() {
        table(&[
            ("1e300 to date", "error: date out of range"),
            ("-1e20 to date", "error: date out of range"),
            // Another zone shows the instant, with its time.
            ("hours until 31 dec", "990.3 h"),
            // A date without a year that is past means next year's; with a year it does not.
            ("days until 18 nov", "364 days"),
            ("days until 18 nov 2026", "-1 days"),
            ("days until today", "0 days"),
            ("12pm", "Thu, 19 Nov 2026, 12:00 MSK"),
            ("12:30 am", "Thu, 19 Nov 2026, 00:30 MSK"),
            ("29 feb", "error: not a date"),
            ("29 feb 2028", "Tue, 29 Feb 2028"),
            ("0am", "error: not a time"),
            ("15:60", "error: not a time"),
            ("today - 3", "error: cannot add a date and a number"),
            ("today + 5 km", "error: cannot add a date and km"),
            ("2 h - now", "error: cannot subtract a date from h"),
            ("-today", "error: cannot negate a date"),
            ("abs(today)", "error: abs needs a plain number"),
            ("10% of today", "error: cannot multiply a date"),
            ("days until 5", "error: 'until' needs a date"),
            ("5 to unix", "error: cannot convert a plain number to unix"),
            (
                "12 in Tokyo",
                "error: cannot convert a plain number to Asia/Tokyo",
            ),
        ]);
        assert_eq!(
            run("x = today\nx + 1 day"),
            ["x = Thu, 19 Nov 2026", "Fri, 20 Nov 2026"]
        );
    }

    #[test]
    fn currencies() {
        table(&[
            ("100 usd in rub", "9 312.50 RUB"),
            ("100 USD to RUB", "9 312.50 RUB"),
            ("$100 to €", "92.00 EUR"),
            ("100$ in eur", "92.00 EUR"),
            ("50 eur + 20 usd in gbp", "58.73 GBP"),
            ("¥1000 in usd", "6.67 USD"),
            ("100 rub", "100.00 RUB"),
            ("0.5 btc in usd", "33 500.00 USD"),
            ("1 eth in btc", "0.052238806 BTC"),
            ("1 btc in rub", "6 239 375.00 RUB"),
            ("100 usd * 2", "200.00 USD"),
            ("100 usd / 4 usd", "25"),
            ("1 usd in jpy in usd", "1.00 USD"),
            ("0.001 usd", "0.001 USD"),
            ("-12.3 eur", "-12.30 EUR"),
            ("100 usd + 5 km", "error: cannot add USD and km"),
            ("100 usd in km", "error: cannot convert USD to km"),
            ("100 usd * 2 eur", "error: cannot multiply USD and EUR"),
            ("100 xyz in usd", "error: unexpected 'xyz'"),
            ("100 usd in kzt", "error: no rate for KZT"),
            ("3 $ 4", "error: unexpected '4'"),
        ]);
    }

    #[test]
    fn currency_names_and_physical_units_meet_in_order() {
        table(&[
            ("12 in usd", "error: cannot convert a plain number to USD"),
            ("1 cup in ml", "236.5882365 ml"),
            ("5 CUP in usd", "error: no rate for CUP"),
            ("usd", "error: 'usd' is a currency; put a number before it"),
        ]);
    }

    #[test]
    fn ton_in_lower_case_is_the_tonne() {
        // As `cup` beats the Cuban peso, lower-case `ton` is the metric tonne; `TON` is the coin.
        table(&[
            ("1 ton in kg", "1000 kg"),
            ("2 tons in kg", "2000 kg"),
            ("1 TON in usd", "error: no rate for TON"),
        ]);
        let rates = Rates {
            crypto: Some(Table {
                fetched: 1_795_099_320 - 60,
                values: [("TON", 5.5)].into_iter().collect(),
            }),
            ..Rates::default()
        };
        let ctx = Context::new(1_795_099_320, zones::utc(), &rates);
        let line = |text: &str| show(&Sheet::eval(text, &ctx)[0]);
        assert_eq!(line("1 TON in usd"), "5.50 USD");
        assert_eq!(line("2 TON to usd"), "11.00 USD");
        // A soft name: a variable of that name still works.
        assert_eq!(run("ton = 1\nton + 2"), ["ton = 1", "3"]);
    }

    #[test]
    fn currencies_without_rates() {
        let bare = bare();
        let line = |text: &str| show(&Sheet::eval(text, &bare)[0]);
        assert_eq!(line("100 usd in rub"), "error: no exchange rates yet");
        assert_eq!(line("100 usd"), "100.00 USD");
        assert_eq!(line("1 btc in usd"), "error: no exchange rates yet");
        assert_eq!(eval_query("100 usd in rub", &bare), None);
    }

    #[test]
    fn conversions_report_the_feeds_they_used() {
        let used = |ctx: Context, query: &str| {
            let _ = eval_query(query, &ctx);
            let used = ctx.used();
            (used.fiat, used.crypto)
        };
        assert_eq!(used(ctx(), "100 usd in rub"), (true, false));
        assert_eq!(used(ctx(), "1 eth in btc"), (false, true));
        assert_eq!(used(ctx(), "50 eur + 1 btc in usd"), (true, true));
        assert_eq!(used(ctx(), "2 + 2"), (false, false));
        assert_eq!(used(ctx(), "100 usd in usd"), (false, false));
        assert_eq!(used(bare(), "1 btc in usd"), (false, true));
    }

    #[test]
    fn currency_codes_stay_free_for_variables() {
        assert_eq!(
            run("try = 2\nall = 3\ntry * all"),
            ["try = 2", "all = 3", "6"]
        );
    }

    #[test]
    fn time_words_stay_free_for_variables() {
        assert_eq!(run("time = 5\ntime * 2"), ["time = 5", "10"]);
        assert_eq!(run("dec = 3\ndec + 1"), ["dec = 3", "4"]);
        table(&[(
            "until = 1",
            "error: 'until' is reserved and cannot be a variable",
        )]);
    }

    #[test]
    fn query_heuristic() {
        let answer = |q: &str| eval_query(q, &ctx()).map(|v| format(&v));
        // Clearly math.
        for (q, want) in [
            ("2+2*3", "8"),
            ("2 + 2 * 3", "8"),
            ("15% of 80", "12"),
            ("80 + 15%", "92"),
            ("5 km in mi", "3.106855961 mi"),
            ("5 km to mi", "3.106855961 mi"),
            ("12 in cm", "30.48 cm"),
            ("sqrt(2)", "1.414213562"),
            ("abs(-5)", "5"),
            ("pi", "3.141592654"),
            ("pi * 2", "6.283185307"),
            ("2 ^ 10", "1024"),
            ("1/2", "0.5"),
            ("3/4", "0.75"),
            ("5-3", "2"),
            ("12/25", "0.48"),
            ("1000/5", "200"),
            ("10-100", "-90"),
            ("10/100", "0.1"),
            ("100/20/3", "1.666666667"),
            // Ruling 6d: arithmetic that only resembles a date or a phone number.
            ("1000-5", "995"),
            ("1500-300", "1200"),
            ("100-200", "-100"),
            ("5/1000", "0.005"),
            ("12/2025", "0.005925925926"),
            ("1/2/26", "0.01923076923"),
            ("555-123", "432"),
            ("2026 - 11 - 19", "1996"),
            ("-3 + 5", "2"),
            ("10 mod 3", "1"),
            ("3 ft + 20 cm", "3.656167979 ft"),
            ("100 F to C", "37.77777778 °C"),
            ("100 km/h in mph", "62.13711922 mph"),
            ("1 GiB in MiB", "1024 MiB"),
            ("255 in hex", "0xff"),
            ("0xff", "255"),
            ("0b1010", "10"),
            ("now in Tokyo", "Thu, 19 Nov 2026, 23:42 JST"),
            ("time in London", "Thu, 19 Nov 2026, 14:42 GMT"),
            ("days until 31 dec", "42 days"),
            ("dec 31 - today", "42 days"),
            ("now + 2 weeks", "Thu, 3 Dec 2026, 17:42 MSK"),
            ("5pm London in Moscow", "Thu, 19 Nov 2026, 20:00 MSK"),
            ("1700000000 to date", "Wed, 15 Nov 2023, 01:13 MSK"),
            ("now to unix", "1795099320"),
            ("now", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("time", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("today", "Thu, 19 Nov 2026"),
            ("tomorrow", "Fri, 20 Nov 2026"),
            ("yesterday", "Wed, 18 Nov 2026"),
            ("Now", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("NOW", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("Today", "Thu, 19 Nov 2026"),
            ("100 usd in rub", "9 312.50 RUB"),
            ("$100 to €", "92.00 EUR"),
            ("50 eur + 20 usd in gbp", "58.73 GBP"),
            ("0.5 btc in usd", "33 500.00 USD"),
            ("1 eth in btc", "0.052238806 BTC"),
            ("10 km / 2 h", "5 km/h"),
            ("90 km/h * 2 h in km", "180 km"),
            ("2 m * 3 m", "6 m2"),
            ("2pi", "6.283185307"),
            ("sqrt 16 * 2", "8"),
            // The Raycast-parity syntax, dates, units and colours.
            ("10k * 2", "20000"),
            ("3 x 4", "12"),
            ("5!", "120"),
            ("sqrt 16", "4"),
            ("20% off 80", "64"),
            ("1.75 as fraction", "1 3/4"),
            ("monday", "Mon, 23 Nov 2026"),
            ("35 days ago", "Thu, 15 Oct 2026"),
            ("1 tb in gb", "1000 GB"),
            ("tomato at 50%", "#ff634780"),
            ("1 h 30 min", "1.5 h"),
            ("6'2\"", "6.166666667 ft"),
            ("2024-03-15T14:30:00Z", "Fri, 15 Mar 2024, 17:30 MSK"),
        ] {
            assert_eq!(answer(q).as_deref(), Some(want), "query: {q:?}");
        }
        // Only looks like math: no answer, never an error row.
        for q in [
            "42",
            "-42",
            "3.14",
            "1_000",
            "2024 report",
            "10 km run",
            "1/2 price",
            "2026-11-19",
            "2026/11/19",
            "2026-1-5",
            "2026/1/5",
            "2026-11/19",
            "11/19/2026",
            "19.11.2026",
            "2026-11",
            "555-1234",
            "555-123-4567",
            "hello",
            "e",
            "x",
            "km",
            "10 km",
            "5 in",
            "",
            "   ",
            "+",
            "2 +",
            "(2",
            "2)",
            "x = 5",
            "prev + 1",
            "ans",
            "1/0",
            "0/0",
            "sqrt(-1)",
            "9^9^9^9",
            "5 km + 3 kg",
            "# 2+2",
            "2+2 # four",
            "C++ 2",
            "price 5 + 5",
            "10 C",
            "1 GB",
            "5 kilometers",
            "C",
            "hex",
            "0x",
            "in hex",
            "15:00",
            "5pm",
            "5pm London",
            "15:00 MSK",
            "31 dec",
            "dec 31",
            "today in history",
            "now in Narnia",
            "5pm meeting",
            "jan 2026",
            "may 5 - 3",
            "time to go",
            "100 usd",
            "$100",
            "100$",
            "btc",
            "usd",
            // Words and shapes the new syntax must not claim.
            "10k",
            "5 million",
            "2B",
            "next steps",
            "mix tape",
            "distance learning",
            "week 1 plan",
            "transfer money",
            "5k run",
            "monday report",
            "1,000",
        ] {
            assert_eq!(answer(q), None, "query: {q:?}");
        }
        // Some answer, whatever the text (the value depends on the clock and the places).
        for q in [
            "week 44 2026",
            "distance from Paris to Berlin",
            "distance from St. Petersburg, US to Tampa",
            "distance between Birmingham, US and London",
        ] {
            assert!(answer(q).is_some(), "query: {q:?}");
        }
        // A query over 1 KiB is never evaluated.
        assert_eq!(answer(&format!("1{}", "+1".repeat(600))), None);
    }

    /// A tiny xorshift generator: no dependencies, repeatable.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "timing test: run with --release")]
    fn search_is_fast() {
        const PIECES: &[&str] = &[
            "1",
            "2",
            "9",
            "42",
            "3.5",
            "1e3",
            "9^9",
            "((",
            "))",
            "(",
            ")",
            "+",
            "-",
            "*",
            "/",
            "^",
            "%",
            " ",
            " ",
            "mod",
            "of",
            "in",
            "to",
            "km",
            "mi",
            "kg",
            "usd",
            "$",
            "€",
            "btc",
            "in rub",
            "sqrt(",
            "ln(",
            "pi",
            "e",
            "x",
            "=",
            "#",
            "_",
            ".",
            "é",
            "0",
            "10 ^ 308",
            "9^9^9^9",
            "C",
            "°F",
            "km/h",
            "GiB",
            "0xff",
            "0b1",
            "hex",
            "deg",
            "hours",
            "m²",
            "now",
            "today",
            "Tokyo",
            "New York",
            "15:00",
            "5pm",
            "dec",
            "31",
            "until",
            "days",
            "to date",
            "to unix",
            "1700000000",
            " + 1 month",
        ];
        let ctx = ctx();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let mut worst = 0;
        for _ in 0..1000 {
            let mut query = String::new();
            let target = (rng.next() % 1024) as usize;
            while query.len() < target {
                let piece = PIECES[(rng.next() % PIECES.len() as u64) as usize];
                if query.len() + piece.len() > 1024 {
                    break;
                }
                query.push_str(piece);
            }
            let started = Instant::now();
            let _ = eval_query(&query, &ctx);
            let took = started.elapsed().as_micros();
            worst = worst.max(took);
            assert!(took < 10_000, "query took {took} us: {query:.60?}");
        }
        eprintln!("worst random query: {worst} us");
        // Worst realistic shapes, run explicitly.
        for query in [
            "9^9^9^9".to_string(),
            format!("1{}", "+1".repeat(511)),
            format!("{}1{}", "(".repeat(64), ")".repeat(64)),
            "9".repeat(1024),
            "x/".repeat(511) + "x",
            // City phrases: every end and split of the words is tried, each name at most 5
            // words long. (The city table is built on first use, before the clock starts.)
            format!("distance from a{}", " to a".repeat(201)),
            format!("distance from Paris{}", " to Paris".repeat(111)),
            format!("distance between a{}", " and a".repeat(167)),
            format!("time from a{} by car", " to a".repeat(201)),
            format!("distance from Paris to Berlin{}", " in mi".repeat(165)),
            // One city and the user's location; after a pair that failed, each end is
            // tried as a city and a conversion to a length.
            format!("distance to a{}", " to a".repeat(202)),
            format!("distance from a{}", " in a".repeat(201)),
            format!("distance from Paris{}", " to mi".repeat(167)),
            format!("distance to Tampa{}", " in mi".repeat(167)),
        ] {
            assert!(query.len() <= 1024, "{}", query.len());
            let _ = places::city("Paris", None);
            let started = Instant::now();
            let _ = eval_query(&query, &ctx);
            let took = started.elapsed().as_micros();
            eprintln!("{took} us: {}", &query[..40.min(query.len())]);
            assert!(took < 10_000, "slow: {query:.40?}");
        }
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "timing test: run with --release")]
    fn sheet_of_1000_lines_is_fast() {
        let mut text = String::new();
        for i in 0..1000 {
            match i % 6 {
                0 => text.push_str(&format!("v{i} = {i} * 2 + 1\n")),
                1 => text.push_str("prev + 15% of 80\n"),
                2 => text.push_str("5 km + 300 m in mi\n"),
                3 => text.push_str("sqrt(prev ^ 2) # comment\n"),
                4 => text.push_str("now in Tokyo\n"),
                _ => text.push('\n'),
            }
        }
        let started = Instant::now();
        let results = Sheet::eval(&text, &ctx());
        let took = started.elapsed();
        assert_eq!(results.len(), 1001);
        assert!(took.as_millis() < 50, "1000 lines took {took:?}");
        eprintln!("1000-line sheet: {took:?}");
    }

    #[test]
    #[cfg_attr(debug_assertions, ignore = "timing test: run with --release")]
    fn zone_sheet_of_10000_lines_is_fast() {
        let text = "5pm London in New York\n".repeat(10_000);
        let started = Instant::now();
        let results = Sheet::eval(&text, &ctx());
        let took = started.elapsed();
        assert_eq!(results.len(), 10_001);
        assert_eq!(
            show(&results[0]),
            "Thu, 19 Nov 2026, 12:00 EST",
            "every line is a moment"
        );
        assert!(took.as_millis() < 200, "10 000 zone lines took {took:?}");
        eprintln!("10 000-line zone sheet: {took:?}");
    }

    #[test]
    fn colours() {
        table(&[
            ("#ff8800", "rgb(255, 136, 0)"),
            ("#f80 in hex", "#ff8800"),
            ("#ff8800 in hsl", "hsl(32, 100%, 50%)"),
            ("#FF8800 to oklch", "oklch(0.744 0.181 56.5)"),
            ("rgb(255, 136, 0)", "#ff8800"),
            ("rgb(255 136 0 / 50%) in hex", "#ff880080"),
            ("rgba(255, 136, 0, 0.5) in rgb", "rgba(255, 136, 0, 0.5)"),
            ("rgb(100%, 50%, 0%) in rgb", "rgb(255, 128, 0)"),
            ("hsl(32, 100%, 50%) to hex", "#ff8800"),
            ("hsl(32deg 100% 50%)", "#ff8800"),
            ("hsl(180 deg, 100%, 50%) in hex", "#00ffff"),
            ("hsla(32, 100%, 50%, 0.5)", "#ff880080"),
            ("oklch(0.628 0.258 29.2) in hex", "#ff0000"),
            ("oklch(62.8% 0.258 29.2) in hex", "#ff0000"),
            (
                "oklch(0.744 0.181 56.5 / 0.5) in rgb",
                "rgba(255, 136, 0, 0.5)",
            ),
            ("orange in rgb", "rgb(255, 165, 0)"),
            ("Orange", "#ffa500"),
            ("tan in hex", "#d2b48c"),
            ("tan(0)", "0"),
            ("rgb(300, 0, 0)", "#ff0000"),
            (
                "rgb(255, 136, 0) in hsl in oklch",
                "oklch(0.744 0.181 56.5)",
            ),
            ("rgb(1, 2)", "error: rgb needs 3 or 4 values"),
            ("rgb(1, 2, 3, 4, 5)", "error: rgb needs 3 or 4 values"),
            ("rgb(1 km, 2, 3)", "error: rgb needs plain numbers"),
            ("255 in rgb", "error: rgb needs a color"),
            ("now in hsl", "error: hsl needs a color"),
            ("orange in bin", "error: bin needs a plain number"),
            ("x = #fff in bin", "error: bin needs a plain number"),
            ("orange + 1", "error: cannot add a color"),
            ("1 - orange", "error: cannot subtract a color"),
            ("orange * 2", "error: cannot multiply a color"),
            ("orange / 2", "error: cannot divide a color"),
            ("-orange", "error: cannot negate a color"),
            ("sqrt(orange)", "error: sqrt needs a plain number"),
            ("orange%", "error: a percentage needs a plain number"),
            ("10% of orange", "error: cannot multiply a color"),
            ("orange in km", "error: cannot convert a color to km"),
            (
                "orange in Tokyo",
                "error: cannot convert a color to Asia/Tokyo",
            ),
            ("255 in hex", "0xff"),
        ]);
    }

    #[test]
    fn colour_operations() {
        table(&[
            ("tomato at 50%", "#ff634780"),
            ("lighten #12F999 by 10%", "#44faae"),
            // The formula gives 152.48 for blue: the round trip lands one step off.
            ("darken #44faae by 10%", "#12f998"),
            ("invert #12F999", "#ed0666"),
            ("complementary rebeccapurple", "#669933"),
            ("mix 30% red and blue", "#4d00b3"),
            ("mix red and blue", "#800080"),
            ("contrast #fff on #12F999", "1.4:1 Fail"),
            ("contrast black on white", "21:1 AAA"),
            ("contrast #777 on white", "4.5:1 AA Large"),
            ("hue of #12F999", "155.0649351 deg"),
            ("hue of #12F999 + 180 deg", "335.0649351 deg"),
            ("lightness of #12F999", "52.35294118%"),
            ("alpha of tomato at 50%", "0.5"),
            ("#ff0000 in hwb", "hwb(0 0% 0%)"),
            ("hwb(0 0% 0%)", "#ff0000"),
            ("#ff0000 in oklab", "oklab(0.628 0.225 0.126)"),
            ("#ff0000 in lab", "lab(54.29 80.8 69.89)"),
            // A hue shows 1 decimal in every form (the spec).
            ("#ff0000 in lch", "lch(54.29 106.84 40.9)"),
            ("#ff0000 in cmyk", "cmyk(0%, 100%, 100%, 0%)"),
            ("cmyk(0%, 100%, 100%, 0%)", "#ff0000"),
            ("lab(54.29 80.8 69.89)", "#ff0000"),
            // The mix is (0.5, 0, 0.5); inverted, (0.5, 1, 0.5).
            ("invert (mix red and blue) in hsl", "hsl(120, 100%, 75%)"),
            ("invert 5", "error: invert needs a color"),
            ("mix red and 5", "error: mix needs two colors"),
        ]);
        assert_eq!(
            run("mix = 2\nmix * 3\ninvert = 4\ninvert"),
            ["mix = 2", "6", "invert = 4", "4"]
        );
    }

    #[test]
    fn colour_operation_details() {
        table(&[
            // The new forms, alpha, greys and round trips.
            ("#fff in lab", "lab(100 0 0)"),
            ("#fff in lch", "lch(100 0 0)"),
            ("#808080 in hwb", "hwb(0 50.2% 49.8%)"),
            ("#000 in cmyk", "cmyk(0%, 0%, 0%, 100%)"),
            ("tomato at 50% in lab", "lab(62.99 59.36 47.88 / 0.5)"),
            ("tomato at 50% in cmyk", "cmyk(0%, 61%, 72%, 0%, 0.5)"),
            ("tomato at 50% in hwb", "hwb(9.1 27.8% 0% / 0.5)"),
            ("lch(54.29 106.84 40.85)", "#ff0000"),
            ("oklab(0.628 0.225 0.126)", "#ff0000"),
            ("oklab(62.8% 56.25% 31.5%)", "#ff0000"),
            ("lab(54.29% 64.64% 55.91%)", "#ff0000"),
            ("hwb(120deg 0% 0%)", "#00ff00"),
            ("hwb(0 60% 60%)", "#808080"),
            ("cmyk(0, 100, 100, 0)", "#ff0000"),
            ("cmyk(0% 100% 100% 0% / 50%)", "#ff000080"),
            ("cmyk(0, 1, 2)", "error: cmyk needs 4 or 5 values"),
            ("lab(1, 2)", "error: lab needs 3 or 4 values"),
            ("orange in lab in hex", "#ffa500"),
            ("255 in cmyk", "error: cmyk needs a color"),
            // Adjustments, clamped, in the input's form.
            (
                "saturate hsl(0, 50%, 50%) by 20% in hsl",
                "hsl(0, 70%, 50%)",
            ),
            (
                "desaturate hsl(0, 50%, 50%) by 80% in hsl",
                "hsl(0, 0%, 50%)",
            ),
            ("lighten white by 10%", "#ffffff"),
            (
                "lighten (#12F999 in hsl) by 10%",
                "hsl(155.1, 95.1%, 62.4%)",
            ),
            ("complementary (rebeccapurple in hsl)", "hsl(90, 50%, 40%)"),
            ("invert #12F999 at 50%", "#ed066680"),
            ("mix #ff000000 and blue", "#80008080"),
            ("mix 0% red and blue", "#0000ff"),
            ("lighten red by 5", "error: lighten needs a percentage"),
            ("mix 30 red and blue", "error: mix needs a percentage"),
            ("contrast red on 5", "error: contrast needs two colors"),
            ("hue of 5", "error: hue needs a color"),
            ("5 at 50%", "error: 'at' needs a color"),
            // Components.
            ("saturation of #12F999", "95.0617284%"),
            ("hue of #12F999 in rad", "2.706393671 rad"),
            ("alpha of tomato", "1"),
            ("hue of white", "0 deg"),
            ("contrast black on white", "21:1 AAA"),
            ("contrast white on black", "21:1 AAA"),
            ("contrast #767676 on white", "4.5:1 AA"),
            ("contrast #949494 on white", "3:1 AA Large"),
            ("contrast #12F999 on black", "15:1 AAA"),
        ]);
        // A variable named like a word wins; the old phrases keep their answers.
        assert_eq!(
            run("hue = 20%\nhue of 80\nalpha = 50%\nalpha of 10\nlab = 3\n2 lab\nlab + 1"),
            ["hue = 0.2", "16", "alpha = 0.5", "5", "lab = 3", "6", "4"]
        );
        // Before `(` a colour function's name is the call, as `rgb` is; a variable before
        // `(` never multiplied, whatever its name.
        assert_eq!(
            run("lab = 3\nlab (2)\nx = 3\nx (2)"),
            [
                "lab = 3",
                "error: lab needs 3 or 4 values",
                "x = 3",
                "error: unexpected '('"
            ]
        );
        // `at` with a percentage and no `compounded` is opacity, which needs a colour.
        assert_eq!(one("$1000 at 5%"), "error: 'at' needs a color");
        assert_eq!(
            run("lighten = 2\nlighten * 2\ncontrast = 3\ncontrast + 1\nhue = 4\nhue"),
            ["lighten = 2", "4", "contrast = 3", "4", "hue = 4", "4"]
        );
        // A verb word before a phrase word is the variable that starts the phrase.
        assert_eq!(
            run("invert = 20%\ninvert off 80\ncomplementary = 10%\ncomplementary on 200"),
            ["invert = 0.2", "64", "complementary = 0.1", "220"]
        );
        assert_eq!(
            run("contrast = 10%\ncontrast on 200\nmix = 100\nmix split 4"),
            ["contrast = 0.1", "220", "mix = 100", "25"]
        );
        assert_eq!(
            run(
                "lighten = 1000\nlighten at 5% for 10 years compounded annually\nhue = 2\nhue of 5"
            ),
            [
                "lighten = 1000",
                "1628.894627",
                "hue = 2",
                "error: 'of' needs a percentage on its left"
            ]
        );
        // `hue of … + 180` with a plain number: an angle and a number do not add.
        assert_eq!(
            one("hue of #12F999 + 180"),
            "error: cannot add deg and a number"
        );
        // A colour written in hex shows hex after an operation, kept in a variable too.
        assert_eq!(
            run("c = #12F999\nlighten c by 10%\ninvert c in hex"),
            ["c = rgb(18, 249, 153)", "#44faae", "#ed0666"]
        );
        // `at` before a percentage alone is opacity; the phrases with `at` keep theirs.
        assert_eq!(
            one("$1000 at 5% for 10 years compounded annually"),
            "1 628.89 USD"
        );
        assert_eq!(one("transfer 1 TB at 100 Mbps"), "22 h 13 min 20 s");
        // Operations answer in search.
        let answer = |q: &str| eval_query(q, &ctx()).map(|v| format(&v));
        assert_eq!(answer("mix red and blue").as_deref(), Some("#800080"));
        assert_eq!(
            answer("contrast black on white").as_deref(),
            Some("21:1 AAA")
        );
        assert_eq!(answer("tomato at 50%").as_deref(), Some("#ff634780"));
        assert_eq!(answer("invert"), None);
    }

    #[test]
    fn colours_in_sheets() {
        assert_eq!(
            run("brand = #ff8800\nbrand in hsl\nb = #ff8800 in hsl\nb\nprev in hex"),
            [
                "brand = rgb(255, 136, 0)",
                "hsl(32, 100%, 50%)",
                "b = hsl(32, 100%, 50%)",
                "hsl(32, 100%, 50%)",
                "#ff8800"
            ]
        );
        assert_eq!(run("r = 10\nrgb(r, 0, 0) in hex")[1], "#0a0000");
        assert_eq!(run("red = 5\nred + 1"), ["red = 5", "6"]);
        assert_eq!(
            one("tan = 1"),
            "error: 'tan' is a function name and cannot be a variable"
        );
    }

    #[test]
    fn hash_comments_stay_comments() {
        assert_eq!(
            run("# note\n#todo\n#add later\n#add + more\nx = 5 #fee\n5 + 3 #fee\n#fee"),
            [
                "empty",
                "empty",
                "empty",
                "empty",
                "x = 5",
                "8",
                "rgb(255, 238, 238)"
            ]
        );
        assert_eq!(one("#fff + 1"), "empty");
        assert_eq!(one("#ff8800 in hls"), "empty");
        assert_eq!(one("c = #fff + 1"), "error: cannot add a color");
        assert_eq!(one("#fffff"), "empty");
        assert_eq!(one("#fff_"), "empty");
        assert_eq!(run("2 + 2\n#fee\nprev")[2], "rgb(255, 238, 238)");
        assert_eq!(run("2 + 2\n#add later\nprev")[2], "4");
    }

    #[test]
    fn colour_search_rules() {
        let answer = |q: &str| eval_query(q, &ctx()).map(|v| format(&v));
        assert_eq!(answer("#ff8800").as_deref(), Some("rgb(255, 136, 0)"));
        assert_eq!(
            answer("#ff8800 in hsl").as_deref(),
            Some("hsl(32, 100%, 50%)")
        );
        assert_eq!(answer("rgb(255, 136, 0)").as_deref(), Some("#ff8800"));
        assert_eq!(answer("orange in hex").as_deref(), Some("#ffa500"));
        for q in [
            "orange",
            "Orange",
            "red apple",
            "#hashtag",
            "meeting #42",
            "5 + 3 #note",
            "#fff + 1",
            "#",
            "rgb",
        ] {
            assert_eq!(answer(q), None, "{q}");
        }
    }

    #[test]
    fn bases_any() {
        table(&[
            ("255 in base 36", "73"),
            ("255 in base 2", "0b11111111"),
            ("255 in base 8", "0o377"),
            ("255 in base 16", "0xff"),
            ("255 in base 10", "255"),
            ("35 in base 36", "z"),
            ("-255 in base 36", "-73"),
            ("0 in base 3", "0"),
            ("255 in hexadecimal", "0xff"),
            ("5 in binary", "0b101"),
            ("8 in octal", "0o10"),
            ("255 in base 36 + 1", "256"),
            ("255 in base 1", "error: base must be 2 to 36"),
            ("255 in base 37", "error: base must be 2 to 36"),
            ("255 in base 2.5", "error: base must be 2 to 36"),
            ("255 in base", "error: expected a number after 'base'"),
            ("2.5 in base 3", "error: base 3 needs a whole number"),
            ("5 km in base 3", "error: base 3 needs a plain number"),
            ("orange in base 16", "#ffa500"),
            ("31 dec in Tokyo", "Thu, 31 Dec 2026"),
        ]);
    }

    #[test]
    fn even_more_units() {
        table(&[
            ("1 kWh in J", "3600000 J"),
            ("1 kcal in kJ", "4.184 kJ"),
            ("1 BTU in J", "1055.055853 J"),
            ("1 eV in J", "1.602176634e-19 J"),
            ("1 MJ in kWh", "0.2777777778 kWh"),
            ("1 Wh in J", "3600 J"),
            ("1000 cal in kcal", "1 kcal"),
            ("1 hp in W", "745.6998716 W"),
            ("1 GW in MW", "1000 MW"),
            ("1 atm in hPa", "1013.25 hPa"),
            ("30 psi in bar", "2.068427188 bar"),
            ("760 mmHg in atm", "1.000000142 atm"),
            ("760 torr in atm", "1 atm"),
            ("1 bar in mbar", "1000 mbar"),
            ("1 MPa in kPa", "1000 kPa"),
            ("1 Pa in Pa", "1 Pa"),
            ("2.4 GHz in MHz", "2400 MHz"),
            ("1 kHz in Hz", "1000 Hz"),
            ("1 PB in TB", "1000 TB"),
            ("1 PiB in TiB", "1024 TiB"),
            ("100 Mbps in MB/s", "12.5 MB/s"),
            ("1 Gbps in Mbps", "1000 Mbps"),
            ("1 MiB/s in KiB/s", "1024 KiB/s"),
            ("8 bps in B/s", "1 B/s"),
            ("1 Gbit in MB", "125 MB"),
            ("1 Gb in Mb", "1000 Mbit"),
            ("1 kb in bit", "1000 bit"),
            ("1 Tbit in GB", "125 GB"),
            ("10 L/100km in mpg", "23.52145833 mpg"),
            ("30 mpg in L/100km", "7.840486111 L/100km"),
            ("20 km/L in L/100km", "5 L/100km"),
            ("10 l/100km in km/l", "10 km/L"),
            ("5 L/100km + 1 L/100km", "6 L/100km"),
            ("5 L/100km + 20 km/L", "10 L/100km"),
            ("0 L/100km in mpg", "error: too large"),
            ("10 l / 100 km", "0.1 mm2"),
            ("1 nmi in km", "1.852 km"),
            ("500 nm in µm", "0.5 µm"),
            ("1 um in nm", "1000 nm"),
            ("1 ms in µs", "1000 µs"),
            ("1 µs in ns", "1000 ns"),
            ("1 us in ns", "1000 ns"),
            ("10 st in kg", "63.5029318 kg"),
            ("5 ct in g", "1 g"),
            ("1 l in dl", "10 dl"),
            ("1 cl in ml", "10 ml"),
            ("1 cc in ml", "1 ml"),
            ("1 cm3 in ml", "1 ml"),
            ("100 grad in deg", "90 deg"),
            ("1 turn in deg", "360 deg"),
            ("60 arcmin in deg", "1 deg"),
            ("3600 arcsec in deg", "1 deg"),
            ("hsl(0.5 turn, 100%, 50%) in hex", "#00ffff"),
        ]);
    }

    #[test]
    fn new_units_make_each_other() {
        table(&[
            ("2 kW * 3 h", "6 kWh"),
            ("3 h * 2 kW", "6 kWh"),
            ("1 kWh / 100 W", "36000 s"),
            ("1 kWh / 100 W in h", "10 h"),
            ("1 kWh / 1 h", "1 kW"),
            ("1 GB / 100 Mbps", "80 s"),
            ("10 MB/s * 1 min", "600 MB"),
            ("1 GB / 1 s", "1 GB/s"),
            ("1 GB / 1 GB", "1"),
            ("1 kWh / 1 J", "3600000"),
            ("1 kWh * 1 h", "error: cannot multiply kWh and h"),
            ("1 Pa * 1 m", "error: cannot multiply Pa and m"),
        ]);
    }

    #[test]
    fn multiword_zones_beat_units() {
        assert!(
            one("5pm in St Louis").ends_with("CST"),
            "{}",
            one("5pm in St Louis")
        );
        assert!(one("now in St Petersburg").ends_with("MSK"));
        assert!(one("5pm St Louis in London").ends_with("GMT"));
        assert_eq!(one("10 st in kg"), "63.5029318 kg");
    }

    #[test]
    fn new_names_are_soft() {
        assert_eq!(run("W = 3\nx = 5\nW + x"), ["W = 3", "x = 5", "8"]);
        assert_eq!(run("bar = 2\nbar * 3"), ["bar = 2", "6"]);
        assert_eq!(one("2 bar in psi"), "29.00754755 psi");
    }

    /// No unit name or alias is also a currency, a month or a time zone, but those that
    /// were already: the soft-names ruling keeps the unit after a number, and these stay
    /// as they were.
    #[test]
    fn unit_names_collide_with_nothing_new() {
        // `GB` is also the IANA link for Britain; `Gb` (gigabit) and `gb` (gigabyte) join
        // it, and `now in gb` is still Britain (a date converted to a data unit that names a
        // zone is in that zone).
        const OLD: &[&str] = &[
            "cup", "t", "ton", "tons", "min", "in", "c", "C", "GB", "Gb", "gb",
        ];
        let clashes: Vec<_> = units::all_names()
            .into_iter()
            .filter(|n| !OLD.contains(n))
            .filter(|n| {
                currency::lookup(n).is_some()
                    || time::month(&n.to_lowercase()).is_some()
                    || zones::find(n).is_some()
            })
            .collect();
        assert!(clashes.is_empty(), "{clashes:?}");
    }

    #[test]
    fn short_city_names_in_expressions() {
        table(&[
            ("5pm bcn in msk", "Thu, 19 Nov 2026, 19:00 MSK"),
            ("15:00 nyc in ekb", "Fri, 20 Nov 2026, 01:00 +05"),
            ("now in spb", "Thu, 19 Nov 2026, 17:42 MSK"),
            // MAD stays the dirham (the test rates have none), not Madrid.
            ("100 usd in mad", "error: no rate for MAD"),
        ]);
    }

    /// Final review: lines that worked before this branch keep their answers, units and all.
    #[test]
    fn old_unit_arithmetic_keeps_its_answers() {
        table(&[
            // Fuel: a trip's fuel and a tank's range, as before `L/100km` was one unit.
            ("8 l/100km * 250 km", "20 l"),
            ("6.5 l/100km * 400 km in l", "26 l"),
            ("50 l / (8 l/100km)", "625 km"),
            // Only the new kinds take an operand's unit.
            ("1 l / 1 cm2", "10 m"),
            ("2 l / 50 cm2", "0.4 m"),
            ("1 cm * 1 m2", "10 l"),
            ("1 km * 1 cm2", "100 l"),
            ("1 ml / 1 km", "1e-9 m2"),
            ("1 cm * 1 mm2", "0.00001 l"),
            ("1 ha * 1 m", "10000000 l"),
            ("1 km2 * 1 m", "1000000000 l"),
            // Units added by this branch are not chosen for old kinds.
            ("1 kn * 1 h", "1852 m"),
            ("1 m * 1 cm2", "0.1 l"),
            ("1 mm2 / 1 m", "0.000001 m"),
            ("1 m3 / 1 km2", "0.000001 m"),
            // The new kinds still do.
            ("10 MB/s * 1 min", "600 MB"),
            ("2 kW * 3 h", "6 kWh"),
        ]);
        assert_eq!(run("x = 8 l/100km\nx * 300 km")[1], "24 l");
    }

    #[test]
    fn colour_review_minors() {
        // Only a hue takes an angle; hsl's lightness does not.
        assert_eq!(one("hsl(0, 100%, 1 rad)"), "error: hsl needs plain numbers");
        assert_eq!(one("hsl(1 rad, 100%, 50%) in hex"), "#fff400");
        // A colour followed by a comment is no search answer.
        assert_eq!(eval_query("#ff8800 #note", &ctx()), None);
        assert_eq!(eval_query("#ff8800 in hsl #note", &ctx()), None);
        assert!(eval_query("#ff8800 in hsl", &ctx()).is_some());
        // When both readings fail, a colour that did not even parse gives the comment
        // reading's error.
        assert_eq!(one("issue #1234"), "error: unknown name 'issue'");
        assert_eq!(one("c = #fff + 1"), "error: cannot add a color");
    }

    #[test]
    fn unit_conveniences() {
        table(&[
            ("6 ft 2 in", "6.166666667 ft"),
            ("6 ft 2 in in cm", "187.96 cm"),
            ("6'2\" in cm", "187.96 cm"),
            ("6′2″ to m", "1.8796 m"),
            ("5'11\" in cm", "180.34 cm"),
            ("1 h 30 min", "1.5 h"),
            ("2 kg 300 g", "2.3 kg"),
            ("1 m 20 cm", "1.2 m"),
            ("1 h 30 min + 10 min", "1.666666667 h"),
            ("max(2 h 30 min, 200 min)", "200 min"),
            ("200 sq ft in m2", "18.580608 m2"),
            ("1 square meter in sq ft", "10.76391042 sq ft"),
            ("2 cubic meters in l", "2000 l"),
            ("1 cu ft in l", "28.31684659 l"),
            ("1 tb in gb", "1000 GB"),
            ("5 mb in kb", "40000 kbit"),
            ("1 pb in tb", "1000 TB"),
            ("100 months in years and months", "8 years 4 months"),
            ("90 seconds to mixed", "1 min 30 s"),
            ("145 min to timespan", "2 h 25 min"),
            ("150 min in h and min", "2 h 30 min"),
            ("6.25 ft in ft and in", "6 ft 3 in"),
            ("1 h in min and s", "60 min"),
            ("transfer 1 TB at 100 Mbps", "22 h 13 min 20 s"),
            ("5:00 min/km in km/h", "12 km/h"),
            ("13:24 min/mile in mph", "4.47761194 mph"),
            ("12 km/h in min/km", "5:00 min/km"),
            ("10 km/h in min/mi", "9:39 min/mi"),
            ("491.67 rankine in C", "0 °C"),
            ("1 fortnight in days", "14 days"),
            ("1 decade in years", "10 years"),
            ("1 century in years", "100 years"),
            ("1 chain in yd", "22 yd"),
            ("1 furlong in m", "201.168 m"),
            ("1 nibble in bit", "4 bit"),
            ("1 kg 2 m", "error: cannot add kg and m"),
        ]);
    }

    /// The details around [`unit_conveniences`]: what the new forms do at their edges, and
    /// the lines they must not change.
    #[test]
    fn unit_convenience_details() {
        table(&[
            // Sums chain, and a duration sum still takes `ago`, `from` and `in`.
            ("1 h 30 min 15 s", "1.504166667 h"),
            ("1 h 30 min ago", "Thu, 19 Nov 2026, 16:12 MSK"),
            ("2 days 12 h from 1 dec", "Thu, 3 Dec 2026, 12:00 MSK"),
            ("in 2 h 30 min", "Thu, 19 Nov 2026, 20:12 MSK"),
            ("2 h 30 min in min", "150 min"),
            ("5 km 3", "error: unexpected '3'"),
            ("6\"", "6 in"),
            ("\"6\"", "error: unexpected character '\"'"),
            ("6 ' 2", "error: unexpected character '''"),
            // Mixed forms: carries, zero parts, negatives, other dimensions.
            ("72 in in ft and in", "6 ft"),
            ("3600 s to mixed", "1 h"),
            ("0 s to mixed", "0 s"),
            ("90.5 s to mixed", "1 min 30.5 s"),
            ("-90 s to mixed", "-1 min 30 s"),
            ("1 day 2 h 3 min 4 s to mixed", "1 day 2 h 3 min 4 s"),
            ("3 days to timespan", "3 days"),
            ("0.9999999999999 h in h and min", "1 h"),
            ("2.3 kg in kg and g", "2 kg 300 g"),
            ("1 h in h and min and s", "1 h"),
            ("10 km to mixed", "error: mixed needs a duration"),
            ("now to mixed", "error: mixed needs a duration"),
            ("1 h in km and m", "error: cannot convert h to km"),
            ("1 h in min and h", "error: put the larger unit first"),
            ("1 h in h and kg", "error: cannot mix h and kg"),
            (
                "(10) in h and min",
                "error: cannot convert a plain number to h",
            ),
            ("(90 s to mixed) + 30 s", "120 s"),
            ("transfer 1 GB at 1 MB/s in min", "16.66666667 min"),
            (
                "transfer 1 GB at 1 GB",
                "error: cannot convert a plain number to s",
            ),
            // A plain number as `mixed` is still a fraction.
            ("1.75 as mixed", "1 3/4"),
            // Pace: inverse speed, printed in minutes and seconds.
            ("5:30 min/km + 0:30 min/km", "6:00 min/km"),
            ("300 s/km in min/km", "5:00 min/km"),
            ("5 min/km in s/km", "300 s/km"),
            ("4:59.9 min/km", "error: unexpected '.9'"),
            (
                "5:00 min/km * 10 km",
                "error: cannot multiply min/km and km",
            ),
            ("1 km / 1 s", "1000 m/s"),
            ("5:00 min/km in kg", "error: cannot convert min/km to kg"),
            // Area and volume words, and the old squares that keep their names.
            ("1 sq mi in km2", "2.58998811 km2"),
            ("1 square kilometers in sq m", "1000000 m2"),
            ("1 cubic inches in ml", "16.387064 ml"),
            ("1 cubic feet in cu in", "1728 cu in"),
            ("1 ft * 1 ft", "1 ft2"),
            ("1 ft2 * 1 ft", "28.31684659 l"),
            ("square root of 625", "25"),
            // Lower-case data sizes; `gb` is still Britain after a date.
            ("2 gb in mb", "2000 MB"),
            ("1 kb in bit", "1000 bit"),
            ("now in gb", "Thu, 19 Nov 2026, 14:42 GMT"),
            // More units.
            ("0 rankine in kelvin", "0 K"),
            ("1 fortnight in weeks", "2 weeks"),
            ("2 centuries in decades", "20 decades"),
            ("1 furlong in chains", "10 chains"),
            ("2 nibbles in B", "1 B"),
        ]);
        // A date in parts is an error, not a panic; `gb` is Britain's day too.
        table(&[
            ("now in gb and mb", "error: cannot convert a date to GB"),
            ("5pm in GB and MB", "error: cannot convert a date to GB"),
        ]);
        assert_eq!(
            run_at(
                1_795_124_520,
                "Europe/Moscow",
                "today in gb\ntoday in London"
            ),
            ["Thu, 19 Nov 2026", "Thu, 19 Nov 2026"]
        );
        assert_eq!(
            run("square = 5 m\n2 square in cm\n5 square in"),
            ["square = 5 m", "1000 cm", "5 sq in"]
        );
        // The new words are soft.
        assert_eq!(
            run("transfer = 3\ntransfer * 2\nsq = 2\nsq * 3\ncu = 4\ncu + 1"),
            ["transfer = 3", "6", "sq = 2", "6", "cu = 4", "5"]
        );
        assert_eq!(
            run("square = 5 m\nsquare in cm\nand = 2\nand * 2"),
            ["square = 5 m", "500 cm", "and = 2", "4"]
        );
        assert_eq!(
            run("mb = 3\nmb * 2\nfortnight = 2\nfortnight + 1\nmixed = 1\nmixed + 1"),
            ["mb = 3", "6", "fortnight = 2", "3", "mixed = 1", "2"]
        );
        // A sum and a mixed form answer in search.
        assert_eq!(
            eval_query("6'2\" in cm", &ctx()).map(|v| format(&v)),
            Some("187.96 cm".into())
        );
        assert_eq!(
            eval_query("transfer 1 TB at 100 Mbps", &ctx()).map(|v| format(&v)),
            Some("22 h 13 min 20 s".into())
        );
    }

    /// A travel time is shown, never calculated with: every operation on one says so.
    #[test]
    fn a_route_takes_part_in_no_operation() {
        let route = "(time from Paris to Berlin by car)";
        for shape in [
            "-R",
            "10% of R",
            "sqrt(R)",
            "sqrt R",
            "max(R, 1)",
            "round(R, 1)",
            "R!",
            "R%",
            "20% off R",
            "R split 3",
            "R to nearest 5",
            "days until R",
            "rgb(R, 1, 2)",
            "from R to 3",
            "R in 3 days",
            "lighten R by 10%",
            "mix R and blue",
            "R in hex",
            "R as %",
            "R mod 2",
            "R to date",
            "R as fraction",
            "R + 1",
            "2 * R",
            "R - today",
        ] {
            let line = shape.replace('R', route);
            assert_eq!(
                one(&line),
                "error: cannot calculate with a travel time",
                "{line}"
            );
            assert!(eval_query(&line, &ctx()).is_none(), "{line}");
        }
        // Alone, in parentheses too, it is the route search fetches.
        assert!(matches!(eval_query(route, &ctx()), Some(Value::Route(_))));
        // A sheet keeps no route, in a variable or `prev`, so none reaches an operation so.
        let sheet = "trip = time from Paris to Berlin by car\n-trip\ntrip * 2\ntrip in km\n\
                     time from Paris to Berlin by car\nprev + 1\n-prev";
        let only = "error: travel time works in search only";
        assert_eq!(
            run(sheet),
            [
                only,
                "error: unknown name 'trip'",
                "error: unknown name 'trip'",
                "error: unknown name 'trip'",
                only,
                "error: no previous result",
                "error: no previous result"
            ]
        );
    }

    /// City names with a dot or an apostrophe, `Saint` for `St.`, the 5-word cap of `time to`
    /// and the messages of a phrase cut short.
    #[test]
    fn city_names_and_cut_phrases() {
        let km = |q: &str| {
            let shown = one_raw(q);
            shown
                .trim_end_matches(" km")
                .parse::<f64>()
                .unwrap_or_else(|_| panic!("{q}: {shown}"))
        };
        // Short names, as the time zones know them: each is the city its full name is.
        for (short, full) in [
            (
                "distance from spb to msk",
                "distance from Saint Petersburg to Moscow",
            ),
            (
                "distance from СПБ to мск",
                "distance from Saint Petersburg to Moscow",
            ),
            (
                "distance from nyc to ldn",
                "distance from New York City to London",
            ),
            (
                "distance from LA to SF",
                "distance from Los Angeles to San Francisco",
            ),
            (
                "distance from bcn to ber",
                "distance from Barcelona to Berlin",
            ),
            (
                "distance between ekb and nsk",
                "distance from Yekaterinburg to Novosibirsk",
            ),
            (
                "distance from piter to Moscow",
                "distance from Saint Petersburg to Moscow",
            ),
        ] {
            assert_eq!(km(short), km(full), "{short}");
        }
        assert!(matches!(
            eval_query("time from msk to spb by car", &ctx()),
            Some(Value::Route(_))
        ));
        assert!(eval_query("distance from nyc to ldn", &ctx()).is_some());
        // A short name only stands for its own country's city.
        assert_eq!(
            one("distance from msk, US to Paris"),
            "error: unknown city 'msk, US'"
        );
        let st_louis = km("distance from St. Louis to Chicago");
        assert!((400.0..420.0).contains(&st_louis), "{st_louis}");
        for q in [
            "distance from St Louis to Chicago",
            "distance from st. louis to chicago",
        ] {
            assert_eq!(km(q), st_louis, "{q}");
        }
        // `Saint` and `St.` stand for each other when the name as written is no city's...
        let catharines = km("distance from St. Catharines to Toronto");
        assert!((40.0..60.0).contains(&catharines), "{catharines}");
        assert_eq!(km("distance from Saint Catharines to Toronto"), catharines);
        // ... and when it is, the city whose name is written wins: `Saint-Louis` is
        // Saint-Louis, Senegal, not St. Louis, US (only 1.1 times as populous)...
        let saint_louis = km("distance from Saint-Louis to Dakar");
        assert!((160.0..200.0).contains(&saint_louis), "{saint_louis}");
        assert_eq!(km("distance from Saint Louis to Dakar"), saint_louis);
        assert_eq!(km("distance from saint-louis to dakar"), saint_louis);
        // ... unless the namesake is at least ten times as populous: `St. Petersburg` is
        // Saint Petersburg, Russia (5.4 M), not St. Petersburg, Florida (0.26 M).
        let petersburg = km("distance from St. Petersburg to Moscow");
        assert!((600.0..660.0).contains(&petersburg), "{petersburg}");
        assert_eq!(km("distance from Saint Petersburg to Moscow"), petersburg);
        // A country's code after a comma picks among cities of one name, so the smaller of
        // two is reached too: Florida's St. Petersburg, Alabama's Birmingham.
        let florida = km("distance from St. Petersburg, US to Tampa");
        assert!((20.0..40.0).contains(&florida), "{florida}");
        assert_eq!(km("distance from st petersburg, usa to tampa"), florida);
        assert_eq!(
            km("distance from Saint Petersburg, RU to Moscow"),
            petersburg
        );
        let birmingham = km("distance from Birmingham to London");
        assert_eq!(km("distance from Birmingham, UK to London, GB"), birmingham);
        let alabama = km("distance between Birmingham, US and London");
        assert!((6850.0..7050.0).contains(&alabama), "{alabama}");
        assert!(matches!(
            eval_query("time from St. Petersburg, US to Tampa by car", &ctx()),
            Some(Value::Route(_))
        ));
        table(&[
            (
                "distance from Berlin, FR to Paris",
                "error: unknown city 'Berlin, FR'",
            ),
            (
                "time to Berlin, FR by car",
                "error: unknown city 'Berlin, FR'",
            ),
        ]);
        // A comma before no country's code still ends the phrase, as between arguments.
        let paris_berlin = km("distance from Paris to Berlin");
        assert_eq!(
            one_raw("max(distance from Paris to Berlin, 100 km)"),
            one_raw("distance from Paris to Berlin")
        );
        assert!(paris_berlin > 100.0);
        let xian = km("distance from Xi'an to Beijing");
        assert!((900.0..930.0).contains(&xian), "{xian}");
        assert_eq!(km("distance from Xi’an to Beijing"), xian);
        assert!(matches!(
            eval_query("time from St. Louis to Chicago by car", &ctx()),
            Some(Value::Route(_))
        ));
        // A dot or an apostrophe stays an error elsewhere, and names no variable. A dot no
        // letter follows is no part of the word: the error is the one it was on main.
        table(&[
            ("2 km.", "error: unexpected character '.'"),
            ("pi.", "error: unexpected character '.'"),
            ("pi. + 1", "error: unexpected character '.'"),
            ("(pi.)", "error: unexpected character '.'"),
            ("1 USD in EUR.", "error: unexpected character '.'"),
            ("x' + 1", "error: unexpected character '''"),
            ("St. = 3", "error: unexpected character '.'"),
            ("a.b = 3", "error: 'a.b' cannot be a variable"),
            ("St. Louis = 3", "error: unexpected 'Louis'"),
            ("o'clock = 3", "error: 'o'clock' cannot be a variable"),
        ]);
        // A Los Angeles alias of 7 words: no city's name is read from more than 5.
        table(&[
            (
                "time to El Pueblo del Rio de Nuestra Senora by car",
                "error: unknown city 'El Pueblo del Rio de Nuestra Senora'",
            ),
            (
                "distance from Paris to El Pueblo del Rio de Nuestra Senora",
                "error: unknown city 'El Pueblo del Rio de Nuestra Senora'",
            ),
        ]);
        table(&[
            (
                "distance from Paris to",
                "error: expected a city after 'to'",
            ),
            (
                "distance from Paris TO",
                "error: expected a city after 'to'",
            ),
            (
                "distance between Paris and",
                "error: expected a city after 'and'",
            ),
            (
                "time from Paris to by car",
                "error: expected a city after 'to'",
            ),
            (
                "distance from Paris to Berlin in",
                "error: expected a unit after 'in'",
            ),
            (
                "distance from Paris to Berlin to",
                "error: expected a unit after 'to'",
            ),
            (
                "distance from Paris to to mi",
                "error: expected a city after 'to'",
            ),
            (
                "distance from Paris to Nowhereville to mi",
                "error: unknown city 'Nowhereville'",
            ),
        ]);
    }

    /// A city distance is shown rounded as a trip's road distance is, in km and once
    /// converted to another length; Copy Raw Result keeps every digit, and arithmetic or any
    /// other conversion gives a plain quantity again.
    #[test]
    fn distances_are_rounded() {
        table(&[
            ("distance from Berlin to Barcelona", "1 500 km"),
            ("distance from Berlin to Barcelona in mi", "932 mi"),
            ("distance from Berlin to Barcelona to m", "1 500 319 m"),
            ("distance from St. Petersburg, US to Tampa", "29 km"),
            ("distance from St. Petersburg, US to Tampa in mi", "18 mi"),
            // Too large to write whole: as any number.
            (
                "distance from Berlin to Barcelona in nm",
                "1.500318713e15 nm",
            ),
            // Arithmetic, `to nearest` and parts drop the rounding.
            ("distance from Berlin to Barcelona * 2", "3000.637426 km"),
            ("distance from Berlin to Barcelona to nearest 10", "1500 km"),
            (
                "distance from Berlin to Barcelona in ft and in",
                "4922305 ft 5.874512928 in",
            ),
        ]);
        assert_eq!(
            one_raw("distance from Berlin to Barcelona"),
            "1500.31871321263 km"
        );
        assert_eq!(
            eval_query("distance from Berlin to Barcelona in mi", &ctx()).map(|v| format(&v)),
            Some("932 mi".into())
        );
        let km = km_unit();
        let shown = |number| format(&Value::Distance { number, unit: km });
        // One decimal below 10, by the distance rounded to it; a distance too small to show
        // so, as any number.
        assert_eq!(shown(4.24), "4.2 km");
        assert_eq!(shown(9.96), "10 km");
        assert_eq!(shown(0.0), "0.0 km");
        assert_eq!(shown(0.004), "0.004 km");
        assert_eq!(shown(1_050_893.2), "1 050 893 km");
    }

    /// [`ctx`] with the user in St. Petersburg, Florida.
    fn here() -> Context<'static> {
        ctx().with_here(Some((27.77, -82.68)))
    }

    /// [`run`] with the user in St. Petersburg, Florida.
    fn run_here(text: &str) -> Vec<String> {
        Sheet::eval(text, &here()).iter().map(show).collect()
    }

    /// `distance to B` is from the user's location, `distance from A` to it, and either
    /// converts and takes a country's code as the two-city form does. Without a location the
    /// line says so, and the context notes that it was needed.
    #[test]
    fn distances_from_here() {
        for (line, want) in [
            ("distance to Tampa", "29 km"),
            ("distance from Tampa", "29 km"),
            ("distance to Tampa in mi", "18 mi"),
            ("distance to Tampa as mi", "18 mi"),
            ("distance to Tampa to mi", "18 mi"),
            ("distance from Tampa in mi", "18 mi"),
            ("distance from tampa to mi", "18 mi"),
            ("distance to St. Petersburg, US", "0.1 km"),
            ("distance to Berlin", "7 982 km"),
            ("distance to Tampa * 2", "58.79105393 km"),
            ("distance from Paris to Berlin", "878 km"),
            (
                "distance to Nowhereville",
                "error: unknown city 'Nowhereville'",
            ),
            (
                "distance from Nowhereville",
                "error: unknown city 'Nowhereville'",
            ),
            (
                "distance to Nowhereville in mi",
                "error: unknown city 'Nowhereville'",
            ),
            ("distance to", "error: expected a city after 'to'"),
            ("distance from", "error: expected a city after 'from'"),
            (
                "distance to Tampa in usd",
                "error: cannot convert km to USD",
            ),
            // A pair whose second city is unknown keeps its error.
            (
                "distance from Tampa to Nowhereville",
                "error: unknown city 'Nowhereville'",
            ),
            (
                "distance from Tampa to to mi",
                "error: expected a city after 'to'",
            ),
            // Inside a call too.
            ("max(distance from Tampa to mi, 1 mi)", "18.26553364 mi"),
            // `to` and a conversion target, and no city: no such name, as it was.
            ("distance to mi", "error: unknown name 'distance'"),
            ("distance learning", "error: unexpected 'learning'"),
        ] {
            assert_eq!(run_here(line), [want], "{line}");
        }
        assert_eq!(
            eval_query("distance to Tampa in mi", &here()).map(|v| format(&v)),
            Some("18 mi".into())
        );
        assert!(eval_query("distance learning", &here()).is_none());
        // Where the user is not known.
        let ctx = ctx();
        assert!(!ctx.used().here);
        assert_eq!(Sheet::eval("distance from Paris to Berlin", &ctx).len(), 1);
        assert!(!ctx.used().here, "two cities need no location");
        for line in ["distance to Tampa", "distance from Tampa in mi"] {
            assert_eq!(run(line), ["error: location unknown"], "{line}");
            assert_eq!(eval_query(line, &ctx), None);
        }
        assert!(ctx.used().here);
    }

    /// With a variable `distance`, a line that read it before reads it still, error and all:
    /// `to` and a conversion target converts it (even a zone named as a city: `distance =
    /// now`, then `distance to Berlin` is the time there), and `from` and no city is what it
    /// was. Only a city no target names is the phrase.
    #[test]
    fn a_distance_variable_keeps_its_lines() {
        for (value, line) in [
            ("5 km", "distance to mi"),
            ("5 km", "distance in m"),
            ("5 km", "distance as ft"),
            ("5 km", "distance to nearest 1"),
            ("5 km", "distance to 2 decimals"),
            ("5 km", "distance to Berlin"),
            ("5 km", "distance to"),
            ("255", "distance to hex"),
            ("now", "distance to Berlin"),
            ("now", "distance in Tokyo"),
            ("3 days", "distance from now"),
            ("5 km", "distance * 2"),
        ] {
            let ours = run_here(&format!("distance = {value}\n{line}"));
            let theirs = run_here(&format!(
                "d = {value}\n{}",
                line.replacen("distance", "d", 1)
            ));
            assert_eq!(ours[1], theirs[1], "{value}: {line}");
        }
        assert_eq!(
            run_here("distance = now\ndistance to Berlin")[1],
            run_here("now to Berlin")[0]
        );
        // Tampa names a zone (New York's), Potsdam none.
        assert_eq!(
            run_here("distance = 5 km\ndistance to Tampa")[1],
            "error: cannot convert km to America/New_York"
        );
        assert_eq!(
            run_here("distance = 5 km\ndistance to Potsdam")[1],
            run_here("distance to Potsdam")[0]
        );
        assert!(run_here("distance to Potsdam")[0].ends_with(" km"));
    }

    /// The distance phrase converts, answers in search, reads an ambiguous name as its most
    /// populous city, and is a value in a sheet.
    #[test]
    fn distance_details() {
        let number = |shown: &str, unit: &str| {
            shown
                .strip_suffix(unit)
                .and_then(|n| n.parse::<f64>().ok())
                .unwrap_or_else(|| panic!("{shown}"))
        };
        let km = number(&one_raw("distance from Paris to Berlin"), " km");
        let mi = number(&one_raw("distance from Paris to Berlin in mi"), " mi");
        assert!((mi - km / 1.609_344).abs() < 1e-6, "{km} km, {mi} mi");
        assert_eq!(
            eval_query("distance from Paris to Berlin", &ctx()).map(|v| format(&v)),
            Some(one("distance from Paris to Berlin"))
        );
        // Birmingham, GB (not Alabama): about 163 km from London.
        let london = number(&one_raw("distance from Birmingham to London"), " km");
        assert!((150.0..175.0).contains(&london), "{london}");
        let lines = run_raw("d = distance from Paris to Berlin\nd in mi\nd * 2");
        assert_eq!(number(&lines[1], " mi"), mi);
        assert!(
            (number(&lines[2], " km") - 2.0 * km).abs() < 1e-9,
            "{}",
            lines[2]
        );
    }

    /// `x` and digits after a number are times the digits, unless a variable has that name.
    #[test]
    fn times_digits_or_a_variable() {
        assert_eq!(
            run("3x2\nx2 = 4\n3x2\n3 x2\n3x2.5\n3 x 2"),
            ["6", "x2 = 4", "12", "12", "7.5", "6"]
        );
        assert_eq!(
            eval_query("3x2", &ctx()).map(|v| format(&v)),
            Some("6".into())
        );
    }

    /// A thousands comma and a pace unit are only what is written together.
    #[test]
    fn written_together() {
        table(&[
            ("1,000", "1000"),
            ("1,000,000 + 1", "1000001"),
            ("1,234,567.5", "1234567.5"),
            ("1, 000", "error: unexpected ','"),
            ("1 ,000", "error: unexpected ','"),
            ("1 , 000", "error: unexpected ','"),
            ("1,000, 000", "error: unexpected ','"),
            // Inside parentheses a comma separates arguments.
            ("max(1,000, 2)", "2"),
            ("5 min/km", "5:00 min/km"),
            ("5:00 min/km in km/h", "12 km/h"),
            ("13:24 min/mile in mph", "4.47761194 mph"),
            ("300 s/km in min/km", "5:00 min/km"),
            (
                "5 min / km",
                "error: 'km' is a unit; put a number before it",
            ),
            (
                "5 min / mile",
                "error: 'mile' is a unit; put a number before it",
            ),
            ("5:00 min / km", "error: unexpected 'min'"),
            ("10 km / h", "10 km/h"),
            ("10 km/h", "10 km/h"),
        ]);
    }

    #[test]
    fn nearest_and_round_messages() {
        table(&[
            ("17 to nearest 5", "15"),
            ("(17) in nearest 5", "error: unknown unit 'nearest'"),
            ("17 km in nearest 5", "error: unknown unit 'nearest'"),
            ("(17) as nearest 5", "error: unknown unit 'nearest'"),
            ("17 to nearest 0", "error: the step must be positive"),
            ("17 to nearest", "error: expected a step after 'nearest'"),
            ("17 to nearest foo", "error: unknown step 'foo'"),
            ("today to nearest 5", "error: 'to nearest' needs a number"),
            (
                "round(17, 1.5)",
                "error: round needs a whole number of digits",
            ),
            (
                "round(17, 400)",
                "error: round needs a whole number of digits",
            ),
            (
                "round(17, 1, 2)",
                "error: round needs a value and a number of digits",
            ),
            (
                "round(17, 1 km)",
                "error: round needs a value and a number of digits",
            ),
            (
                "round()",
                "error: round needs a value and a number of digits",
            ),
            ("round(today, 1)", "error: round needs numbers"),
        ]);
    }

    /// `is … of what` and `at … for … compounded` are read where they stand; their words stay
    /// soft.
    #[test]
    fn phrase_words_where_they_stand() {
        table(&[
            ("20 is 10% of what", "200"),
            ("20 is (5 + 5)% of what", "200"),
            ("50 is what % of 200", "25%"),
            ("1000 at 5% for 10 years compounded annually", "1628.894627"),
            (
                "1000 at (2 + 3)% for 10 years compounded annually",
                "1628.894627",
            ),
            ("1000 at 5% for 10 years", "error: unexpected 'for'"),
            ("tomato at 50%", "#ff634780"),
        ]);
        // So are `from … to`, the colour verbs' second words and `transfer … at`: a word
        // past the `)` that closes the phrase's parentheses is not its.
        table(&[
            ("from (1700000000) to (1700003600)", "1 h"),
            ("(from 1700000000 to 1700003600)", "1 h"),
            ("lighten (#000) by (10%)", "#1a1a1a"),
            ("(from 1700000000) to 1700003600", "error: expected ')'"),
            ("(lighten red) by 10%", "error: expected ')'"),
            ("(mix red) and blue", "error: expected ')'"),
            ("(contrast red) on blue", "error: expected ')'"),
            ("(transfer 1 TB) at 100 Mbps", "error: expected ')'"),
        ]);
        // A `to` or `at` past the `)` leaves the word to its variable.
        assert_eq!(
            run("from = 100\n(from split 4) to hex\ntransfer = 100\n\
                 (transfer split 4) at 5% for 2 years compounded annually"),
            ["from = 100", "0x19", "transfer = 100", "27.5625"]
        );
        assert_eq!(
            run(
                "is = 2\nwhat = 3\nat = 4\nfor = 5\ncompounded = 6\nis * what + at * for + compounded"
            ),
            [
                "is = 2",
                "what = 3",
                "at = 4",
                "for = 5",
                "compounded = 6",
                "32"
            ]
        );
        // A `compounded` in other parentheses does not make `at` the interest phrase.
        assert_eq!(
            run("compounded = 2\nat = 3\n2 at + (compounded)"),
            ["compounded = 2", "at = 3", "8"]
        );
    }

    /// The rows of the review that had no test.
    #[test]
    fn review_coverage_rows() {
        table(&[
            ("-20% off 80", "96"),
            ("1 month ago", "Mon, 19 Oct 2026"),
            ("workdays in 9999", "error: date out of range"),
            ("workdays in december 9999", "error: date out of range"),
            ("workdays in december 99999", "error: unexpected '99999'"),
        ]);
        assert_eq!(
            run("1/3 as fraction\nprev\nprev * 3\n1.5e6 as sci\nprev\nprev + 1"),
            ["1/3", "1/3", "1", "1.5e6", "1.5e6", "1500001"]
        );
        // `ago` and `from` after a duration are the phrase: no variable can stand there (a
        // name after a unit does not multiply); everywhere else the variable is read.
        assert_eq!(
            run("ago = 3\n2 days ago\nago * 2\n5 ago\n1 + ago"),
            ["ago = 3", "Tue, 17 Nov 2026", "6", "15", "4"]
        );
        assert_eq!(
            run("from = 3\n2 days from now\nfrom * 2\n2 from"),
            ["from = 3", "Sat, 21 Nov 2026, 17:42 MSK", "6", "6"]
        );
    }

    /// Units at a resolution, and their messages.
    #[test]
    fn screen_unit_messages() {
        table(&[
            ("16 px in rem at 96 ppi", "1 rem"),
            ("2 rem in px at 72 dpi", "32 px"),
            (
                "96 px in in at 0 ppi",
                "error: the resolution must be positive",
            ),
            ("96 px in in at -1 ppi", "error: unexpected 'at'"),
            (
                "96 px in in",
                "error: px needs a resolution: add 'at 96 ppi'",
            ),
            ("96 px in in at 96 ppi", "1 in"),
            (
                "5 kg in g at 96 ppi",
                "error: a resolution only applies between px and a length",
            ),
            // `pt` is the pint, as it was.
            ("1 pt in ml", "473.176473 ml"),
            ("12 pt in px", "error: cannot convert pt to px"),
        ]);
    }

    /// Square and cubic inches before a conversion.
    #[test]
    fn square_inches_before_a_conversion() {
        table(&[
            ("2 sq in in cm2", "12.9032 cm2"),
            ("2 sq in cm2", "12.9032 cm2"),
            ("2 sq in cm", "error: cannot convert sq in to cm"),
            ("2 square in cm", "error: cannot convert sq in to cm"),
            ("1 cu in in ml", "16.387064 ml"),
            ("1 cu in ml", "16.387064 ml"),
        ]);
        assert_eq!(
            run("sq = 3\n2 sq in cm"),
            ["sq = 3", "error: cannot convert a plain number to cm"]
        );
    }

    /// The form of a colour written in hex survives a variable and `prev` in an operation;
    /// alone it still shows as `rgb()`.
    #[test]
    fn a_hex_colour_keeps_its_form_through_a_variable() {
        assert_eq!(
            run("c = #44faae\nc\ndarken c by 10%\nmix c and blue\n#44faae\nlighten prev by 0%"),
            [
                "c = rgb(68, 250, 174)",
                "rgb(68, 250, 174)",
                "#12f998",
                "#227dd7",
                "rgb(68, 250, 174)",
                "#44faae"
            ]
        );
        assert_eq!(
            run("c = rgb(68, 250, 174)\ndarken c by 10%\nd = #44faae in hsl\ndarken d by 10%"),
            [
                "c = #44faae",
                "#12f998",
                "d = hsl(154.9, 94.8%, 62.4%)",
                "hsl(154.9, 94.8%, 52.4%)"
            ]
        );
    }

    /// A phrase or colour operation without its operands, or parts without their first unit,
    /// which the parser never makes: an error, not a panic.
    #[test]
    fn an_expression_short_of_operands_is_an_error() {
        use parser::{ColorOp, Phrase, Target};
        let eval = |e: &Expr| eval::eval(&Env::default(), &ctx(), e);
        assert_eq!(
            eval(&Expr::Phrase(Phrase::Off, vec![])),
            Err("'off' is missing a value".into())
        );
        assert_eq!(
            eval(&Expr::ColorOp(ColorOp::Mix, vec![])),
            Err("mix is missing a value".into())
        );
        let parts = Target::Mixed(Parts::Units([None, None, None]));
        let one = Box::new(Expr::Lit(Value::plain(1.0)));
        assert_eq!(
            eval(&Expr::Convert(one, parts)),
            Err("expected a unit".into())
        );
    }

    /// Contrast reads a translucent colour over what is under it.
    #[test]
    fn contrast_composites_alpha() {
        table(&[
            ("contrast #ffffff on #000000", "21:1 AAA"),
            // Half-white over black is mid grey.
            ("contrast #ffffff80 on black", "5.3:1 AA"),
            // A translucent background lies over white.
            ("contrast white on #00000080", "4:1 AA Large"),
            ("contrast #ffffff00 on black", "1:1 Fail"),
        ]);
    }
}
