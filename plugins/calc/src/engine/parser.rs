//! Pratt parser: tokens to an expression tree.
//!
//! Binding powers, loosest first: `in`/`to`/`as` and `is` (1), `+ -` (2), `* / mod of`, an
//! implied `*` and the percentage phrases (`20% off 80`, `100 split 4`, `$1000 at 5% for …`)
//! (4), unary minus (6), a function's argument written without parentheses, each operand of
//! a colour verb (`invert X`, `mix X and Y`) and `at` before a percentage (`tomato at 50%`)
//! (7), `^` and the words `power` and `to the power of` (8, right-associative). A postfix
//! `%` or `!`, a unit and a multiplier directly after a number literal bind tighter than any
//! operator, and so do the words of a date (`31 dec 2026`) or a clock time (`5pm London`).
//! `days until <expr>` and `days since <expr>` take the sum after it (`+ -` and tighter), and
//! so do `in` before a duration (`monday in 3 weeks` adds it) and `to` between two clock
//! times (`10pm to 2am`); `from` after a duration takes what binds tighter than `+ -` (`3
//! days from now`). A city phrase reads its cities' names from the words after it, up to the
//! end or a conversion (`in mi`) or a mode (`by car`), and is one value: `distance from A to
//! B` and `distance between A and B`; the travel times `time from A to B by car` (`by bike`,
//! `by bicycle`, `on foot`, `walking`), `time between A and B …`, `time to B …` from the
//! user's location, and the same after `driving`, `cycling` or `walking` with the mode left
//! out (`driving time to B`). `from A to B` alone is the time between two dates or unix times.
//! The phrase, date, city and colour words are soft: they are a phrase only where the words
//! around them make one, and a variable of the same name everywhere else. A number with a
//! unit directly followed by another is their sum (`1 h 30 min`, `6 ft 2 in`), one value.

use super::color::{self, Form};
use super::currency;
use super::lexer::Tok;
use super::places;
use super::time::{self, Current, Which};
use super::units::{self, Dim, Unit};
use super::zones::{self, ZoneId};
use super::{Base, Parts, Value};

/// The deepest expression tree that is evaluated, and the deepest the parser recurses.
/// Every node counts: operators, `%`, unary minus, calls and `in` conversions; parentheses
/// only group. A long chain such as `1+1+1+…` is a deep tree.
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Func {
    Sqrt,
    Abs,
    Round,
    Floor,
    Ceil,
    Ln,
    Log,
    Sin,
    Cos,
    Tan,
    /// The real cube root, sign kept; also written `cube root of 27`.
    Cbrt,
    Log2,
    Exp,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Asinh,
    Acosh,
    Atanh,
    Cot,
    Sec,
    Csc,
}

/// The names and the functions they stand for, in one table.
const FUNCS: [(&str, Func); 25] = [
    ("sqrt", Func::Sqrt),
    ("abs", Func::Abs),
    ("round", Func::Round),
    ("floor", Func::Floor),
    ("ceil", Func::Ceil),
    ("ln", Func::Ln),
    ("log", Func::Log),
    ("sin", Func::Sin),
    ("cos", Func::Cos),
    ("tan", Func::Tan),
    ("cbrt", Func::Cbrt),
    ("log2", Func::Log2),
    ("exp", Func::Exp),
    ("asin", Func::Asin),
    ("acos", Func::Acos),
    ("atan", Func::Atan),
    ("sinh", Func::Sinh),
    ("cosh", Func::Cosh),
    ("tanh", Func::Tanh),
    ("asinh", Func::Asinh),
    ("acosh", Func::Acosh),
    ("atanh", Func::Atanh),
    ("cot", Func::Cot),
    ("sec", Func::Sec),
    ("csc", Func::Csc),
];

/// How many entries at the head of `FUNCS` are the original, reserved family.
const OLD_FUNCS: usize = 10;

/// Functions of several values: `max(3, 5, 4)`, `round(23.456, 1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FuncN {
    Min,
    Max,
    Sum,
    Avg,
    Gcd,
    Lcm,
    Round,
}

impl FuncN {
    pub fn lookup(name: &str) -> Option<FuncN> {
        Some(match name {
            "min" => FuncN::Min,
            "max" => FuncN::Max,
            "sum" => FuncN::Sum,
            "avg" | "average" | "mean" => FuncN::Avg,
            "gcd" => FuncN::Gcd,
            "lcm" => FuncN::Lcm,
            "round" => FuncN::Round,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            FuncN::Min => "min",
            FuncN::Max => "max",
            FuncN::Sum => "sum",
            FuncN::Avg => "avg",
            FuncN::Gcd => "gcd",
            FuncN::Lcm => "lcm",
            FuncN::Round => "round",
        }
    }
}

impl Func {
    pub fn lookup(name: &str) -> Option<Func> {
        FUNCS.iter().find(|(n, _)| *n == name).map(|&(_, f)| f)
    }

    /// The first ten names are reserved (no variable of that name); the rest are soft: a
    /// function only before `(`, and a variable of that name wins everywhere else.
    pub fn reserved(name: &str) -> bool {
        FUNCS[..OLD_FUNCS].iter().any(|(n, _)| *n == name)
    }

    pub fn name(self) -> &'static str {
        FUNCS
            .iter()
            .find(|&&(_, f)| f == self)
            .map(|&(n, _)| n)
            .expect("every function is in the table")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    /// A number, with its unit when it was written `5 km`.
    Lit(Value),
    /// A variable, `prev`/`ans`, or a constant; resolved at evaluation time.
    Name(String),
    Neg(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
    /// `15%`: a fraction on its own, a share of the left side after `+`/`-`.
    Percent(Box<Expr>),
    /// `5!`.
    Factorial(Box<Expr>),
    /// The name in `2x` or `2pi`, multiplied by the number or `)` before it: a variable or
    /// `pi`; any other word there is unexpected, as it was before (`5 apples`).
    Juxtaposed(String),
    /// `15% of 80`.
    Of(Box<Expr>, Box<Expr>),
    Call(Func, Box<Expr>),
    /// `max(3, 5)`, `round(23.456, 1)`.
    CallN(FuncN, Vec<Expr>),
    /// `3.3 to nearest quarter`: the value rounded to a multiple of the step.
    Nearest(Box<Expr>, f64),
    /// A percentage phrase and its operands, in the order written (see [`Phrase`]).
    Phrase(Phrase, Vec<Expr>),
    /// A literal written `0xff`, `0b1010` or `0o17`.
    Radix(f64),
    /// `5 km in mi`, `255 in hex`.
    Convert(Box<Expr>, Target),
    /// `17:42`, `5pm London`: today at that wall time, in the zone or the user's.
    Clock {
        hour: u8,
        minute: u8,
        zone: Option<ZoneId>,
    },
    /// `31 dec`, `dec 31 2027`: midnight in the user's zone; no year is this year.
    Date {
        day: u8,
        month: u8,
        year: Option<i32>,
    },
    /// `days until 31 dec`.
    Until(Unit, Box<Expr>),
    /// `days since 1 march`.
    Since(Unit, Box<Expr>),
    /// `days left in this month`.
    Left(Unit, Current),
    /// `workdays in 2026`, `workdays in december`: a year, or a month (of this year when
    /// none is written).
    WorkdaysIn {
        month: Option<u8>,
        year: Option<i32>,
    },
    /// `week 44 2026`: an ISO week, of this year when none is written.
    Week {
        week: u8,
        year: Option<i32>,
    },
    /// `next friday`, `last monday` (`0` is Monday); a weekday alone is a name.
    Weekday(u8, Which),
    /// `in 3 days`, `35 days ago`: a duration after or before today (a day or longer) or
    /// now (shorter).
    Relative {
        duration: Box<Expr>,
        ago: bool,
    },
    /// `10pm to 2am`, `from 1700000000 to 1700003600`: the time from one to the other.
    Interval(Box<Expr>, Box<Expr>),
    /// `monday in 3 weeks`: a moment and the duration after it. Anything else before `in`
    /// and a duration is the conversion it was (`60 min in 1 h` is no sum).
    Later(Box<Expr>, Box<Expr>),
    /// `time diff Paris`: the zone's UTC offset less the user's.
    ZoneDiff(ZoneId),
    /// `2024-03-15T14:30:00Z`: unix seconds, or with no offset written (`local`) the wall
    /// time read as UTC, which is the user's local time.
    Stamp {
        seconds: i64,
        local: bool,
    },
    /// `rgb(255, 136, 0)`, `hsl(32 100% 50% / 0.5)`: three values (four for `cmyk`) and an
    /// optional alpha.
    ColorCall {
        func: ColorFn,
        args: Vec<Expr>,
        alpha: Option<Box<Expr>>,
    },
    /// An operation on colours and its operands, in the order written (see [`ColorOp`]).
    ColorOp(ColorOp, Vec<Expr>),
    /// `distance from Paris to Berlin`: the great-circle distance between two places
    /// (latitude, longitude), in km.
    Distance((f64, f64), (f64, f64)),
    /// `time from Paris to Berlin by car`: a trip whose travel time search fetches.
    Route(places::Route),
}

/// The phrases that end a route and say how it is travelled.
const MODES: [(&[&str], places::Mode); 5] = [
    (&["by", "car"], places::Mode::Car),
    (&["by", "bike"], places::Mode::Bike),
    (&["by", "bicycle"], places::Mode::Bike),
    (&["on", "foot"], places::Mode::Foot),
    (&["walking"], places::Mode::Foot),
];

/// Whether `words` hold `phrase` from index `at`, in any case.
fn phrase_at(words: &[String], at: usize, phrase: &[&str]) -> bool {
    words.get(at..at + phrase.len()).is_some_and(|run| {
        run.iter()
            .zip(phrase)
            .all(|(w, p)| w.eq_ignore_ascii_case(p))
    })
}

/// An operation on colours; each variant names its operands in [`Expr::ColorOp`], in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorOp {
    /// `tomato at 50%`: colour, percentage (the alpha).
    At,
    /// `lighten #12f999 by 10%`: colour, percentage (added to the HSL lightness).
    Lighten,
    /// `darken … by …`: colour, percentage.
    Darken,
    /// `saturate … by …`: colour, percentage (added to the HSL saturation).
    Saturate,
    /// `desaturate … by …`: colour, percentage.
    Desaturate,
    /// `invert #12f999`: colour.
    Invert,
    /// `complementary rebeccapurple`: colour.
    Complement,
    /// `mix [30%] red and blue`: the optional share of the first colour, colour, colour.
    Mix,
    /// `contrast #fff on black`: colour, colour.
    Contrast,
    /// `hue of …`, `saturation of …`, `lightness of …`, `alpha of …`: colour.
    Hue,
    Saturation,
    Lightness,
    Alpha,
}

impl ColorOp {
    /// The operation's word, for messages and for the variable a component word may name.
    pub fn word(self) -> &'static str {
        match self {
            ColorOp::At => "'at'",
            ColorOp::Lighten => "lighten",
            ColorOp::Darken => "darken",
            ColorOp::Saturate => "saturate",
            ColorOp::Desaturate => "desaturate",
            ColorOp::Invert => "invert",
            ColorOp::Complement => "complementary",
            ColorOp::Mix => "mix",
            ColorOp::Contrast => "contrast",
            ColorOp::Hue => "hue",
            ColorOp::Saturation => "saturation",
            ColorOp::Lightness => "lightness",
            ColorOp::Alpha => "alpha",
        }
    }
}

/// A percentage phrase; each variant names its operands in [`Expr::Phrase`], in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phrase {
    /// `20% off 80`: percentage, value.
    Off,
    /// `10% on 200`: percentage, value.
    On,
    /// `15% tip on $80`: percentage, value.
    Tip,
    /// `750 m as % of 3 km`: value, whole.
    AsPercentOf,
    /// `50 is what % of 200`: value, whole.
    WhatPercentOf,
    /// `1/8 is what %`: value.
    WhatPercent,
    /// `20 is 10% of what`: value, percentage.
    OfWhat,
    /// `20% vat in 120`: percentage, gross amount.
    Vat,
    /// `15% decrease from 813`: percentage, value.
    Decrease,
    /// `15% increase from 813`: percentage, value.
    Increase,
    /// `100 split 4`: value, number of parts.
    Split,
    /// `$1000 at 5% for 10 years compounded annually`: principal, rate, duration.
    Compound(Period),
}

impl Phrase {
    /// The phrase's words, for messages.
    pub fn word(self) -> &'static str {
        match self {
            Phrase::Off => "off",
            Phrase::On => "on",
            Phrase::Tip => "tip on",
            Phrase::AsPercentOf => "as % of",
            Phrase::WhatPercentOf => "is what % of",
            Phrase::WhatPercent => "is what %",
            Phrase::OfWhat => "of what",
            Phrase::Vat => "vat in",
            Phrase::Decrease => "decrease from",
            Phrase::Increase => "increase from",
            Phrase::Split => "split",
            Phrase::Compound(_) => "at",
        }
    }
}

/// How often interest is compounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Annually,
    Quarterly,
    Monthly,
    Weekly,
    Daily,
}

impl Period {
    fn lookup(word: &str) -> Option<Period> {
        Some(match word {
            "annually" => Period::Annually,
            "quarterly" => Period::Quarterly,
            "monthly" => Period::Monthly,
            "weekly" => Period::Weekly,
            "daily" => Period::Daily,
            _ => return None,
        })
    }

    /// How many times a year.
    pub fn per_year(self) -> f64 {
        match self {
            Period::Annually => 1.0,
            Period::Quarterly => 4.0,
            Period::Monthly => 12.0,
            Period::Weekly => 52.0,
            Period::Daily => 365.0,
        }
    }
}

/// The phrases of a percentage and a value joined by words (`20% off 80`), with their words.
const PERCENT_PHRASES: [(&[&str], Phrase); 6] = [
    (&["off"], Phrase::Off),
    (&["on"], Phrase::On),
    (&["tip", "on"], Phrase::Tip),
    (&["vat", "in"], Phrase::Vat),
    (&["decrease", "from"], Phrase::Decrease),
    (&["increase", "from"], Phrase::Increase),
];

/// A colour function; `rgba` and `hsla` are `rgb` and `hsl`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorFn {
    Rgb,
    Hsl,
    Hwb,
    Lab,
    Lch,
    Oklab,
    Oklch,
    Cmyk,
}

impl ColorFn {
    fn lookup(name: &str) -> Option<ColorFn> {
        Some(match name {
            "rgb" | "rgba" => ColorFn::Rgb,
            "hsl" | "hsla" => ColorFn::Hsl,
            "hwb" => ColorFn::Hwb,
            "lab" => ColorFn::Lab,
            "lch" => ColorFn::Lch,
            "oklab" => ColorFn::Oklab,
            "oklch" => ColorFn::Oklch,
            "cmyk" => ColorFn::Cmyk,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            ColorFn::Rgb => "rgb",
            ColorFn::Hsl => "hsl",
            ColorFn::Hwb => "hwb",
            ColorFn::Lab => "lab",
            ColorFn::Lch => "lch",
            ColorFn::Oklab => "oklab",
            ColorFn::Oklch => "oklch",
            ColorFn::Cmyk => "cmyk",
        }
    }

    /// The values before the alpha: four for `cmyk`, three for the others.
    pub fn arity(self) -> usize {
        if self == ColorFn::Cmyk { 4 } else { 3 }
    }
}

/// The factor a multiplier word (`million`) stands for.
fn multiplier_word(word: &str) -> Option<f64> {
    units::MULTIPLIER_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, factor)| *factor)
}

/// What `in` / `to` / `as` converts to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Target {
    Unit(Unit),
    /// A unit at a resolution in pixels per inch (`in px at 96 ppi`).
    UnitAt(Unit, f64),
    /// A base, or `None` for `decimal`.
    Base(Option<Base>),
    /// The same instant in another zone.
    Zone(ZoneId),
    /// A plain number read as unix seconds.
    Date,
    /// A moment as unix seconds.
    Unix,
    /// A colour written in another form (`hex` is [`Target::Base`], which a colour reads
    /// as its hex form).
    Color(Form),
    /// `as %`: a plain number shown as a percentage.
    Percent,
    /// `as fraction` / `as mixed` (`1 3/4`), `as improper` (`7/4`).
    Fraction {
        improper: bool,
    },
    /// `as sci`, `in scientific`.
    Sci,
    /// `to mixed`, `to timespan` (a duration in parts, or a plain number as a mixed
    /// fraction) and `in h and min`.
    Mixed(Parts),
}

/// The targets named by a keyword, which come before units and zones.
const TARGET_WORDS: [(&str, Target); 23] = [
    ("hex", Target::Base(Some(Base::HEX))),
    ("bin", Target::Base(Some(Base::BIN))),
    ("oct", Target::Base(Some(Base::OCT))),
    ("hexadecimal", Target::Base(Some(Base::HEX))),
    ("binary", Target::Base(Some(Base::BIN))),
    ("octal", Target::Base(Some(Base::OCT))),
    ("decimal", Target::Base(None)),
    ("date", Target::Date),
    ("unix", Target::Unix),
    ("rgb", Target::Color(Form::Rgb)),
    ("hsl", Target::Color(Form::Hsl)),
    ("hwb", Target::Color(Form::Hwb)),
    ("lab", Target::Color(Form::Lab)),
    ("lch", Target::Color(Form::Lch)),
    ("oklab", Target::Color(Form::Oklab)),
    ("oklch", Target::Color(Form::Oklch)),
    ("cmyk", Target::Color(Form::Cmyk)),
    ("fraction", Target::Fraction { improper: false }),
    ("mixed", Target::Mixed(Parts::Auto)),
    ("timespan", Target::Mixed(Parts::Auto)),
    ("improper", Target::Fraction { improper: true }),
    ("sci", Target::Sci),
    ("scientific", Target::Sci),
];

/// The keyword of a colour form, for messages: `hex`, `rgb`, `hsl`, `oklch`, ….
pub fn form_word(form: Form) -> &'static str {
    match form {
        Form::Hex => "hex",
        Form::Rgb => "rgb",
        Form::Hsl => "hsl",
        Form::Hwb => "hwb",
        Form::Lab => "lab",
        Form::Lch => "lch",
        Form::Oklab => "oklab",
        Form::Oklch => "oklch",
        Form::Cmyk => "cmyk",
    }
}

/// The target a keyword names (`hex`, `decimal`, `date`).
fn target_word(word: &str) -> Option<Target> {
    TARGET_WORDS
        .iter()
        .find(|(w, _)| *w == word)
        .map(|(_, target)| *target)
}

/// The name of a base target, for messages: `hex`, `bin`, `oct`, `decimal` or `base 36`.
pub fn base_word(base: Option<Base>) -> String {
    match (
        base,
        TARGET_WORDS.iter().find(|(_, t)| *t == Target::Base(base)),
    ) {
        (_, Some((word, _))) => (*word).into(),
        (Some(Base(radix)), None) => format!("base {radix}"),
        (None, None) => "decimal".into(),
    }
}

/// `base 36` at the start of `toks`: the target and its two tokens, an error for a base
/// outside 2–36 or a missing number, or `None` when the first word is not `base`.
fn base_target(toks: &[Tok]) -> Option<Result<(Target, usize), String>> {
    if !matches!(toks.first(), Some(Tok::Ident(w)) if w == "base") {
        return None;
    }
    Some(match toks.get(1) {
        Some(Tok::Num(n, text))
            if !is_radix(text) && n.fract() == 0.0 && (2.0..=36.0).contains(n) =>
        {
            Ok((Target::Base(Some(Base(*n as u32))), 2))
        }
        Some(Tok::Num(..)) => Err("base must be 2 to 36".into()),
        _ => Err("expected a number after 'base'".into()),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Assign(String, Expr),
    Expr(Expr),
}

/// Words that mean something to the parser and so cannot name a variable.
fn reserved(name: &str) -> Option<String> {
    if units::reserved(name) {
        Some(format!("'{name}' is a unit name and cannot be a variable"))
    } else if Func::reserved(name) {
        Some(format!(
            "'{name}' is a function name and cannot be a variable"
        ))
    } else if matches!(
        name,
        "pi" | "e" | "prev" | "ans" | "of" | "mod" | "to" | "until"
    ) {
        Some(format!("'{name}' is reserved and cannot be a variable"))
    } else if name.contains(['.', '\'', '’']) {
        // A word of a city's name (`St.`, `Xi'an`).
        Some(format!("'{name}' cannot be a variable"))
    } else {
        None
    }
}

/// Parses one line's tokens, where no variable is known (search): see [`parse_with`].
pub fn parse(toks: Vec<Tok>) -> Result<Stmt, String> {
    parse_with(toks, &|_| false)
}

/// Parses one line's tokens: an assignment `name = expr`, or an expression. `is_var` says
/// whether a variable has a name, for the few words the tokens are read by before any
/// evaluation (`3x2`, `2 sq in cm`): a variable wins there as it does everywhere else.
pub fn parse_with(toks: Vec<Tok>, is_var: &dyn Fn(&str) -> bool) -> Result<Stmt, String> {
    let toks = split_inch_conversion(merge_compound_units(split_times(toks, is_var), is_var));
    let mut p = Parser {
        toks: &toks,
        pos: 0,
        depth: 0,
    };
    let assign = match (toks.first(), toks.get(1)) {
        (Some(Tok::Ident(name)), Some(Tok::Assign)) => {
            if let Some(why) = reserved(name) {
                return Err(why);
            }
            p.pos = 2;
            Some(name.clone())
        }
        _ => None,
    };
    let (expr, _) = p.expr(0)?;
    if let Some(tok) = p.peek() {
        return Err(format!("unexpected '{}'", tok.describe()));
    }
    Ok(match assign {
        Some(name) => Stmt::Assign(name, expr),
        None => Stmt::Expr(expr),
    })
}

/// `3x4`: the lexer reads `x4` as one word; after a number it is `x` and the number (`3x4.5`
/// too), so that `x` stands between two numbers and multiplies them. A variable of that name
/// (`is_var`) wins where the line can read it: `x2 = 4` then `3x2` is 12. Before a fraction
/// (`3x4.5`) no variable can stand, and it is the product.
fn split_times(toks: Vec<Tok>, is_var: &dyn Fn(&str) -> bool) -> Vec<Tok> {
    let mut out = Vec::with_capacity(toks.len() + 1);
    let mut i = 0;
    while i < toks.len() {
        if matches!(out.last(), Some(Tok::Num(..)))
            && let Tok::Ident(word) = &toks[i]
            && let Some(digits) = word.strip_prefix('x')
            && all_digits(digits)
        {
            let fraction = match toks.get(i + 1) {
                Some(Tok::Num(_, text)) if text.starts_with('.') => Some(text.as_str()),
                _ => None,
            };
            if fraction.is_none() && is_var(word) {
                out.push(toks[i].clone());
                i += 1;
                continue;
            }
            let text = format!("{digits}{}", fraction.unwrap_or(""));
            if let Ok(number) = text.parse::<f64>()
                && number.is_finite()
            {
                out.push(Tok::Ident("x".into()));
                out.push(Tok::Num(number, text));
                i += if fraction.is_some() { 2 } else { 1 };
                continue;
            }
        }
        out.push(toks[i].clone());
        i += 1;
    }
    out
}

/// `km / h` and `m/s` are speed units: `Ident(a) Slash Ident(b)` becomes `Ident("a/b")` when
/// that is a unit. `10 km / 500 m` stays a ratio, and so does `5 min / km`: a pace is one
/// unit only when written together (`5 min/km`, which the lexer reads). `sq ft`, `square
/// meters`, `cu ft` and `cubic inches` are the area or volume unit of the length, after a
/// number, a multiplier or a conversion word only. Before `in <unit>` (`2 sq in cm`) it is
/// the square or cubic inch and the conversion, unless a variable has the word's name, which
/// stays one there (`square in cm`, `2 square in cm`).
fn merge_compound_units(toks: Vec<Tok>, is_var: &dyn Fn(&str) -> bool) -> Vec<Tok> {
    let mut out: Vec<Tok> = Vec::with_capacity(toks.len());
    let mut i = 0;
    while i < toks.len() {
        if let [Tok::Ident(a), Tok::Slash, Tok::Ident(b)] = &toks[i..toks.len().min(i + 3)] {
            let joined = format!("{a}/{b}");
            if units::lookup(&joined).is_some_and(|u| u.dim != Dim::Pace) {
                out.push(Tok::Ident(joined));
                i += 3;
                continue;
            }
        }
        if let [Tok::Ident(word), Tok::Ident(length)] = &toks[i..toks.len().min(i + 2)]
            && let Some(name) = power_of_length(word, length)
            && match out.last() {
                Some(Tok::Num(..)) => true,
                Some(Tok::Ident(w)) => {
                    matches!(w.as_str(), "in" | "to" | "as") || multiplier_word(w).is_some()
                }
                _ => false,
            }
        {
            let converts = length == "in" && conversion_word_before(toks.get(i + 2));
            if converts && is_var(word) {
                out.push(toks[i].clone());
                i += 1;
                continue;
            }
            out.push(Tok::Ident(name));
            if converts {
                out.push(Tok::Ident("in".into()));
            }
            i += 2;
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    out
}

/// Whether `tok`, after an `in`, is a unit that makes the `in` a conversion word
/// (`2 square in cm` with a variable `square`), as in [`split_inch_conversion`].
fn conversion_word_before(tok: Option<&Tok>) -> bool {
    matches!(tok, Some(Tok::Ident(u)) if u != "in" && units::lookup(u).is_some())
}

/// The name of the area (`sq`, `square`) or volume (`cu`, `cubic`) unit of a length:
/// `sq ft`, `cu in` for the imperial ones that have such a name, `m2`, `cm3` otherwise.
fn power_of_length(word: &str, length: &str) -> Option<String> {
    let (short, power) = match word {
        "sq" | "square" => ("sq", 2),
        "cu" | "cubic" => ("cu", 3),
        _ => return None,
    };
    let length = units::lookup(length).filter(|u| u.dim == Dim::Length)?;
    [
        format!("{short} {}", length.name),
        format!("{}{power}", length.name),
    ]
    .into_iter()
    .find(|name| units::lookup(name).is_some())
}

/// `12 in cm` means inches converted to centimetres, since a plain number cannot be converted.
/// Rewrite it to `12 in in cm` (inch, then the `in` operator) so the parser needs no special
/// case and `2 * 12 in cm` groups like `2 * 12 km in m`. Not after a soft function's name:
/// `asin 1 in deg` converts the result (see `Parser::name`); after an old one the number
/// stays inches, as it was (`abs 12 in cm` is 30.48 cm).
fn split_inch_conversion(toks: Vec<Tok>) -> Vec<Tok> {
    let mut out = Vec::with_capacity(toks.len() + 1);
    for tok in toks {
        let after_inch = match out.as_slice() {
            [.., Tok::Ident(f), Tok::Num(..), Tok::Ident(_)]
                if Func::lookup(f).is_some()
                    && !Func::reserved(f)
                    && units::lookup(f).is_none() =>
            {
                false
            }
            [.., Tok::Num(..), Tok::Ident(w)] => w == "in",
            _ => false,
        };
        if after_inch && matches!(&tok, Tok::Ident(u) if u != "in" && units::lookup(u).is_some()) {
            out.push(Tok::Ident("in".into()));
        }
        out.push(tok);
    }
    out
}

struct Parser<'a> {
    toks: &'a [Tok],
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn bump(&mut self) -> Option<Tok> {
        let tok = self.toks.get(self.pos).cloned();
        self.pos += 1;
        tok
    }

    /// Runs `f` one nesting level deeper, failing past [`MAX_DEPTH`].
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if self.depth >= MAX_DEPTH {
            return Err("too deeply nested".into());
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    /// Parses an expression and returns it with the depth of its tree.
    fn expr(&mut self, min_bp: u8) -> Result<(Expr, usize), String> {
        let (lhs, depth) = self.prefix()?;
        self.operators(lhs, depth, min_bp)
    }

    /// The operator at the cursor after `lhs`: its binding powers, what it is, and how many
    /// tokens it takes (none for an implied `*` before a `(`).
    fn infix(&self, lhs: &Expr) -> Option<(u8, u8, Infix, usize)> {
        let op = |lbp, rbp, op| Some((lbp, rbp, Infix::Op(op), 1));
        if let Some((phrase, len)) = self.percent_phrase(lhs) {
            return Some((4, 5, Infix::Phrase(phrase), len));
        }
        match self.peek()? {
            Tok::Plus => op(2, 3, Op::Add),
            Tok::Minus => op(2, 3, Op::Sub),
            Tok::Star => op(4, 5, Op::Mul),
            Tok::Slash => op(4, 5, Op::Div),
            Tok::Caret => op(8, 8, Op::Pow),
            // `2(3+4)`, `(1+2)(3+4)`.
            Tok::LParen if self.after_factor() => Some((4, 5, Infix::Op(Op::Mul), 0)),
            Tok::Ident(w) => match w.as_str() {
                "mod" => op(4, 5, Op::Mod),
                "of" => Some((4, 5, Infix::Of, 1)),
                "power" => op(8, 8, Op::Pow),
                "to" if self.words_at(1, &["the", "power", "of"]) => {
                    Some((8, 8, Infix::Op(Op::Pow), 4))
                }
                "in" | "to" | "as" => Some((1, 2, Infix::Convert, 1)),
                "split" if self.value_at(1) => Some((4, 5, Infix::Phrase(Phrase::Split), 1)),
                // `50 is what % of 200`, `1/8 is what %`, `20 is 10% of what`: the share
                // ends at the first `of` after `is`, which must be `of what`.
                "is" if (self.words_at(1, &["what"])
                    && self.toks.get(self.pos + 2) == Some(&Tok::Percent))
                    || self
                        .word_ahead(1, "of")
                        .is_some_and(|of| self.words_at(of + 1 - self.pos, &["what"])) =>
                {
                    Some((1, 2, Infix::Is, 1))
                }
                // `$1000 at 5% for 10 years compounded annually`.
                "at" if self
                    .word_ahead(1, "for")
                    .is_some_and(|f| self.word_ahead(f + 1 - self.pos, "compounded").is_some()) =>
                {
                    Some((4, 5, Infix::At, 1))
                }
                // `tomato at 50%`: binds as tightly as a function's bare argument, so that
                // `alpha of tomato at 50%` reads the translucent colour.
                "at" if matches!(self.toks.get(self.pos + 1), Some(Tok::Num(..)))
                    && self.toks.get(self.pos + 2) == Some(&Tok::Percent) =>
                {
                    Some((7, 8, Infix::Opacity, 1))
                }
                // `3 x 4`: `x` multiplies only between two numbers.
                "x" if matches!(self.prev(), Some(Tok::Num(..)))
                    && matches!(self.toks.get(self.pos + 1), Some(Tok::Num(..))) =>
                {
                    op(4, 5, Op::Mul)
                }
                w if self.after_factor() && juxtaposable(w) => Some((4, 5, Infix::Juxtaposed, 1)),
                _ => None,
            },
            _ => None,
        }
    }

    /// The operators after `lhs` that bind at least as tightly as `min_bp`.
    fn operators(
        &mut self,
        mut lhs: Expr,
        mut depth: usize,
        min_bp: u8,
    ) -> Result<(Expr, usize), String> {
        while let Some((lbp, rbp, op, len)) = self.infix(&lhs) {
            if lbp < min_bp {
                break;
            }
            let word = self.peek().map(Tok::describe).unwrap_or_default();
            self.pos += len;
            lhs = match op {
                // `750 m as % of 3 km`.
                Infix::Convert
                    if word == "as"
                        && self.peek() == Some(&Tok::Percent)
                        && self.words_at(1, &["of"]) =>
                {
                    self.pos += 2;
                    let (whole, d) = self.nested(|p| p.expr(rbp))?;
                    depth = up(depth.max(d))?;
                    Expr::Phrase(Phrase::AsPercentOf, vec![lhs, whole])
                }
                Infix::Convert if self.peek() == Some(&Tok::Percent) => {
                    self.pos += 1;
                    depth = up(depth)?;
                    Expr::Convert(Box::new(lhs), Target::Percent)
                }
                // `monday in 3 weeks`, `time in 4 hours`: a date plus a duration.
                Infix::Convert if word == "in" && self.duration_at(0) => {
                    let (rhs, d) = self.nested(|p| p.expr(rbp))?;
                    depth = up(depth.max(d))?;
                    Expr::Later(Box::new(lhs), Box::new(rhs))
                }
                // `10pm to 2am`: from one clock time to the next.
                Infix::Convert
                    if word == "to" && matches!(lhs, Expr::Clock { .. }) && self.clock_at(0) =>
                {
                    let (rhs, d) = self.nested(|p| p.expr(rbp))?;
                    depth = up(depth.max(d))?;
                    Expr::Interval(Box::new(lhs), Box::new(rhs))
                }
                // `to nearest` only: `in nearest` is the unknown unit it was.
                Infix::Convert if word == "to" && self.words_at(0, &["nearest"]) => {
                    self.pos += 1;
                    depth = up(depth)?;
                    Expr::Nearest(Box::new(lhs), self.step()?)
                }
                Infix::Convert => {
                    depth = up(depth)?;
                    let target = self.target_after(&word)?;
                    Expr::Convert(Box::new(lhs), self.resolution(target)?)
                }
                Infix::Phrase(phrase) => {
                    let (rhs, d) = self.nested(|p| p.expr(rbp))?;
                    depth = up(depth.max(d))?;
                    Expr::Phrase(phrase, vec![lhs, rhs])
                }
                Infix::Is => {
                    let (e, d) = self.is_phrase(lhs, rbp)?;
                    depth = up(depth.max(d))?;
                    e
                }
                Infix::At => {
                    let (e, d) = self.compound(lhs)?;
                    depth = up(depth.max(d))?;
                    e
                }
                Infix::Opacity => {
                    let (alpha, d) = self.nested(|p| p.expr(rbp))?;
                    depth = up(depth.max(d))?;
                    Expr::ColorOp(ColorOp::At, vec![lhs, alpha])
                }
                Infix::Juxtaposed => {
                    let (factor, d) = self.postfix(Expr::Juxtaposed(word), 1)?;
                    let (rhs, rhs_depth) = self.nested(|p| p.operators(factor, d, rbp))?;
                    depth = up(depth.max(rhs_depth))?;
                    Expr::Bin(Op::Mul, Box::new(lhs), Box::new(rhs))
                }
                Infix::Of | Infix::Op(_) => {
                    let (rhs, rhs_depth) = if matches!(op, Infix::Op(Op::Pow)) {
                        self.nested(|p| p.expr(rbp))?
                    } else {
                        self.expr(rbp)?
                    };
                    depth = up(depth.max(rhs_depth))?;
                    let (l, r) = (Box::new(lhs), Box::new(rhs));
                    match op {
                        Infix::Op(op) => Expr::Bin(op, l, r),
                        _ => Expr::Of(l, r),
                    }
                }
            };
        }
        Ok((lhs, depth))
    }

    /// A phrase of a percentage and a value at the cursor (`off`, `tip on`, …) and how many
    /// words it takes: only after what may be a percentage and before what may start a value,
    /// so that a variable named `off` still multiplies (`2 off`).
    fn percent_phrase(&self, lhs: &Expr) -> Option<(Phrase, usize)> {
        if !may_be_percent(lhs) {
            return None;
        }
        PERCENT_PHRASES
            .iter()
            .find(|(words, _)| self.words_at(0, words) && self.value_at(words.len()))
            .map(|&(words, phrase)| (phrase, words.len()))
    }

    /// Whether the token `offset` after the cursor may start a value: a number, `(`, a
    /// colour or a clock, or a word that is no operator.
    fn value_at(&self, offset: usize) -> bool {
        match self.toks.get(self.pos + offset) {
            Some(Tok::Num(..) | Tok::LParen | Tok::Hex(_) | Tok::Clock(..) | Tok::Stamp(..)) => {
                true
            }
            Some(Tok::Ident(w)) => !matches!(
                w.as_str(),
                "in" | "to" | "as" | "of" | "mod" | "power" | "until" | "is"
            ),
            _ => false,
        }
    }

    /// Whether the word `word` comes later on the line (after the cursor), right after the
    /// word `before` when that is not empty.
    fn word_later(&self, word: &str, before: &str) -> bool {
        let is = |tok: &Tok, w: &str| matches!(tok, Tok::Ident(t) if t == w);
        self.toks[self.pos..].iter().enumerate().any(|(i, tok)| {
            is(tok, word)
                && (before.is_empty() || i > 0 && is(&self.toks[self.pos + i - 1], before))
        })
    }

    /// The index of the first `word` from `offset` tokens after the cursor on, among the
    /// tokens at the cursor's depth of parentheses and before the `)` that closes the ones
    /// it is in: where a phrase that started at the cursor goes on.
    fn word_ahead(&self, offset: usize, word: &str) -> Option<usize> {
        let mut open = 0usize;
        for (i, tok) in self.toks.iter().enumerate().skip(self.pos + offset) {
            match tok {
                Tok::LParen => open += 1,
                Tok::RParen if open == 0 => return None,
                Tok::RParen => open -= 1,
                Tok::Ident(w) if open == 0 && w == word => return Some(i),
                _ => {}
            }
        }
        None
    }

    /// After `is`: `what %`, `what % of <whole>` or `<percentage> of what`.
    fn is_phrase(&mut self, lhs: Expr, rbp: u8) -> Result<(Expr, usize), String> {
        if self.words_at(0, &["what"]) && self.toks.get(self.pos + 1) == Some(&Tok::Percent) {
            self.pos += 2;
            if !self.words_at(0, &["of"]) {
                return Ok((Expr::Phrase(Phrase::WhatPercent, vec![lhs]), 0));
            }
            self.pos += 1;
            let (whole, d) = self.nested(|p| p.expr(rbp))?;
            return Ok((Expr::Phrase(Phrase::WhatPercentOf, vec![lhs, whole]), d));
        }
        // Tighter than `of`, so that the share stops before `of what`.
        let (share, d) = self.nested(|p| p.expr(5))?;
        if !self.words_at(0, &["of", "what"]) {
            return Err("expected 'of what'".into());
        }
        self.pos += 2;
        Ok((Expr::Phrase(Phrase::OfWhat, vec![lhs, share]), d))
    }

    /// After `at`: `<rate> for <duration> compounded <period>`.
    fn compound(&mut self, principal: Expr) -> Result<(Expr, usize), String> {
        let (rate, rate_depth) = self.nested(|p| p.expr(5))?;
        self.expect_word("for")?;
        let (years, years_depth) = self.nested(|p| p.expr(5))?;
        self.expect_word("compounded")?;
        let period = match self.bump() {
            Some(Tok::Ident(word)) => Period::lookup(&word),
            _ => None,
        }
        .ok_or("expected 'annually', 'quarterly', 'monthly', 'weekly' or 'daily'")?;
        Ok((
            Expr::Phrase(Phrase::Compound(period), vec![principal, rate, years]),
            rate_depth.max(years_depth),
        ))
    }

    /// Whether a duration (`3 days`, `4 hours`) is written `offset` tokens after the cursor.
    fn duration_at(&self, offset: usize) -> bool {
        let at = self.pos + offset;
        matches!(self.toks.get(at), Some(Tok::Num(_, text)) if !is_radix(text))
            && matches!(self.toks.get(at + 1), Some(Tok::Ident(u))
                if units::lookup(u).is_some_and(|u| u.dim == Dim::Time))
    }

    /// Whether a clock time (`2am`, `5:30pm`, `17:00`) is written `offset` tokens after the
    /// cursor.
    fn clock_at(&self, offset: usize) -> bool {
        let at = self.pos + offset;
        match self.toks.get(at) {
            Some(Tok::Clock(..)) => true,
            Some(Tok::Num(_, text)) => {
                text.len() <= 2
                    && all_digits(text)
                    && matches!(self.toks.get(at + 1), Some(Tok::Ident(w)) if w == "am" || w == "pm")
            }
            _ => false,
        }
    }

    /// A year written as four digits at the cursor, consumed.
    fn year(&mut self) -> Option<i32> {
        let year = match self.peek() {
            Some(Tok::Num(_, text)) if text.len() == 4 && all_digits(text) => text.parse().ok(),
            _ => None,
        };
        if year.is_some() {
            self.pos += 1;
        }
        year
    }

    /// After a time unit's name: `until <date>`, `since <date>`, `left in this month` (or
    /// `today`, `this year`) and, for workdays, `in <year>` or `in <month> [year]`. `None`
    /// when no such words follow.
    fn calendar_count(&mut self, unit: Unit) -> Result<Option<(Expr, usize)>, String> {
        let Some(Tok::Ident(word)) = self.peek() else {
            return Ok(None);
        };
        Ok(Some(match word.as_str() {
            "until" | "since" => {
                let until = word == "until";
                self.pos += 1;
                let (target, depth) = self.nested(|p| p.expr(2))?;
                let target = Box::new(target);
                let e = if until {
                    Expr::Until(unit, target)
                } else {
                    Expr::Since(unit, target)
                };
                (e, up(depth)?)
            }
            "left" if self.words_at(1, &["in"]) => {
                self.pos += 2;
                let current = [
                    (&["today"][..], Current::Today),
                    (&["this", "month"], Current::Month),
                    (&["this", "year"], Current::Year),
                ]
                .into_iter()
                .find(|(words, _)| self.words_at(0, words))
                .map(|(words, current)| {
                    self.pos += words.len();
                    current
                })
                .ok_or("expected 'today', 'this month' or 'this year'")?;
                (Expr::Left(unit, current), 1)
            }
            // Only before a month or a year, so that a variable `workdays` still converts.
            "in" if unit.name == "workday" => {
                let month = match self.toks.get(self.pos + 1) {
                    Some(Tok::Ident(name)) => time::month(name),
                    _ => None,
                };
                let year_next = matches!(self.toks.get(self.pos + 1),
                    Some(Tok::Num(_, text)) if text.len() == 4 && all_digits(text));
                if month.is_none() && !year_next {
                    return Ok(None);
                }
                self.pos += 1 + usize::from(month.is_some());
                let year = self.year();
                (Expr::WorkdaysIn { month, year }, 1)
            }
            _ => return Ok(None),
        }))
    }

    /// The date phrases that start with a word (`name`, just read): `in 3 days`, `week 44
    /// [2026]`, `[time] diff <zone>`, `next friday`, `last monday` and `from <a> to <b>`.
    /// `None` when the words after it make none, so that a variable of that name is read.
    fn date_words(&mut self, name: &str) -> Result<Option<(Expr, usize)>, String> {
        if name == "in" && self.duration_at(0) {
            let (duration, depth) = self.nested(|p| p.prefix())?;
            let duration = Box::new(duration);
            return Ok(Some((
                Expr::Relative {
                    duration,
                    ago: false,
                },
                up(depth)?,
            )));
        }
        if name == "week"
            && let Some(Tok::Num(_, text)) = self.peek()
            && text.len() <= 2
            && all_digits(text)
        {
            let week = text.parse().expect("one or two digits");
            self.pos += 1;
            let year = self.year();
            return Ok(Some((Expr::Week { week, year }, 1)));
        }
        let skip = usize::from(name.eq_ignore_ascii_case("time") && self.words_at(0, &["diff"]));
        if (name == "diff" || skip == 1)
            && let Some((zone, len)) = zones::at(&self.toks[self.pos + skip..])
        {
            self.pos += skip + len;
            return Ok(Some((Expr::ZoneDiff(zone), 1)));
        }
        let which = match name.to_ascii_lowercase().as_str() {
            "next" => Some(Which::Next),
            "last" => Some(Which::Last),
            _ => None,
        };
        if let Some(which) = which
            && let Some(Tok::Ident(day)) = self.peek()
            && let Some(weekday) = time::weekday_word(day)
        {
            self.pos += 1;
            return Ok(Some((Expr::Weekday(weekday, which), 1)));
        }
        if name == "from" && self.value_at(0) && self.word_later("to", "") {
            let (from, a) = self.nested(|p| p.expr(2))?;
            self.expect_word("to")?;
            let (to, b) = self.nested(|p| p.expr(2))?;
            let e = Expr::Interval(Box::new(from), Box::new(to));
            return Ok(Some((e, up(a.max(b))?)));
        }
        Ok(None)
    }

    /// The words from token `at` on, up to the first token that is not a word or a number
    /// (a `-` counts, for names such as `Rostov-on-Don`): where a city's name may be.
    fn words_from(&self, at: usize) -> Vec<String> {
        self.toks[at.min(self.toks.len())..]
            .iter()
            .map_while(|tok| match tok {
                Tok::Ident(w) => Some(w.clone()),
                Tok::Num(_, text) => Some(text.clone()),
                Tok::Minus => Some("-".into()),
                _ => None,
            })
            .collect()
    }

    /// After a phrase word (`distance`): `from A to B` or `between A and B`, two cities of
    /// any case and up to 5 words each, up to the end or one of `stops` (`in`, `as` or `to`
    /// and the unit it converts to; `by car`); `None` when neither opener and a `to`/`and`
    /// follow, so that a variable of that name is read. An error names the city that is
    /// unknown, reading the second city up to the last stop that `after` more words end.
    fn city_pair(
        &mut self,
        stops: &[&[&str]],
        after: usize,
    ) -> Result<Option<(places::Point, places::Point)>, String> {
        // The phrase's words in any case, as `TIME FROM PARIS TO BERLIN BY CAR` is read.
        let from = self.words_at_any_case(0, &["from"]);
        if !(from || self.words_at_any_case(0, &["between"])) {
            return Ok(None);
        }
        let words = self.words_from(self.pos + 1);
        let sep = if from { "to" } else { "and" };
        let is_sep = |w: &String| w.eq_ignore_ascii_case(sep);
        if !words.iter().skip(1).any(is_sep) {
            return Ok(None);
        }
        let stop = |e: usize| stops.iter().find(|stop| phrase_at(&words, e, stop));
        // The second city ends at the end or before a stop; the longest reading wins.
        let ends = (0..=words.len())
            .rev()
            .filter(|&e| e == words.len() || stop(e).is_some());
        for end in ends {
            if let Some(pair) = places::split_cities(&words[..end]) {
                self.pos += 1 + end;
                return Ok(Some(pair));
            }
        }
        // A stop that is also the separator (`to`) ends the second city only after one; a
        // stop right after the separator leaves the second city out (`Paris to by car`).
        let end = (2..words.len())
            .rev()
            .find(|&e| {
                stop(e).is_some_and(|stop| e + stop.len() + after == words.len())
                    && words[1..e].iter().any(is_sep)
            })
            .unwrap_or(words.len());
        Err(places::split_error(&words[..end]))
    }

    /// After `time`, or `driving`/`cycling`/`walking` (`name`, just read) and `time`: a route,
    /// `from A to B` or `between A and B`, or `to B` from the user's location, ending in a
    /// mode (`by car`, `by bike`, `by bicycle`, `on foot`, `walking`); with the prefix the
    /// mode may be left out. `None` without a mode, before any city is looked up, so that
    /// `time to Berlin` stays Berlin's time and a variable of that name is read.
    fn travel(&mut self, name: &str) -> Result<Option<(Expr, usize)>, String> {
        // The head words in any case, as `Time to Berlin` is read.
        let is_time = |word: &str| word.eq_ignore_ascii_case("time");
        let prefix = match name.to_ascii_lowercase().as_str() {
            "driving" => Some(places::Mode::Car),
            "cycling" => Some(places::Mode::Bike),
            "walking" => Some(places::Mode::Foot),
            _ => None,
        };
        let opener = match prefix {
            Some(_) if matches!(self.peek(), Some(Tok::Ident(w)) if is_time(w)) => self.pos + 1,
            None if is_time(name) => self.pos,
            _ => return Ok(None),
        };
        let opens = |word: &str| {
            ["from", "between", "to"]
                .iter()
                .any(|w| word.eq_ignore_ascii_case(w))
        };
        if !matches!(self.toks.get(opener), Some(Tok::Ident(w)) if opens(w)) {
            return Ok(None);
        }
        let words = self.words_from(opener + 1);
        let tail = MODES.iter().find(|(phrase, _)| {
            words.len() > phrase.len() && phrase_at(&words, words.len() - phrase.len(), phrase)
        });
        let Some(mode) = tail.map(|&(_, mode)| mode).or(prefix) else {
            return Ok(None);
        };
        if words.is_empty() {
            return Ok(None);
        }
        let start = self.pos;
        self.pos = opener;
        if self.words_at_any_case(0, &["to"]) {
            let name = &words[..words.len() - tail.map_or(0, |(phrase, _)| phrase.len())];
            let to = places::city_of(name)
                .ok_or_else(|| format!("unknown city '{}'", name.join(" ")))?;
            self.pos += 1 + words.len();
            let route = places::Route {
                from: None,
                to,
                mode,
            };
            return Ok(Some((Expr::Route(route), 1)));
        }
        let stops: Vec<&[&str]> = MODES.iter().map(|&(phrase, _)| phrase).collect();
        let Some((from, to)) = self.city_pair(&stops, 0)? else {
            self.pos = start;
            return Ok(None);
        };
        if let Some((phrase, _)) = tail
            && self.words_at_any_case(0, phrase)
        {
            self.pos += phrase.len();
        }
        let route = places::Route {
            from: Some(from),
            to,
            mode,
        };
        Ok(Some((Expr::Route(route), 1)))
    }

    /// The colour operations that start with a word (`name`, just read): `lighten X by P`,
    /// `darken`, `saturate`, `desaturate`, `invert X`, `complementary X`, `mix [P] X and Y`,
    /// `contrast X on Y`, `hue of X` (and `saturation`, `lightness`, `alpha`). Each operand
    /// binds as a function's bare argument does. The words are soft: a word is a verb only
    /// when a value (and its other words) follows.
    fn color_verb(&mut self, name: &str) -> Result<Option<(Expr, usize)>, String> {
        let op = match name {
            "lighten" => ColorOp::Lighten,
            "darken" => ColorOp::Darken,
            "saturate" => ColorOp::Saturate,
            "desaturate" => ColorOp::Desaturate,
            "invert" => ColorOp::Invert,
            "complementary" => ColorOp::Complement,
            "mix" => ColorOp::Mix,
            "contrast" => ColorOp::Contrast,
            "hue" => ColorOp::Hue,
            "saturation" => ColorOp::Saturation,
            "lightness" => ColorOp::Lightness,
            "alpha" => ColorOp::Alpha,
            _ => return Ok(None),
        };
        // A word an operator follows (`invert off 80`, `contrast on 200`) is the variable
        // that starts it. A component's `of` is that operator too: the evaluator reads the
        // variable when there is one.
        let value_follows = self.value_at(0) && self.infix(&Expr::Name(name.to_string())).is_none();
        let applies = match op {
            ColorOp::Lighten | ColorOp::Darken | ColorOp::Saturate | ColorOp::Desaturate => {
                value_follows && self.word_later("by", "")
            }
            ColorOp::Mix => value_follows && self.word_later("and", ""),
            ColorOp::Contrast => value_follows && self.word_later("on", ""),
            ColorOp::Hue | ColorOp::Saturation | ColorOp::Lightness | ColorOp::Alpha => {
                self.words_at(0, &["of"]) && self.value_at(1)
            }
            _ => value_follows,
        };
        if !applies {
            return Ok(None);
        }
        if self.words_at(0, &["of"]) {
            self.pos += 1;
        }
        let (first, mut depth) = self.call_arg()?;
        let mut args = vec![first];
        let second = match op {
            ColorOp::Lighten | ColorOp::Darken | ColorOp::Saturate | ColorOp::Desaturate => {
                Some("by")
            }
            ColorOp::Contrast => Some("on"),
            ColorOp::Mix => {
                // `mix 30% red and blue`: what came first was the share.
                if !self.words_at(0, &["and"]) {
                    let (x, d) = self.call_arg()?;
                    depth = depth.max(d);
                    args.push(x);
                }
                Some("and")
            }
            _ => None,
        };
        if let Some(word) = second {
            self.expect_word(word)?;
            let (y, d) = self.call_arg()?;
            depth = depth.max(d);
            args.push(y);
        }
        Ok(Some((Expr::ColorOp(op, args), up(depth)?)))
    }

    /// Consumes `word`, or fails naming it.
    fn expect_word(&mut self, word: &str) -> Result<(), String> {
        if !self.words_at(0, &[word]) {
            return Err(format!("expected '{word}'"));
        }
        self.pos += 1;
        Ok(())
    }

    /// The token before the cursor.
    fn prev(&self) -> Option<&Tok> {
        self.pos.checked_sub(1).and_then(|i| self.toks.get(i))
    }

    /// Whether the token before the cursor ends a factor that a `(` or a name right after it
    /// multiplies: a number or a `)`.
    fn after_factor(&self) -> bool {
        matches!(self.prev(), Some(Tok::Num(..) | Tok::RParen))
    }

    /// Whether the words `words` come `offset` tokens after the cursor.
    /// [`Self::words_at`] in any case.
    fn words_at_any_case(&self, offset: usize, words: &[&str]) -> bool {
        let at = self.pos + offset;
        self.toks.get(at..at + words.len()).is_some_and(|toks| {
            toks.iter()
                .zip(words)
                .all(|(tok, word)| matches!(tok, Tok::Ident(w) if w.eq_ignore_ascii_case(word)))
        })
    }

    fn words_at(&self, offset: usize, words: &[&str]) -> bool {
        let at = self.pos + offset;
        self.toks.get(at..at + words.len()).is_some_and(|toks| {
            toks.iter()
                .zip(words)
                .all(|(tok, word)| matches!(tok, Tok::Ident(w) if w == word))
        })
    }

    /// The target that must follow `in` / `to`: a keyword (`hex`, `decimal`, `date`,
    /// `unix`), then a unit, then a currency, then a zone (which may take several words).
    fn target_after(&mut self, word: &str) -> Result<Target, String> {
        let Some(Tok::Ident(name)) = self.peek() else {
            return Err(format!("expected a unit after '{word}'"));
        };
        if let Some(found) = base_target(&self.toks[self.pos..]) {
            let (target, len) = found?;
            self.pos += len;
            return Ok(target);
        }
        let (target, len) = match target_at(&self.toks[self.pos..]) {
            Some(found) => found,
            // `K` was kelvin before it was a thousand.
            None if name == "K" => {
                return Err("unknown unit 'K' (K is a thousand; write kelvin)".into());
            }
            None => return Err(format!("unknown unit '{name}'")),
        };
        self.pos += len;
        match target {
            Target::Unit(first) if self.words_at(0, &["and"]) => self.parts(first),
            _ => Ok(target),
        }
    }

    /// After a unit target: `at 96 ppi` (or `dpi`), the pixels to an inch.
    fn resolution(&mut self, target: Target) -> Result<Target, String> {
        let (Target::Unit(unit), Some(Tok::Num(ppi, _)), true) = (
            target,
            self.toks.get(self.pos + 1),
            self.words_at(0, &["at"]),
        ) else {
            return Ok(target);
        };
        let ppi = *ppi;
        if !matches!(self.toks.get(self.pos + 2), Some(Tok::Ident(w)) if w == "ppi" || w == "dpi") {
            return Ok(target);
        }
        if ppi <= 0.0 {
            return Err("the resolution must be positive".into());
        }
        self.pos += 3;
        Ok(Target::UnitAt(unit, ppi))
    }

    /// After `in h`: `and min`, and maybe `and s`; the units of one dimension, largest
    /// first, that a value is shown in.
    fn parts(&mut self, first: Unit) -> Result<Target, String> {
        let mut parts = [Some(units::entry(first)), None, None];
        let mut prev = first;
        for part in &mut parts[1..] {
            if !self.words_at(0, &["and"]) {
                break;
            }
            let unit = match self.toks.get(self.pos + 1) {
                Some(Tok::Ident(name)) => units::lookup_ref(name),
                _ => None,
            }
            .ok_or("expected a unit after 'and'")?;
            self.pos += 2;
            if unit.dim != first.dim || first.inverse || first.offset != 0.0 {
                return Err(format!("cannot mix {} and {}", first.name, unit.name));
            }
            if unit.factor >= prev.factor {
                return Err("put the larger unit first".into());
            }
            *part = Some(unit);
            prev = *unit;
        }
        Ok(Target::Mixed(Parts::Units(parts)))
    }

    /// Whether the next token is `in` and the words after it name a target that is not a
    /// physical unit, so that `255 in hex`, `12 in Tokyo`, `12 in usd` and `0.35 in %` are
    /// conversions and not inches.
    fn conversion_follows(&self) -> bool {
        matches!(self.peek(), Some(Tok::Ident(w)) if w == "in")
            && (base_target(&self.toks[self.pos + 1..]).is_some()
                || self.toks.get(self.pos + 1) == Some(&Tok::Percent)
                || match target_at(&self.toks[self.pos + 1..]) {
                    Some((Target::Unit(unit), _)) => unit.dim == Dim::Currency,
                    Some(_) => true,
                    None => false,
                })
    }

    /// After a number or a clock: `am` or `pm`.
    fn meridiem(&mut self) -> Option<bool> {
        let pm = match self.peek() {
            Some(Tok::Ident(w)) if w == "am" => false,
            Some(Tok::Ident(w)) if w == "pm" => true,
            _ => return None,
        };
        self.pos += 1;
        Some(pm)
    }

    /// A clock time at `hour:minute`, with the `am`/`pm` and the zone that may follow.
    fn clock(&mut self, hour: u8, minute: u8) -> Result<(Expr, usize), String> {
        let hour = match self.meridiem() {
            None if hour <= 23 => hour,
            Some(pm) if (1..=12).contains(&hour) => hour % 12 + if pm { 12 } else { 0 },
            _ => return Err(NOT_A_TIME.into()),
        };
        if minute > 59 {
            return Err(NOT_A_TIME.into());
        }
        let zone = zones::at(&self.toks[self.pos..]).map(|(zone, len)| {
            self.pos += len;
            zone
        });
        Ok((Expr::Clock { hour, minute, zone }, 1))
    }

    /// A date whose day (as written) and month are read; a 4-digit year may follow.
    fn date(&mut self, day_text: &str, month: u8) -> Result<(Expr, usize), String> {
        let day = match day_text.parse::<u8>() {
            Ok(day @ 1..=31) if day_text.len() <= 2 && all_digits(day_text) => day,
            _ => return Err(NOT_A_DATE.into()),
        };
        let year = self.year();
        Ok((Expr::Date { day, month, year }, 1))
    }

    /// A value: a number (with its unit), a name, a call, a parenthesised expression or a
    /// negation, followed by any number of `%` and `!`.
    fn prefix(&mut self) -> Result<(Expr, usize), String> {
        let (e, depth) = match self.bump() {
            Some(Tok::Num(number, text)) if is_radix(&text) => (Expr::Radix(number), 1),
            Some(Tok::Hex(digits)) => {
                let color = color::from_hex(&digits).ok_or_else(|| "not a color".to_string())?;
                (Expr::Lit(Value::Color(color)), 1)
            }
            Some(Tok::Num(number, text)) => self.after_number(number, &text)?,
            Some(Tok::Clock(minutes, seconds, _)) if self.pace_unit().is_some() => {
                let unit = self.pace_unit().expect("checked by the guard");
                self.pos += 1;
                if seconds > 59 {
                    return Err("not a pace".into());
                }
                let number = f64::from(minutes) + f64::from(seconds) / 60.0;
                (Expr::Lit(Value::with_unit(number, Some(unit))), 1)
            }
            Some(Tok::Clock(hour, minute, _)) => self.clock(hour, minute)?,
            Some(Tok::Stamp(seconds, offset, _)) => (
                Expr::Stamp {
                    seconds,
                    local: offset.is_none(),
                },
                1,
            ),
            Some(Tok::Minus) => {
                let (inner, d) = self.nested(|p| p.expr(6))?;
                (Expr::Neg(Box::new(inner)), up(d)?)
            }
            Some(Tok::LParen) => self.parenthesised()?,
            Some(Tok::Ident(name)) => self.name(name)?,
            Some(tok) => return Err(format!("unexpected '{}'", tok.describe())),
            None => return Err("expected a value at the end of the line".into()),
        };
        self.postfix(e, depth)
    }

    /// A pace in minutes at the cursor (`min/km`, `min/mi`), which a clock before it
    /// (`5:30 min/km`) counts in minutes and seconds.
    fn pace_unit(&self) -> Option<Unit> {
        match self.peek() {
            Some(Tok::Ident(name)) => units::lookup(name).filter(|u| units::minute_pace(*u)),
            _ => None,
        }
    }

    /// Any number of `%` and `!` after a value; they bind tighter than `^` (`2^3!` is 2^6).
    fn postfix(&mut self, mut e: Expr, mut depth: usize) -> Result<(Expr, usize), String> {
        loop {
            let wrap = match self.peek() {
                Some(Tok::Percent) => Expr::Percent,
                Some(Tok::Bang) => Expr::Factorial,
                _ => return Ok((e, depth)),
            };
            self.pos += 1;
            depth = up(depth)?;
            e = wrap(Box::new(e));
        }
    }

    /// A function's argument written without parentheses (`sqrt 16 * 2` is 8): binds tighter
    /// than unary minus and `* /`, looser than `^` (`sqrt 2^2` is 2).
    fn call_arg(&mut self) -> Result<(Expr, usize), String> {
        self.nested(|p| p.expr(7))
    }

    /// After a decimal number: a multiplier (`5 million`), its unit (`5 km`), a clock time
    /// (`5pm`), a date (`31 dec`), or the number alone.
    fn after_number(&mut self, number: f64, text: &str) -> Result<(Expr, usize), String> {
        let Some(Tok::Ident(word)) = self.peek() else {
            return Ok((Expr::Lit(Value::plain(number)), 1));
        };
        if let Some(factor) = multiplier_word(word) {
            // With the word the text is no day or hour: `3 thousand dec` is no date.
            let text = format!("{text} {word}");
            self.pos += 1;
            let number = number * factor;
            if !number.is_finite() {
                return Err("too large".into());
            }
            return self.after_number(number, &text);
        }
        if self.conversion_follows() {
            return Ok((Expr::Lit(Value::plain(number)), 1));
        }
        if let Some(unit) = units::lookup(word).or_else(|| currency::lookup(word)) {
            // `1 h 30 min`, `6 ft 2 in`: the sum of the quantities written one after another;
            // not of money, and not after the word `in`, which before a number reads as a
            // broken conversion (`5 in 3 kg`).
            let sums = unit.dim != Dim::Currency && word != "in";
            self.pos += 1;
            let (mut value, mut depth) = (Expr::Lit(Value::with_unit(number, Some(unit))), 1);
            while sums && let Some(part) = self.next_quantity() {
                value = Expr::Bin(Op::Add, Box::new(value), Box::new(part));
                depth = up(depth)?;
            }
            if unit.dim == Dim::Time {
                return self.after_duration(value, depth);
            }
            return Ok((value, depth));
        }
        if matches!(word.as_str(), "am" | "pm") {
            let hour = match text.parse::<u8>() {
                Ok(hour) if text.len() <= 2 && all_digits(text) => hour,
                _ => return Err(NOT_A_TIME.into()),
            };
            return self.clock(hour, 0);
        }
        if let Some(month) = time::month(word) {
            self.pos += 1;
            return self.date(text, month);
        }
        Ok((Expr::Lit(Value::plain(number)), 1))
    }

    /// A number and a physical unit at the cursor (not a number before a conversion,
    /// `in hex`), consumed: the next part of a sum such as `1 h 30 min`.
    fn next_quantity(&mut self) -> Option<Expr> {
        let Some(Tok::Num(number, text)) = self.peek() else {
            return None;
        };
        let number = *number;
        let unit = match self.toks.get(self.pos + 1) {
            Some(Tok::Ident(name)) if !is_radix(text) => units::lookup(name)?,
            _ => return None,
        };
        self.pos += 1;
        if self.conversion_follows() {
            self.pos -= 1;
            return None;
        }
        self.pos += 1;
        Some(Expr::Lit(Value::with_unit(number, Some(unit))))
    }

    /// After a duration (`3 days`) of tree depth `depth`: `ago`, or `from` and the date it
    /// counts from (tighter than `+ -`, so that `3 days from now in Tokyo` converts the date).
    fn after_duration(&mut self, duration: Expr, depth: usize) -> Result<(Expr, usize), String> {
        if self.words_at(0, &["ago"]) {
            self.pos += 1;
            let duration = Box::new(duration);
            return Ok((
                Expr::Relative {
                    duration,
                    ago: true,
                },
                up(depth)?,
            ));
        }
        if self.words_at(0, &["from"]) && self.value_at(1) {
            self.pos += 1;
            let (base, d) = self.nested(|p| p.expr(3))?;
            let e = Expr::Bin(Op::Add, Box::new(base), Box::new(duration));
            return Ok((e, up(d.max(depth))?));
        }
        Ok((duration, depth))
    }

    /// After `(`: an expression and the closing `)`.
    fn parenthesised(&mut self) -> Result<(Expr, usize), String> {
        let inner = self.nested(|p| p.expr(0))?;
        match self.bump() {
            Some(Tok::RParen) => Ok(inner),
            _ => Err("expected ')'".into()),
        }
    }

    fn name(&mut self, name: String) -> Result<(Expr, usize), String> {
        // A colour function's name before `(` is the call, as with `rgb`/`hsl`: a variable
        // followed by `(` never multiplied (an implied `*` needs a number or `)` before
        // it), so `lab = 3` then `lab (2)` loses nothing; elsewhere the variable wins.
        if let Some(func) = ColorFn::lookup(&name)
            && self.peek() == Some(&Tok::LParen)
        {
            self.pos += 1;
            return self.nested(|p| p.color_call(func));
        }
        if let Some(func) = FuncN::lookup(&name)
            && self.peek() == Some(&Tok::LParen)
        {
            self.pos += 1;
            return self.call_n(func);
        }
        // `sec` is a function only before `(`; alone it is the unit, as in `5 sec`.
        // The new names are soft: with no `(` they are a variable, as `sec` is the unit,
        // except before a number (`cbrt 27`): a name followed by a number reads nothing
        // else. Not before `-`: `exp - 1` subtracts from a variable `exp`.
        if let Some(func) = Func::lookup(&name).filter(|_| {
            self.peek() == Some(&Tok::LParen)
                || ((Func::reserved(&name) || matches!(self.peek(), Some(Tok::Num(..))))
                    && units::lookup(&name).is_none())
        }) {
            let (arg, depth) = match self.peek() {
                Some(Tok::LParen) => {
                    self.pos += 1;
                    self.parenthesised()?
                }
                // `asin 1 in deg`: the result converts, the number is no inches (after an old
                // name it is, as it was: `abs 12 in cm`).
                Some(&Tok::Num(n, _))
                    if !Func::reserved(&name)
                        && matches!(self.toks.get(self.pos + 1), Some(Tok::Ident(w)) if w == "in")
                        && target_at(&self.toks[self.pos + 2..]).is_some() =>
                {
                    self.pos += 1;
                    (Expr::Lit(Value::plain(n)), 1)
                }
                // `tan in hex`: a function name with no number after it may be a colour.
                Some(Tok::Num(..) | Tok::Minus) => self.call_arg()?,
                _ if color::named(&name).is_some() => return Ok((Expr::Name(name), 1)),
                _ => self.call_arg()?,
            };
            return Ok((Expr::Call(func, Box::new(arg)), up(depth)?));
        }
        // `square root of 625`, `cube root of 27`.
        let root = match name.as_str() {
            "square" => Some(Func::Sqrt),
            "cube" => Some(Func::Cbrt),
            _ => None,
        };
        if let Some(func) = root
            && self.words_at(0, &["root", "of"])
        {
            self.pos += 2;
            let (arg, depth) = self.call_arg()?;
            return Ok((Expr::Call(func, Box::new(arg)), up(depth)?));
        }
        // `days until 31 dec`, `days since march`, `days left in this month`, `workdays in
        // 2026`; `workhours …` counts workdays in hours.
        if let Some(unit) = units::lookup(&name).filter(|u| u.dim == Dim::Time)
            && let Some(found) = self.calendar_count(unit)?
        {
            return Ok(found);
        }
        if name == "workhours"
            && let Some((count, depth)) =
                self.calendar_count(units::lookup("workday").expect("`workday` is a unit"))?
        {
            let target = Target::Unit(units::lookup("h").expect("`h` is a unit"));
            return Ok((Expr::Convert(Box::new(count), target), up(depth)?));
        }
        if let Some(found) = self.date_words(&name)? {
            return Ok(found);
        }
        if let Some(found) = self.color_verb(&name)? {
            return Ok(found);
        }
        // `distance from Paris to Berlin`, `distance between Paris and Berlin`.
        if name == "distance"
            && let Some((a, b)) = self.city_pair(&[&["in"], &["as"], &["to"]], 1)?
        {
            return Ok((Expr::Distance(a, b), 1));
        }
        // `time from Paris to Berlin by car`, `driving time to Berlin`.
        if let Some(found) = self.travel(&name)? {
            return Ok(found);
        }
        // `transfer 1 TB at 100 Mbps`: the time it takes, in parts.
        if name == "transfer" && self.value_at(0) && self.word_later("at", "") {
            let (data, a) = self.nested(|p| p.expr(2))?;
            self.expect_word("at")?;
            let (rate, b) = self.nested(|p| p.expr(2))?;
            let second = units::lookup("s").expect("`s` is a unit");
            let time = Expr::Bin(Op::Div, Box::new(data), Box::new(rate));
            let seconds = Expr::Convert(Box::new(time), Target::Unit(second));
            let e = Expr::Convert(Box::new(seconds), Target::Mixed(Parts::Auto));
            return Ok((e, up(up(up(a.max(b))?)?)?));
        }
        // `dec 31`: a month name is a date only before a day; alone it is a name.
        if let Some(month) = time::month(&name)
            && let Some(Tok::Num(_, day)) = self.peek()
        {
            let day = day.clone();
            self.pos += 1;
            return self.date(&day, month);
        }
        // `$100`: a currency symbol before a number.
        if currency::is_symbol(&name)
            && let Some(Tok::Num(number, text)) = self.peek()
            && !is_radix(text)
            && let Some(unit) = currency::lookup(&name)
        {
            let number = *number;
            self.pos += 1;
            return Ok((Expr::Lit(Value::with_unit(number, Some(unit))), 1));
        }
        // A soft unit name is a plain name here: the evaluator reads the variable, or says
        // it is a unit.
        if units::reserved(&name) {
            return Err(format!("'{name}' is a unit; put a number before it"));
        }
        if matches!(name.as_str(), "of" | "mod" | "to" | "until") {
            return Err(format!("unexpected '{name}'"));
        }
        Ok((Expr::Name(name), 1))
    }
}

impl Parser<'_> {
    /// After `max(`: comma-separated values and the closing `)`. `round` with one value is
    /// the one-argument function, which keeps its unit rules.
    fn call_n(&mut self, func: FuncN) -> Result<(Expr, usize), String> {
        let mut args = Vec::new();
        let mut depth = 0;
        if self.peek() == Some(&Tok::RParen) {
            self.pos += 1;
        } else {
            loop {
                let (arg, d) = self.nested(|p| p.expr(0))?;
                depth = depth.max(d);
                args.push(arg);
                match self.bump() {
                    Some(Tok::Comma) => {}
                    Some(Tok::RParen) => break,
                    _ => return Err("expected ')'".into()),
                }
            }
        }
        if func == FuncN::Round && args.len() == 1 {
            let arg = args.pop().expect("one argument");
            return Ok((Expr::Call(Func::Round, Box::new(arg)), up(depth)?));
        }
        Ok((Expr::CallN(func, args), up(depth)?))
    }

    /// After `to nearest`: a step word (`hundredth`, `quarter`) or a number.
    fn step(&mut self) -> Result<f64, String> {
        let step = match self.bump() {
            Some(Tok::Num(n, _)) => n,
            Some(Tok::Ident(word)) => {
                step_word(&word).ok_or_else(|| format!("unknown step '{word}'"))?
            }
            _ => return Err("expected a step after 'nearest'".into()),
        };
        if step > 0.0 && step.is_finite() {
            Ok(step)
        } else {
            Err("the step must be positive".into())
        }
    }

    /// After `rgb(`: three values (four for `cmyk`) and an optional alpha, then `)`. With a
    /// comma after the first value, values are comma-separated expressions and one more is
    /// the alpha; otherwise they are separated by spaces, bind tighter than `+ - * /` (so
    /// `rgb(255 -1 0)` is three values), and `/` comes before the alpha.
    fn color_call(&mut self, func: ColorFn) -> Result<(Expr, usize), String> {
        let n = func.arity();
        let wrong = || format!("{} needs {n} or {} values", func.name(), n + 1);
        let commas = self.comma_before_close();
        let mut args = Vec::new();
        let mut alpha = None;
        let mut depth = 0;
        loop {
            match self.peek() {
                Some(Tok::RParen) => {
                    self.pos += 1;
                    break;
                }
                None => return Err("expected ')'".into()),
                Some(Tok::Slash) if !commas && args.len() == n && alpha.is_none() => {
                    self.pos += 1;
                    let (a, d) = self.expr(6)?;
                    depth = depth.max(d);
                    alpha = Some(Box::new(a));
                    continue;
                }
                _ => {}
            }
            if (commas && !args.is_empty()) && self.bump() != Some(Tok::Comma) {
                return Err(wrong());
            }
            if alpha.is_some() {
                return Err(wrong());
            }
            let (arg, d) = self.expr(if commas { 0 } else { 6 })?;
            depth = depth.max(d);
            args.push(arg);
        }
        if commas && args.len() == n + 1 {
            alpha = args.pop().map(Box::new);
        }
        if args.len() != n {
            return Err(wrong());
        }
        Ok((Expr::ColorCall { func, args, alpha }, up(depth)?))
    }

    /// Whether a comma comes before the `)` that closes the call just opened.
    fn comma_before_close(&self) -> bool {
        let mut open = 0usize;
        for tok in &self.toks[self.pos..] {
            match tok {
                Tok::LParen => open += 1,
                Tok::RParen if open == 0 => return false,
                Tok::RParen => open -= 1,
                Tok::Comma if open == 0 => return true,
                _ => {}
            }
        }
        false
    }
}

/// The size a word stands for after `to nearest`.
fn step_word(word: &str) -> Option<f64> {
    Some(match word {
        "whole" | "integer" | "one" => 1.0,
        "ten" | "tens" => 10.0,
        "hundred" | "hundreds" => 100.0,
        "thousand" | "thousands" => 1000.0,
        "tenth" | "tenths" => 0.1,
        "hundredth" | "hundredths" => 0.01,
        "thousandth" | "thousandths" => 0.001,
        "half" | "halves" => 0.5,
        "quarter" | "quarters" => 0.25,
        _ => return None,
    })
}

const NOT_A_TIME: &str = "not a time";
const NOT_A_DATE: &str = "not a date";

/// The target at the start of `toks` (a keyword, then a unit, then a currency, then a zone),
/// and how many tokens it takes.
fn target_at(toks: &[Tok]) -> Option<(Target, usize)> {
    let Some(Tok::Ident(name)) = toks.first() else {
        return None;
    };
    if let Some(target) = target_word(name) {
        return Some((target, 1));
    }
    // A zone of several words wins over a one-word unit: `in St Louis` is no stone.
    let zone = zones::at(toks);
    if let Some((zone, len)) = zone.filter(|&(_, len)| len > 1) {
        return Some((Target::Zone(zone), len));
    }
    if let Some(unit) = units::lookup(name).or_else(|| currency::lookup(name)) {
        return Some((Target::Unit(unit), 1));
    }
    zone.map(|(zone, len)| (Target::Zone(zone), len))
}

/// Whether a value may be a percentage, so that a phrase word after it (`off`) starts a
/// phrase: `15%`, a name (a variable may hold one), or a value shown as a percentage.
fn may_be_percent(e: &Expr) -> bool {
    match e {
        Expr::Percent(_) | Expr::Name(_) | Expr::Convert(_, Target::Percent) => true,
        Expr::Phrase(phrase, _) => matches!(
            phrase,
            Phrase::AsPercentOf | Phrase::WhatPercentOf | Phrase::WhatPercent
        ),
        Expr::Neg(inner) => may_be_percent(inner),
        _ => false,
    }
}

/// Whether a word right after a number or `)` may be a factor (`2x`, `2pi`): not a word that
/// already means something there (a unit, a currency, a function, a multiplier, a month,
/// `am`/`pm`, an operator word).
fn juxtaposable(word: &str) -> bool {
    units::lookup(word).is_none()
        && currency::lookup(word).is_none()
        && !Func::reserved(word)
        // The colour functions added later are soft: `lab = 3` then `2 lab` is 6.
        && !matches!(
            ColorFn::lookup(word),
            Some(ColorFn::Rgb | ColorFn::Hsl | ColorFn::Oklch)
        )
        && multiplier_word(word).is_none()
        && time::month(word).is_none()
        && !matches!(
            word,
            "am" | "pm" | "in" | "to" | "as" | "of" | "mod" | "until" | "power"
        )
}

fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a number token was written `0x…`, `0b…` or `0o…`.
fn is_radix(text: &str) -> bool {
    matches!(text.as_bytes(), [b'0', b'x' | b'b' | b'o', ..])
}

/// The depth of a node one level above a child of depth `depth`.
fn up(depth: usize) -> Result<usize, String> {
    if depth >= MAX_DEPTH {
        Err("too deeply nested".into())
    } else {
        Ok(depth + 1)
    }
}

enum Infix {
    Op(Op),
    Of,
    Convert,
    /// A phrase of a left and a right operand (`20% off 80`, `100 split 4`).
    Phrase(Phrase),
    /// `is what %`, `is what % of`, `is … of what`.
    Is,
    /// `at … for … compounded …`.
    At,
    /// `<colour> at <percentage>`.
    Opacity,
    /// A name that multiplies the factor before it (`2x`).
    Juxtaposed,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::lexer::lex;

    fn parse_str(s: &str) -> Result<Stmt, String> {
        parse(lex(s)?)
    }

    fn lit(n: f64) -> Box<Expr> {
        Box::new(Expr::Lit(Value::plain(n)))
    }

    #[test]
    fn precedence_shapes() {
        assert_eq!(
            parse_str("1 + 2 * 3"),
            Ok(Stmt::Expr(Expr::Bin(
                Op::Add,
                lit(1.0),
                Box::new(Expr::Bin(Op::Mul, lit(2.0), lit(3.0)))
            )))
        );
        assert_eq!(
            parse_str("-2 ^ 2"),
            Ok(Stmt::Expr(Expr::Neg(Box::new(Expr::Bin(
                Op::Pow,
                lit(2.0),
                lit(2.0)
            )))))
        );
        assert_eq!(
            parse_str("2 ^ 3 ^ 4"),
            Ok(Stmt::Expr(Expr::Bin(
                Op::Pow,
                lit(2.0),
                Box::new(Expr::Bin(Op::Pow, lit(3.0), lit(4.0)))
            )))
        );
    }

    #[test]
    fn convenience_shapes() {
        let mul = |l, r| Expr::Bin(Op::Mul, l, r);
        // `!` binds tighter than `^`.
        assert_eq!(
            parse_str("2^3!"),
            Ok(Stmt::Expr(Expr::Bin(
                Op::Pow,
                lit(2.0),
                Box::new(Expr::Factorial(lit(3.0)))
            )))
        );
        // A name after a number multiplies it, binding like `*`.
        assert_eq!(
            parse_str("2x + 1"),
            Ok(Stmt::Expr(Expr::Bin(
                Op::Add,
                Box::new(mul(lit(2.0), Box::new(Expr::Juxtaposed("x".into())))),
                lit(1.0)
            )))
        );
        assert_eq!(parse_str("3x4"), Ok(Stmt::Expr(mul(lit(3.0), lit(4.0)))));
        assert_eq!(parse_str("2(3)"), Ok(Stmt::Expr(mul(lit(2.0), lit(3.0)))));
        // A bare argument binds tighter than `*`.
        assert_eq!(
            parse_str("sqrt 16 * 2"),
            Ok(Stmt::Expr(mul(
                Box::new(Expr::Call(Func::Sqrt, lit(16.0))),
                lit(2.0)
            )))
        );
        assert_eq!(parse_str("1,000"), Ok(Stmt::Expr(*lit(1000.0))));
        assert_eq!(parse_str("(1,000)"), Err("expected ')'".into()));
    }

    #[test]
    fn assignment_and_reserved_names() {
        assert!(matches!(parse_str("x = 1"), Ok(Stmt::Assign(n, _)) if n == "x"));
        assert!(parse_str("m = 1").is_err());
        assert!(parse_str("ln = 1").is_err());
        assert!(parse_str("e = 1").is_err());
    }

    #[test]
    fn compound_units_and_bases() {
        assert_eq!(parse_str("10 km / h"), parse_str("10 km/h"));
        assert!(matches!(
            parse_str("10 km / h"),
            Ok(Stmt::Expr(Expr::Lit(Value::Num { unit: Some(u), .. }))) if u.name == "km/h"
        ));
        assert!(matches!(
            parse_str("10 km / 500 m"),
            Ok(Stmt::Expr(Expr::Bin(Op::Div, ..)))
        ));
        assert!(matches!(
            parse_str("255 in hex"),
            Ok(Stmt::Expr(Expr::Convert(_, Target::Base(Some(Base::HEX)))))
        ));
        assert!(matches!(parse_str("0xff"), Ok(Stmt::Expr(Expr::Radix(n))) if n == 255.0));
    }

    #[test]
    fn dates_clocks_and_until() {
        let date = Expr::Date {
            day: 31,
            month: 12,
            year: None,
        };
        assert_eq!(parse_str("dec 31"), Ok(Stmt::Expr(date.clone())));
        assert_eq!(parse_str("31 December"), Ok(Stmt::Expr(date.clone())));
        assert!(matches!(
            parse_str("31 dec 2027"),
            Ok(Stmt::Expr(Expr::Date {
                year: Some(2027),
                ..
            }))
        ));
        // `until` takes the sum after it; `in` applies to the whole.
        let Ok(Stmt::Expr(Expr::Convert(until, Target::Unit(weeks)))) =
            parse_str("days until 31 dec + 1 day in weeks")
        else {
            panic!("a conversion of `until`");
        };
        assert_eq!(weeks.name, "week");
        assert!(matches!(*until, Expr::Until(u, ref e) if u.name == "day"
            && matches!(**e, Expr::Bin(Op::Add, ..))));
        assert!(matches!(
            parse_str("5:30 pm Tokyo"),
            Ok(Stmt::Expr(Expr::Clock {
                hour: 17,
                minute: 30,
                zone: Some(_)
            }))
        ));
        assert!(matches!(
            parse_str("12 in Tokyo"),
            Ok(Stmt::Expr(Expr::Convert(_, Target::Zone(_))))
        ));
        assert!(matches!(
            parse_str("1700000000 to date"),
            Ok(Stmt::Expr(Expr::Convert(_, Target::Date)))
        ));
        assert_eq!(parse_str("0:30 am"), Err("not a time".into()));
        assert_eq!(parse_str("32 dec"), Err("not a date".into()));
    }

    #[test]
    fn inch_conversion_is_split() {
        let want = parse_str("12 in in cm");
        assert!(want.is_ok());
        assert_eq!(parse_str("12 in cm"), want);
        // A lone `in` after a number is still the inch unit.
        assert!(matches!(
            parse_str("12 in"),
            Ok(Stmt::Expr(Expr::Lit(Value::Num { unit: Some(u), .. }))) if u.name == "in"
        ));
    }
}
