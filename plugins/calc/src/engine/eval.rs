//! Evaluator: an expression tree to a [`Value`], or an error message.

use std::collections::{HashMap, HashSet};

use super::color::{self, Color, Form};
use super::currency;
use super::format;
use super::parser::{self, ColorFn, ColorOp, Expr, Func, FuncN, Op, Phrase, Target};
use super::places;
use super::time::{self, Moment};
use super::units::{self, Dim, Unit};
use super::zones::{self, ZoneId};
use super::{Base, Context, Parts, Value};

/// What a line can see: earlier assignments and the previous result.
#[derive(Default)]
pub struct Env {
    pub vars: HashMap<String, Value>,
    pub prev: Option<Value>,
    /// The variables that hold a percentage (`tax = 13%`), so that `salary - tax` takes 13%
    /// off, as `salary - 13%` does.
    pub percents: HashSet<String>,
    /// Whether `prev` is a percentage.
    pub prev_percent: bool,
    /// The variables that hold a colour written in hex (`c = #44faae`), which an operation
    /// writes in hex as it does the literal (`darken c by 10%`), while alone it shows as
    /// `rgb()`.
    pub hexes: HashSet<String>,
    /// Whether `prev` is a colour written in hex.
    pub prev_hex: bool,
}

/// Rejects NaN and infinity so that no later step quietly turns them into a wrong number.
fn fin(n: f64) -> Result<f64, String> {
    if n.is_nan() {
        Err("not a number".into())
    } else if n.is_infinite() {
        Err("too large".into())
    } else {
        Ok(n)
    }
}

fn plain(number: f64) -> Result<Value, String> {
    Ok(Value::plain(fin(number)?))
}

fn with_unit(number: f64, unit: Option<Unit>) -> Result<Value, String> {
    Ok(Value::with_unit(fin(number)?, unit))
}

/// A share shown as a percentage; its hundredfold must be a number too.
fn percent(share: f64) -> Result<Value, String> {
    fin(share * 100.0)?;
    Ok(Value::Percent(share))
}

/// The number and unit an operand stands for; `moment` is the message for a date.
fn quantity(v: &Value, moment: &str) -> Result<(f64, Option<Unit>), String> {
    v.quantity().ok_or_else(|| moment.to_string())
}

const CANNOT_MULTIPLY: &str = "cannot multiply a date";

/// A travel time is fetched by search and shown; nothing calculates with it.
const ROUTE: &str = "cannot calculate with a travel time";

/// A unit's name for an error message; a plain number reads "a number".
fn unit_name(unit: Option<Unit>) -> &'static str {
    unit.map_or("a number", |u| u.name)
}

/// `15%` and `-15%`, a value shown as a percentage (`0.35 as %`, `1/8 is what %`), or a
/// variable or `prev` that holds one: the left side of `of`, and the one case where `+`/`-`
/// of a percentage does not mean "a share of the left side".
pub fn is_percent(env: &Env, e: &Expr) -> bool {
    match e {
        Expr::Percent(_) | Expr::Convert(_, Target::Percent) => true,
        Expr::Phrase(phrase, _) => matches!(
            phrase,
            Phrase::AsPercentOf | Phrase::WhatPercentOf | Phrase::WhatPercent
        ),
        Expr::Neg(inner) => is_percent(env, inner),
        Expr::Name(name) if env.vars.contains_key(name) => env.percents.contains(name),
        Expr::Name(name) if matches!(name.as_str(), "prev" | "ans") => env.prev_percent,
        _ => false,
    }
}

/// A colour written in hex: a literal (`#44faae`), or a variable or `prev` that holds one.
pub fn written_hex(env: &Env, e: &Expr) -> bool {
    match e {
        Expr::Lit(Value::Color(_)) => true,
        Expr::Name(name) if env.vars.contains_key(name) => env.hexes.contains(name),
        Expr::Name(name) if matches!(name.as_str(), "prev" | "ans") => env.prev_hex,
        _ => false,
    }
}

/// Evaluates a line's expression. A travel time (`time from Paris to Berlin by car`) is a
/// value only as the whole of it, which search fetches and shows: inside anything else it is
/// an error ([`value`]).
pub fn eval(env: &Env, ctx: &Context, e: &Expr) -> Result<Value, String> {
    match e {
        Expr::Route(route) => Ok(Value::Route(*route)),
        _ => value(env, ctx, e),
    }
}

/// Evaluates an expression that is not a whole line's travel time.
fn value(env: &Env, ctx: &Context, e: &Expr) -> Result<Value, String> {
    match e {
        Expr::Lit(v) => Ok(*v),
        Expr::Radix(n) => plain(*n),
        Expr::Name(name) => name_value(env, ctx, name),
        Expr::Juxtaposed(name) if name == "pi" || env.vars.contains_key(name) => {
            name_value(env, ctx, name)
        }
        Expr::Juxtaposed(name) => Err(format!("unexpected '{name}'")),
        Expr::Neg(inner) => {
            let v = value(env, ctx, inner)?;
            let what = if is_color(&v) { "color" } else { "date" };
            let (n, unit) = quantity(&v, &format!("cannot negate a {what}"))?;
            with_unit(-n, unit)
        }
        Expr::Factorial(inner) => match value(env, ctx, inner)?.quantity() {
            Some((n, None)) if n.fract() == 0.0 && (0.0..=170.0).contains(&n) => {
                plain((1..=n as u32).map(f64::from).product())
            }
            _ => Err("factorial needs a whole number from 0 to 170".into()),
        },
        Expr::Percent(inner) => {
            let (n, unit) = quantity(&value(env, ctx, inner)?, PERCENT_PLAIN)?;
            if unit.is_some() {
                return Err(PERCENT_PLAIN.into());
            }
            plain(n / 100.0)
        }
        Expr::Of(left, right) => {
            if !is_percent(env, left) {
                return Err("'of' needs a percentage on its left".into());
            }
            let (share, _) = quantity(&value(env, ctx, left)?, PERCENT_PLAIN)?;
            let whole = value(env, ctx, right)?;
            if is_color(&whole) {
                return Err(color_binary(Op::Mul));
            }
            let (whole, unit) = quantity(&whole, CANNOT_MULTIPLY)?;
            with_unit(share * whole, unit)
        }
        Expr::Bin(op, left, right) => {
            let (a, b) = (value(env, ctx, left)?, value(env, ctx, right)?);
            if is_color(&a) || is_color(&b) {
                return Err(color_binary(*op));
            }
            let (Some(a), Some(b)) = (a.quantity(), b.quantity()) else {
                return moment_binary(*op, a, b);
            };
            // `80 + 15%` is 80 plus 15% of 80 and `80 - -10%` is 80 plus 10% of 80, but
            // `15% + 5%` is plain addition.
            if matches!(op, Op::Add | Op::Sub) && is_percent(env, right) && !is_percent(env, left) {
                let sign = if *op == Op::Add { 1.0 } else { -1.0 };
                return with_unit(a.0 * (1.0 + sign * b.0), a.1);
            }
            binary(ctx, *op, a, b)
        }
        Expr::Call(func, arg) => match value(env, ctx, arg)?.quantity() {
            Some(q) => call(*func, q),
            None => Err(format!("{} needs a plain number", func.name())),
        },
        Expr::CallN(func, args) => call_n(env, ctx, *func, args),
        Expr::Nearest(inner, step) => match value(env, ctx, inner)?.quantity() {
            Some((n, unit)) => with_unit((n / step).round() * step, unit),
            None => Err("'to nearest' needs a number".into()),
        },
        Expr::Convert(inner, target)
            if relative_day(env, inner).is_some() && target_zone(*target).is_some() =>
        {
            let offset = relative_day(env, inner).expect("checked by the guard");
            let zone = target_zone(*target).expect("checked by the guard");
            Ok(Value::Moment(time::day_in(ctx, offset, zone)?))
        }
        Expr::Convert(inner, target) => convert(ctx, value(env, ctx, inner)?, *target),
        Expr::Phrase(phrase, args) => self::phrase(env, ctx, *phrase, args),
        Expr::ColorCall { func, args, alpha } => color_call(env, ctx, *func, args, alpha),
        Expr::ColorOp(op, args) => color_op(env, ctx, *op, args),
        Expr::Distance(a, b) => {
            let end = |point: &Option<places::Point>| point.map_or_else(|| ctx.location(), Ok);
            Ok(Value::Distance {
                number: places::km(end(a)?, end(b)?),
                unit: super::km_unit(),
            })
        }
        // Only the whole line is a travel time (see `eval`): nothing calculates with one.
        Expr::Route(_) => Err(ROUTE.into()),
        Expr::Clock { hour, minute, zone } => {
            let zone = zone.unwrap_or_else(|| home(ctx));
            Ok(Value::Moment(time::at_clock(ctx, *hour, *minute, zone)?))
        }
        Expr::Date { day, month, year } => {
            Ok(Value::Moment(time::on_date(ctx, *day, *month, *year)?))
        }
        Expr::Until(unit, target) | Expr::Since(unit, target) => {
            ctx.mark_zone();
            let since = matches!(e, Expr::Since(..));
            // A month alone is its 1st, and like a date with no year it rolls over to the
            // coming (or, for `since`, the past) one.
            let (moment, roll) = match month_alone(env, target) {
                Some(month) => (time::on_date(ctx, 1, month, None)?, true),
                None => match value(env, ctx, target)? {
                    Value::Moment(m) => (m, matches!(**target, Expr::Date { year: None, .. })),
                    _ => {
                        let word = if since { "since" } else { "until" };
                        return Err(format!("'{word}' needs a date"));
                    }
                },
            };
            if since {
                time::since(ctx, *unit, moment, roll)
            } else {
                time::until(ctx, *unit, moment, roll)
            }
        }
        Expr::Left(unit, current) => time::left(ctx, *unit, *current),
        Expr::WorkdaysIn { month, year } => time::workdays_in(ctx, *month, *year),
        Expr::Week { week, year } => time::iso_week(ctx, *week, *year),
        Expr::Weekday(day, which) => Ok(Value::Moment(time::weekday(ctx, *day, *which)?)),
        Expr::Relative { duration, ago } => relative(env, ctx, duration, *ago),
        Expr::Interval(from, to) => between(env, ctx, from, to),
        Expr::Later(base, span) => match value(env, ctx, base)? {
            moment @ Value::Moment(_) => moment_binary(Op::Add, moment, value(env, ctx, span)?),
            // What `in` said before it could add, as a variable holding no date says.
            _ => Err("expected a unit after 'in'".into()),
        },
        Expr::ZoneDiff(zone) => time::offset_diff(ctx, *zone),
        Expr::Stamp {
            seconds,
            local: true,
        } => Ok(Value::Moment(time::local(ctx, *seconds)?)),
        Expr::Stamp { seconds, .. } => Ok(Value::Moment(Moment {
            unix: *seconds,
            zone: home(ctx),
            date_only: false,
        })),
    }
}

/// The month a name alone stands for (`march`), unless a variable has that name.
fn month_alone(env: &Env, e: &Expr) -> Option<u8> {
    match e {
        Expr::Name(name) if !env.vars.contains_key(name) => time::month(name),
        _ => None,
    }
}

/// `in 3 days`, `35 days ago`: a day or longer counts from today and gives a date, a shorter
/// duration from now and gives a date and time (as `today + 3 days` and `now + 2 h` do).
fn relative(env: &Env, ctx: &Context, duration: &Expr, ago: bool) -> Result<Value, String> {
    let (n, unit) = match value(env, ctx, duration)?.quantity() {
        Some((n, Some(unit))) if unit.dim == Dim::Time => (n, unit),
        _ => return Err("expected a duration".into()),
    };
    let from = if unit.factor >= DAY {
        time::day(ctx, 0)?
    } else {
        time::now(ctx)
    };
    let n = if ago { -n } else { n };
    Ok(Value::Moment(time::add(from, n, unit)?))
}

/// Seconds in a day.
const DAY: f64 = 86_400.0;

/// `10pm to 2am` (a day later when the second clock time is earlier), `from 1 dec to 25 dec`,
/// or `from 1700000000 to 1700003600` (unix seconds, from 2001 on: smaller numbers are no
/// time), as a duration. A weekday at the end is the first on or after the start's date:
/// `from monday to friday` is 4 days.
fn between(env: &Env, ctx: &Context, from: &Expr, to: &Expr) -> Result<Value, String> {
    let clocks = matches!(from, Expr::Clock { .. }) && matches!(to, Expr::Clock { .. });
    let start = value(env, ctx, from)?;
    let end = match (&start, coming_weekday(env, to)) {
        (Value::Moment(a), Some(day)) if a.date_only => Value::Moment(time::weekday_from(*a, day)?),
        _ => value(env, ctx, to)?,
    };
    match (start, end) {
        (Value::Moment(a), Value::Moment(b)) => {
            let day = units::lookup("day").expect("`day` is a unit");
            let b = if clocks && b.unix < a.unix {
                time::add(b, 1.0, day)?
            } else {
                b
            };
            time::between(b, a)
        }
        (a, b) => match (a.quantity(), b.quantity()) {
            (Some((a, None)), Some((b, None))) if a >= UNIX_FROM && b >= UNIX_FROM => {
                whole_duration(fin(b - a)?)
            }
            (Some((_, None)), Some((_, None))) => {
                Err("'from … to' needs two dates or two unix times".into())
            }
            _ => Err("'from … to' needs two dates or two numbers".into()),
        },
    }
}

/// The smallest number `from … to` reads as a unix time (2001-09-09): below it a number is
/// more likely a year or a count (`from 2020 to 2026`, `from 1 to 10`).
const UNIX_FROM: f64 = 1e9;

/// `seconds` in the largest of days, hours, minutes and seconds that counts it whole.
fn whole_duration(seconds: f64) -> Result<Value, String> {
    let unit = ["day", "h", "min", "s"]
        .into_iter()
        .map(|name| units::lookup(name).expect("a time unit"))
        .find(|unit| (seconds / unit.factor).fract() == 0.0)
        .unwrap_or_else(|| units::lookup("s").expect("`s` is a unit"));
    with_unit(seconds / unit.factor, Some(unit))
}

const PERCENT_PLAIN: &str = "a percentage needs a plain number";

/// A percentage phrase. Units and currencies flow through: `15% tip on $80` is in USD.
fn phrase(env: &Env, ctx: &Context, phrase: Phrase, args: &[Expr]) -> Result<Value, String> {
    let word = phrase.word();
    let operand = |e: &Expr| -> Result<Quantity, String> {
        value(env, ctx, e)?
            .quantity()
            .ok_or_else(|| format!("'{word}' needs numbers"))
    };
    // The share a percentage operand stands for.
    let share = |e: &Expr| -> Result<f64, String> {
        if !is_percent(env, e) {
            return Err(format!("'{word}' needs a percentage"));
        }
        Ok(operand(e)?.0)
    };
    match (phrase, args) {
        (Phrase::Off | Phrase::On | Phrase::Tip | Phrase::Decrease | Phrase::Increase, [p, b]) => {
            let p = share(p)?;
            let (n, unit) = operand(b)?;
            let sign = if matches!(phrase, Phrase::Off | Phrase::Decrease) {
                -1.0
            } else {
                1.0
            };
            with_unit(n * (1.0 + sign * p), unit)
        }
        // The tax contained in a gross amount.
        (Phrase::Vat, [p, gross]) => {
            let p = share(p)?;
            let (g, unit) = operand(gross)?;
            with_unit(g - g / (1.0 + p), unit)
        }
        (Phrase::AsPercentOf | Phrase::WhatPercentOf, [part, whole]) => {
            percent(ratio(ctx, operand(part)?, operand(whole)?)?)
        }
        (Phrase::WhatPercent, [part]) => match operand(part)? {
            (n, None) => percent(n),
            _ => Err(PERCENT_PLAIN.into()),
        },
        (Phrase::OfWhat, [part, p]) => {
            let (n, unit) = operand(part)?;
            let p = share(p)?;
            if p == 0.0 {
                return Err("division by zero".into());
            }
            with_unit(n / p, unit)
        }
        (Phrase::Split, [whole, parts]) => {
            let (n, unit) = operand(whole)?;
            match operand(parts)? {
                (0.0, None) => Err("division by zero".into()),
                (parts, None) => with_unit(n / parts, unit),
                _ => Err("split needs a plain number of parts".into()),
            }
        }
        (Phrase::Compound(period), [principal, rate, duration]) => {
            let (n, unit) = operand(principal)?;
            let rate = share(rate)?;
            let year = units::lookup("year").expect("`year` is a unit");
            let years = match operand(duration)? {
                (years, None) => years,
                (d, Some(u)) if u.dim == Dim::Time => {
                    units::convert(d, u, year).ok_or_else(|| "not a number".to_string())?
                }
                _ => return Err("'for' needs a duration".into()),
            };
            let k = period.per_year();
            with_unit(n * (1.0 + rate / k).powf(k * years), unit)
        }
        // The parser gives each phrase its operands.
        _ => Err(format!("'{word}' is missing a value")),
    }
}

/// `part` as a share of `whole`, which is counted in `part`'s unit (`750 m` of `3 km`).
fn ratio(
    ctx: &Context,
    (part, part_unit): Quantity,
    (whole, whole_unit): Quantity,
) -> Result<f64, String> {
    let whole = match (part_unit, whole_unit) {
        (None, None) => Some(whole),
        (Some(x), Some(y)) => interval(ctx, whole, y, x)?,
        _ => None,
    }
    .ok_or_else(|| {
        format!(
            "cannot divide {} by {}",
            unit_name(part_unit),
            unit_name(whole_unit)
        )
    })?;
    if whole == 0.0 {
        return Err("division by zero".into());
    }
    Ok(part / whole)
}

fn is_color(v: &Value) -> bool {
    matches!(v, Value::Color(_))
}

/// The error of an operator with a colour on either side.
fn color_binary(op: Op) -> String {
    match op {
        Op::Add => "cannot add a color".into(),
        Op::Sub => "cannot subtract a color".into(),
        Op::Mul => "cannot multiply a color".into(),
        Op::Div => "cannot divide a color".into(),
        Op::Mod => "mod needs plain numbers".into(),
        Op::Pow => "cannot raise a color to a power".into(),
    }
}

/// `rgb(…)`, `hsl(…)`, `oklch(…)`. A value written as a percentage is a share of its
/// range; a hue may carry an angle unit; every other value is a plain number.
fn color_call(
    env: &Env,
    ctx: &Context,
    func: ColorFn,
    args: &[Expr],
    alpha: &Option<Box<Expr>>,
) -> Result<Value, String> {
    let plain_only = || format!("{} needs plain numbers", func.name());
    // The number of an argument and whether it was a percentage.
    let read = |e: &Expr, hue: bool| -> Result<(f64, bool), String> {
        match value(env, ctx, e)? {
            Value::Num {
                number,
                unit: Some(unit),
            } if hue && unit.dim == Dim::Angle => {
                let deg = units::lookup("deg").expect("`deg` is in the table");
                Ok((units::convert(number, unit, deg).unwrap_or(number), false))
            }
            v => match v.quantity() {
                Some((n, None)) => Ok((n, is_percent(env, e))),
                _ => Err(plain_only()),
            },
        }
    };
    let a = match alpha {
        Some(e) => read(e, false)?.0,
        None => 1.0,
    };
    let hue_first = matches!(func, ColorFn::Hsl | ColorFn::Hwb);
    let hue_last = matches!(func, ColorFn::Lch | ColorFn::Oklch);
    let (x, xp) = read(&args[0], hue_first)?;
    let (y, yp) = read(&args[1], false)?;
    let (z, zp) = read(&args[2], hue_last)?;
    // A percentage stands for a share of `full`; a plain number is itself.
    let scaled = |n: f64, p: bool, full: f64| if p { n * full } else { n };
    // A plain number is a percentage too (as in `hsl(32, 100, 50)`).
    let share = |n: f64, p: bool| if p { n } else { n / 100.0 };
    let color = match func {
        ColorFn::Rgb => color::from_rgb(
            scaled(x, xp, 255.0),
            scaled(y, yp, 255.0),
            scaled(z, zp, 255.0),
            a,
        ),
        ColorFn::Hsl => color::from_hsl(x, share(y, yp), share(z, zp), a),
        ColorFn::Hwb => color::from_hwb(x, share(y, yp), share(z, zp), a),
        // CSS Color 4's ranges: 100% is L 100 and a, b 125 (Lab), C 150 (LCH).
        ColorFn::Lab => color::from_lab(
            scaled(x, xp, 100.0),
            scaled(y, yp, 125.0),
            scaled(z, zp, 125.0),
            a,
        ),
        ColorFn::Lch => color::from_lch(scaled(x, xp, 100.0), scaled(y, yp, 150.0), z, a),
        // 100% is L 1 and a, b 0.4.
        ColorFn::Oklab => color::from_oklab(x, scaled(y, yp, 0.4), scaled(z, zp, 0.4), a),
        ColorFn::Oklch => color::from_oklch(x, y, z, a),
        ColorFn::Cmyk => {
            let (k, kp) = read(&args[3], false)?;
            color::from_cmyk(share(x, xp), share(y, yp), share(z, zp), share(k, kp), a)
        }
    };
    Ok(Value::Color(Color {
        form: Form::Hex,
        ..color
    }))
}

/// An operation on colours. A colour written in hex keeps that form, through a variable or
/// `prev` too (alone it shows as `rgb()`); any other keeps its own.
fn color_op(env: &Env, ctx: &Context, op: ColorOp, args: &[Expr]) -> Result<Value, String> {
    let word = op.word();
    // `hue = 20%` then `hue of 80`: a variable of the component's name wins.
    if matches!(
        op,
        ColorOp::Hue | ColorOp::Saturation | ColorOp::Lightness | ColorOp::Alpha
    ) && env.vars.contains_key(word)
    {
        let of = Expr::Of(Box::new(Expr::Name(word.into())), Box::new(args[0].clone()));
        return value(env, ctx, &of);
    }
    let colour = |e: &Expr| -> Result<Option<Color>, String> {
        Ok(match (e, value(env, ctx, e)?) {
            (e, Value::Color(c)) if written_hex(env, e) => Some(Color {
                form: Form::Hex,
                ..c
            }),
            (_, Value::Color(c)) => Some(c),
            _ => None,
        })
    };
    let one = |e: &Expr| colour(e)?.ok_or_else(|| format!("{word} needs a color"));
    // The share a percentage operand stands for.
    let share = |e: &Expr| -> Result<f64, String> {
        match value(env, ctx, e)?.quantity() {
            Some((n, None)) if is_percent(env, e) => Ok(n),
            _ => Err(format!("{word} needs a percentage")),
        }
    };
    let color = |c: Color| Ok(Value::Color(c));
    match (op, args) {
        (ColorOp::At, [c, p]) => {
            let c = one(c)?;
            color(Color {
                a: share(p)?.clamp(0.0, 1.0),
                ..c
            })
        }
        (ColorOp::Lighten | ColorOp::Darken, [c, p]) => {
            let sign = if op == ColorOp::Darken { -1.0 } else { 1.0 };
            color(color::lighten(&one(c)?, sign * share(p)?))
        }
        (ColorOp::Saturate | ColorOp::Desaturate, [c, p]) => {
            let sign = if op == ColorOp::Desaturate { -1.0 } else { 1.0 };
            color(color::saturate(&one(c)?, sign * share(p)?))
        }
        (ColorOp::Invert, [c]) => color(color::invert(&one(c)?)),
        (ColorOp::Complement, [c]) => color(color::complement(&one(c)?)),
        (ColorOp::Mix | ColorOp::Contrast, [.., x, y]) => {
            let (Some(x), Some(y)) = (colour(x)?, colour(y)?) else {
                return Err(format!("{word} needs two colors"));
            };
            if op == ColorOp::Contrast {
                return Ok(Value::Contrast(color::contrast(&x, &y)));
            }
            let p = match args {
                [p, _, _] => share(p)?,
                _ => 0.5,
            };
            color(color::mix(&x, &y, p))
        }
        (ColorOp::Hue, [c]) => {
            let deg = units::lookup("deg").expect("`deg` is in the table");
            with_unit(color::hsl(&one(c)?).0, Some(deg))
        }
        (ColorOp::Saturation, [c]) => percent(color::hsl(&one(c)?).1),
        (ColorOp::Lightness, [c]) => percent(color::hsl(&one(c)?).2),
        (ColorOp::Alpha, [c]) => plain(one(c)?.a),
        // The parser gives each operation its operands.
        _ => Err(format!("{word} is missing a value")),
    }
}

/// The user's zone, noted as used.
fn home(ctx: &Context) -> ZoneId {
    ctx.mark_zone();
    ctx.zone
}

/// `in` / `to` / `as` a target. A city distance converted to another length stays one
/// (shown rounded); in any other target it is its number and unit.
fn convert(ctx: &Context, value: Value, target: Target) -> Result<Value, String> {
    if let Value::Distance { number, unit } = value {
        return match convert(ctx, Value::with_unit(number, Some(unit)), target)? {
            Value::Num {
                number,
                unit: Some(unit),
            } if unit.dim == Dim::Length => Ok(Value::Distance { number, unit }),
            other => Ok(other),
        };
    }
    if let Target::UnitAt(to, ppi) = target {
        return match value {
            Value::Num {
                number,
                unit: Some(unit),
            } if screen_meets_length(unit, to) => {
                let n = screen_convert(ctx, number, unit, to, Some(ppi))?;
                with_unit(n, Some(to))
            }
            // Between two screen units the resolution says nothing (`16 px in rem at 96 ppi`).
            Value::Num {
                unit: Some(unit), ..
            } if unit.dim == Dim::Screen && to.dim == Dim::Screen => {
                convert(ctx, value, Target::Unit(to))
            }
            Value::Num { .. } => Err("a resolution only applies between px and a length".into()),
            _ => convert(ctx, value, Target::Unit(to)),
        };
    }
    let quantity = value.quantity();
    let from = |to: &str| match quantity {
        Some((_, Some(unit))) => format!("cannot convert {} to {to}", unit.name),
        _ => format!("cannot convert a plain number to {to}"),
    };
    let of_color = |to: &str| Err(format!("cannot convert a color to {to}"));
    if let Value::Span(..) = value {
        return Err("cannot convert a week".into());
    }
    match (target, value) {
        (Target::Color(form), Value::Color(c)) => Ok(Value::Color(Color { form, ..c })),
        (Target::Color(form), _) => Err(format!("{} needs a color", parser::form_word(form))),
        (Target::Percent, _) => match quantity {
            Some((n, None)) => percent(n),
            _ => Err(PERCENT_PLAIN.into()),
        },
        (Target::Fraction { improper }, _) => fraction(quantity, improper),
        // `90 s to mixed`; a plain number is a mixed fraction, as it always was.
        (Target::Mixed(Parts::Auto), _) => match quantity {
            Some((_, None)) => fraction(quantity, false),
            Some((number, Some(unit))) if unit.dim == Dim::Time => Ok(Value::Mixed {
                number,
                unit,
                parts: Parts::Auto,
            }),
            _ => Err("mixed needs a duration".into()),
        },
        // `100 months in years and months`: the value in the first unit, shown in parts.
        (Target::Mixed(parts @ Parts::Units([Some(first), ..])), _) => {
            match convert(ctx, value, Target::Unit(*first))? {
                Value::Num {
                    number,
                    unit: Some(unit),
                } => Ok(Value::Mixed {
                    number,
                    unit,
                    parts,
                }),
                _ => Err(format!("cannot convert a date to {}", first.name)),
            }
        }
        // The parser gives the first unit.
        (Target::Mixed(Parts::Units([None, ..])), _) => Err("expected a unit".into()),
        (Target::Sci, _) => match quantity {
            Some((n, None)) => Ok(Value::Sci(n)),
            _ => Err("scientific notation needs a plain number".into()),
        },
        (Target::Base(Some(Base::HEX)), Value::Color(c)) => Ok(Value::Color(Color {
            form: Form::Hex,
            ..c
        })),
        (Target::Unit(to), Value::Color(_)) => of_color(to.name),
        (Target::Zone(zone), Value::Color(_)) => of_color(zones::name(zone)),
        (Target::Date, Value::Color(_)) => of_color("a date"),
        (Target::Unix, Value::Color(_)) => of_color("unix"),
        (Target::Base(base), _) => to_base(value, base),
        (Target::Unit(to), Value::Moment(_)) => match target_zone(target) {
            Some(zone) => convert(ctx, value, Target::Zone(zone)),
            None => Err(format!("cannot convert a date to {}", to.name)),
        },
        (Target::Unit(to), _) => {
            let Some((number, Some(unit))) = quantity else {
                return Err(from(to.name));
            };
            let converted = if both_currencies(unit, to) {
                rate_convert(ctx, number, unit, to).map(Some)?
            } else if unit.dim == Dim::Screen || to.dim == Dim::Screen {
                if screen_meets_length(unit, to) {
                    screen_convert(ctx, number, unit, to, None).map(Some)?
                } else {
                    units::convert(number, rescale(ctx, unit), rescale(ctx, to))
                }
            } else {
                units::convert(number, unit, to)
            };
            let n =
                converted.ok_or_else(|| format!("cannot convert {} to {}", unit.name, to.name))?;
            with_unit(n, Some(to))
        }
        // A date stays that date; a moment is the same instant, shown with the time there.
        (Target::Zone(zone), Value::Moment(m)) if m.date_only => {
            Ok(Value::Moment(time::date_in(m, zone)?))
        }
        (Target::Zone(zone), Value::Moment(m)) => Ok(Value::Moment(Moment { zone, ..m })),
        (Target::Zone(zone), _) => Err(from(zones::name(zone))),
        (Target::Date, Value::Moment(_)) => Ok(value),
        (Target::Date, _) => match quantity {
            Some((seconds, None)) => {
                // Unix seconds from the epoch, range-checked like any added time.
                let epoch = Moment {
                    unix: 0,
                    zone: home(ctx),
                    date_only: false,
                };
                let second = units::lookup("s").expect("`s` is a unit");
                Ok(Value::Moment(time::add(epoch, seconds.floor(), second)?))
            }
            _ => Err(from("a date")),
        },
        (Target::Unix, Value::Moment(m)) => plain(m.unix as f64),
        (Target::Unix, _) => Err(from("unix")),
        (Target::UnitAt(..), _) => unreachable!("handled before the match"),
    }
}

/// The zone a target names for a date: a zone, or a data unit whose name is also one
/// (`now in gb`: lower-case `gb` is a gigabyte, but a date in it is Britain, as it was
/// before the data sizes took the name).
fn target_zone(target: Target) -> Option<ZoneId> {
    match target {
        Target::Zone(zone) => Some(zone),
        Target::Unit(unit) if unit.dim == Dim::Data => zones::find(unit.name),
        _ => None,
    }
}

/// `as fraction`, `as improper`: a plain number shown as a fraction.
fn fraction(quantity: Option<Quantity>, improper: bool) -> Result<Value, String> {
    match quantity {
        Some((number, None)) => {
            format::fraction(number, improper).map_err(|()| "no simple fraction")?;
            Ok(Value::Fraction { number, improper })
        }
        _ => Err("a fraction needs a plain number".into()),
    }
}

fn both_currencies(a: Unit, b: Unit) -> bool {
    a.dim == Dim::Currency && b.dim == Dim::Currency
}

/// `number` of currency `from` in currency `to`, through USD. A conversion that needs a feed
/// marks it as used, found or not; one between a currency and itself or USD needs none.
fn rate_convert(ctx: &Context, number: f64, from: Unit, to: Unit) -> Result<f64, String> {
    if from.name == to.name {
        return Ok(number);
    }
    ctx.mark_rate(from.name);
    ctx.mark_rate(to.name);
    let (from, to) = (ctx.rates.usd_worth(from.name), ctx.rates.usd_worth(to.name));
    Ok(number * from? / to?)
}

/// `unit`, with `rem` and `em` worth the context's base in pixels.
fn rescale(ctx: &Context, unit: Unit) -> Unit {
    match unit.name {
        "rem" | "em" => Unit {
            factor: ctx.rem,
            ..unit
        },
        _ => unit,
    }
}

/// Whether one of the units is a screen size and the other a length.
fn screen_meets_length(a: Unit, b: Unit) -> bool {
    matches!(
        (a.dim, b.dim),
        (Dim::Screen, Dim::Length) | (Dim::Length, Dim::Screen)
    )
}

/// `number` of `from` in `to` where one is a screen size and the other a length: an inch is
/// `ppi` pixels, and without a resolution there is no answer.
fn screen_convert(
    ctx: &Context,
    number: f64,
    from: Unit,
    to: Unit,
    ppi: Option<f64>,
) -> Result<f64, String> {
    let screen = if from.dim == Dim::Screen { from } else { to };
    let ppi = ppi.ok_or_else(|| format!("{} needs a resolution: add 'at 96 ppi'", screen.name))?;
    let inch = units::lookup("in").expect("`in` is a unit");
    let px = units::lookup("px").expect("`px` is a unit");
    let (from, to) = (rescale(ctx, from), rescale(ctx, to));
    let n = if from.dim == Dim::Screen {
        let inches = number * from.factor / ppi;
        units::convert(inches, inch, to)
    } else {
        let pixels = units::convert(number, from, inch).map(|i| i * ppi);
        pixels.and_then(|p| units::convert(p, px, to))
    };
    n.ok_or_else(|| format!("cannot convert {} to {}", from.name, to.name))
}

/// A difference or a size `number` of `from` counted in `to`, which is `None` when the
/// dimensions differ: the conversion for `+`, `-` and `/`. Currencies go through the rates.
fn interval(ctx: &Context, number: f64, from: Unit, to: Unit) -> Result<Option<f64>, String> {
    if both_currencies(from, to) {
        rate_convert(ctx, number, from, to).map(Some)
    } else {
        Ok(units::convert_interval(
            number,
            rescale(ctx, from),
            rescale(ctx, to),
        ))
    }
}

/// `+`, `-`, `*`, `/`, `^` and `mod` where one side is a moment.
fn moment_binary(op: Op, a: Value, b: Value) -> Result<Value, String> {
    let time_unit = |v: &Value| match v.quantity() {
        Some((n, Some(unit))) if unit.dim == Dim::Time => Some((n, unit)),
        _ => None,
    };
    let what = |v: &Value| unit_name(v.quantity().and_then(|(_, unit)| unit));
    match (op, a, b) {
        (_, Value::Span(..), _) | (_, _, Value::Span(..)) => {
            Err("cannot calculate with a week".into())
        }
        (Op::Add, Value::Moment(_), Value::Moment(_)) => Err("cannot add two dates".into()),
        (Op::Sub, Value::Moment(x), Value::Moment(y)) => time::between(x, y),
        (Op::Add | Op::Sub, Value::Moment(m), other) => match time_unit(&other) {
            Some((n, unit)) => {
                let n = if op == Op::Add { n } else { -n };
                Ok(Value::Moment(time::add(m, n, unit)?))
            }
            None => Err(format!("cannot add a date and {}", what(&other))),
        },
        (Op::Add, other, Value::Moment(m)) => match time_unit(&other) {
            Some((n, unit)) => Ok(Value::Moment(time::add(m, n, unit)?)),
            None => Err(format!("cannot add a date and {}", what(&other))),
        },
        (Op::Sub, other, _) => Err(format!("cannot subtract a date from {}", what(&other))),
        _ => Err(CANNOT_MULTIPLY.into()),
    }
}

/// The largest whole number shown in another base: 2^53, where `f64` stops being exact.
const MAX_BASED: f64 = 9_007_199_254_740_992.0;

/// `255 in hex`: a plain whole number in a base, or (for `decimal`) a plain number as is.
fn to_base(value: Value, base: Option<Base>) -> Result<Value, String> {
    let word = parser::base_word(base);
    let Some((number, None)) = value.quantity() else {
        return Err(format!("{word} needs a plain number"));
    };
    let Some(base) = base else {
        return plain(number);
    };
    if number.fract() != 0.0 {
        return Err(format!("{word} needs a whole number"));
    }
    if number.abs() > MAX_BASED {
        return Err(format!("too large for {word}"));
    }
    Ok(Value::Based { number, base })
}

/// `now` and `time` (`None`), or `today`, `tomorrow` and `yesterday` (the day offset), in
/// any case.
pub fn time_word(name: &str) -> Option<Option<i64>> {
    [
        ("now", None),
        ("time", None),
        ("today", Some(0)),
        ("tomorrow", Some(1)),
        ("yesterday", Some(-1)),
    ]
    .into_iter()
    .find(|(word, _)| name.eq_ignore_ascii_case(word))
    .map(|(_, offset)| offset)
}

/// The day offset of `today`, `tomorrow` or `yesterday` written alone (not a variable of
/// that name).
fn relative_day(env: &Env, e: &Expr) -> Option<i64> {
    match e {
        Expr::Name(name) if !env.vars.contains_key(name) => time_word(name).flatten(),
        _ => None,
    }
}

/// The weekday of a weekday's name written alone (`friday`, not a variable of that name).
fn coming_weekday(env: &Env, e: &Expr) -> Option<u8> {
    match e {
        Expr::Name(name) if !env.vars.contains_key(name) && time_word(name).is_none() => {
            time::weekday_word(name)
        }
        _ => None,
    }
}

fn name_value(env: &Env, ctx: &Context, name: &str) -> Result<Value, String> {
    match name {
        "pi" => plain(std::f64::consts::PI),
        "e" => plain(std::f64::consts::E),
        "prev" | "ans" => env.prev.ok_or_else(|| "no previous result".to_string()),
        _ => match env.vars.get(name) {
            Some(v) => Ok(*v),
            None => match (time_word(name), time::weekday_word(name)) {
                (Some(None), _) => Ok(Value::Moment(time::now(ctx))),
                (Some(Some(offset)), _) => Ok(Value::Moment(time::day(ctx, offset)?)),
                (None, Some(day)) => {
                    Ok(Value::Moment(time::weekday(ctx, day, time::Which::Coming)?))
                }
                _ if units::lookup(name).is_some() => {
                    Err(format!("'{name}' is a unit; put a number before it"))
                }
                _ if currency::lookup(name).is_some() => {
                    Err(format!("'{name}' is a currency; put a number before it"))
                }
                _ if color::named(name).is_some() => Ok(Value::Color(
                    color::named(name).expect("checked by the guard"),
                )),
                _ => Err(format!("unknown name '{name}'")),
            },
        },
    }
}

type Quantity = (f64, Option<Unit>);

/// Fuel per distance next to another unit in `*` or `/` is what it was before it became one
/// unit: litres per 100 km, an area (`8 l/100km * 250 km` is `20 l`).
fn fuel_as_area((n, unit): Quantity, other: Option<Unit>) -> Quantity {
    match (unit, other) {
        (Some(u), Some(o)) if u.dim == Dim::Fuel && u.inverse && o.dim != u.dim => {
            let mm2 = units::lookup("mm2").expect("`mm2` is in the table");
            (n / 100.0, Some(mm2))
        }
        _ => (n, unit),
    }
}

fn binary(ctx: &Context, op: Op, a: Quantity, b: Quantity) -> Result<Value, String> {
    let ((an, au), (bn, bu)) = if matches!(op, Op::Mul | Op::Div) {
        (fuel_as_area(a, b.1), fuel_as_area(b, a.1))
    } else {
        (a, b)
    };
    match op {
        Op::Add | Op::Sub => {
            let (word, sign) = if op == Op::Add {
                ("add", 1.0)
            } else {
                ("subtract", -1.0)
            };
            match (au, bu) {
                (None, None) => plain(an + sign * bn),
                (Some(x), Some(y)) => match interval(ctx, bn, y, x)? {
                    Some(n) => with_unit(an + sign * n, Some(x)),
                    None => Err(format!("cannot {word} {} and {}", x.name, y.name)),
                },
                (x, y) => Err(format!(
                    "cannot {word} {} and {}",
                    unit_name(x),
                    unit_name(y)
                )),
            }
        }
        Op::Mul => match (au, bu) {
            (Some(x), Some(y)) => match units::derive(x, y, false) {
                Some((k, unit)) => with_unit(an * bn * k, Some(unit)),
                None => Err(format!("cannot multiply {} and {}", x.name, y.name)),
            },
            (x, y) => with_unit(an * bn, x.or(y)),
        },
        Op::Div => {
            if bn == 0.0 {
                return Err("division by zero".into());
            }
            match (au, bu) {
                (x, None) => with_unit(an / bn, x),
                (None, Some(y)) => Err(format!("cannot divide a number by {}", y.name)),
                (Some(x), Some(y)) => match interval(ctx, bn, y, x)? {
                    Some(b) => plain(an / b),
                    None => match units::derive(x, y, true) {
                        Some((k, unit)) => with_unit(an / bn * k, Some(unit)),
                        None => Err(format!("cannot divide {} by {}", x.name, y.name)),
                    },
                },
            }
        }
        Op::Mod => {
            if au.is_some() || bu.is_some() {
                return Err("mod needs plain numbers".into());
            }
            if bn == 0.0 {
                return Err("division by zero".into());
            }
            plain(an % bn)
        }
        Op::Pow => {
            if au.is_some() {
                return Err("cannot raise a unit value to a power".into());
            }
            if bu.is_some() {
                return Err("cannot raise to a unit value".into());
            }
            if an == 0.0 && bn < 0.0 {
                return Err("division by zero".into());
            }
            plain(an.powf(bn))
        }
    }
}

/// `min`, `max`, `sum`, `avg`, `gcd`, `lcm` and `round(x, n)`. The values share a dimension;
/// the result is in the first one's unit.
fn call_n(env: &Env, ctx: &Context, func: FuncN, args: &[Expr]) -> Result<Value, String> {
    let name = func.name();
    let mut values: Vec<Quantity> = Vec::new();
    for arg in args {
        match value(env, ctx, arg)?.quantity() {
            Some(q) => values.push(q),
            None => return Err(format!("{name} needs numbers")),
        }
    }
    if func == FuncN::Round {
        return round_to(&values);
    }
    let Some(&(first, unit)) = values.first() else {
        return Err(format!("{name} needs at least one value"));
    };
    let mut numbers = vec![first];
    for &(n, u) in &values[1..] {
        numbers.push(match (unit, u) {
            (None, None) => n,
            (Some(x), Some(y)) => if matches!(func, FuncN::Min | FuncN::Max) {
                // Absolute values, so that 50 C is not 100 F.
                if both_currencies(y, x) {
                    rate_convert(ctx, n, y, x).map(Some)?
                } else {
                    units::convert(n, rescale(ctx, y), rescale(ctx, x))
                }
            } else {
                interval(ctx, n, y, x)?
            }
            .ok_or_else(|| format!("cannot add {} and {}", x.name, y.name))?,
            (x, y) => {
                return Err(format!("cannot add {} and {}", unit_name(x), unit_name(y)));
            }
        });
    }
    match func {
        // The smallest or largest value stays as written, in its own unit.
        FuncN::Min | FuncN::Max => {
            let better = |a: &f64, b: &f64| if func == FuncN::Min { a < b } else { a > b };
            let mut best = 0;
            for (i, n) in numbers.iter().enumerate() {
                if better(n, &numbers[best]) {
                    best = i;
                }
            }
            let (n, unit) = values[best];
            with_unit(n, unit)
        }
        FuncN::Sum => with_unit(numbers.iter().sum(), unit),
        FuncN::Avg => with_unit(numbers.iter().sum::<f64>() / numbers.len() as f64, unit),
        FuncN::Gcd | FuncN::Lcm => {
            if unit.is_some() || numbers.iter().any(|n| n.fract() != 0.0) {
                return Err(format!("{name} needs whole numbers"));
            }
            if numbers.iter().any(|n| n.abs() > MAX_BASED) {
                return Err("too large".into());
            }
            let fold = |a: u128, b: u128| match func {
                FuncN::Gcd => gcd(a, b),
                _ if a == 0 || b == 0 => 0,
                _ => a / gcd(a, b) * b,
            };
            let result = numbers
                .iter()
                .map(|n| n.abs() as u128)
                .reduce(fold)
                .expect("at least one value");
            // An lcm of many large values can leave the range of exact `f64` integers.
            if result as f64 > MAX_BASED {
                return Err("too large".into());
            }
            plain(result as f64)
        }
        FuncN::Round => unreachable!("handled above"),
    }
}

fn gcd(a: u128, b: u128) -> u128 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// `round(x, n)`: x to n decimal places; a negative n rounds to tens, hundreds, and so on.
fn round_to(values: &[Quantity]) -> Result<Value, String> {
    let &[(x, unit), (digits, None)] = values else {
        return Err("round needs a value and a number of digits".into());
    };
    if digits.fract() != 0.0 || digits.abs() > 300.0 {
        return Err("round needs a whole number of digits".into());
    }
    let scale = 10f64.powi(digits.abs() as i32);
    let rounded = if digits >= 0.0 {
        (x * scale).round() / scale
    } else {
        (x / scale).round() * scale
    };
    with_unit(rounded, unit)
}

/// An infinite result is a value the function is not defined at, not "too large".
fn defined(x: f64) -> f64 {
    if x.is_infinite() { f64::NAN } else { x }
}

fn call(func: Func, (n, unit): Quantity) -> Result<Value, String> {
    // These keep the unit; the rest need a plain number.
    match func {
        Func::Abs => return with_unit(n.abs(), unit),
        Func::Round => return with_unit(n.round(), unit),
        Func::Floor => return with_unit(n.floor(), unit),
        Func::Ceil => return with_unit(n.ceil(), unit),
        _ => {}
    }
    // The trigonometric functions take radians, or an angle.
    let n = match unit {
        None => n,
        Some(u)
            if u.dim == Dim::Angle
                && matches!(
                    func,
                    Func::Sin | Func::Cos | Func::Tan | Func::Cot | Func::Sec | Func::Csc
                ) =>
        {
            let rad = units::lookup("rad").expect("`rad` is in the table");
            units::convert(n, u, rad).ok_or_else(|| "not a number".to_string())?
        }
        Some(_) => return Err(format!("{} needs a plain number", func.name())),
    };
    match func {
        Func::Sqrt => plain(n.sqrt()),
        // ln(0) is -inf and a negative argument is NaN; neither is a number to show.
        Func::Ln | Func::Log if n <= 0.0 => Err("not a number".into()),
        Func::Ln => plain(n.ln()),
        Func::Log => plain(n.log10()),
        Func::Sin => plain(n.sin()),
        Func::Cos => plain(n.cos()),
        Func::Tan => plain(n.tan()),
        Func::Cbrt => plain(n.cbrt()),
        Func::Log2 if n <= 0.0 => Err("not a number".into()),
        Func::Log2 => plain(n.log2()),
        Func::Exp => plain(n.exp()),
        Func::Asin | Func::Acos | Func::Atan => {
            let rad = units::lookup("rad").expect("`rad` is in the table");
            let angle = match func {
                Func::Asin => n.asin(),
                Func::Acos => n.acos(),
                _ => n.atan(),
            };
            with_unit(angle, Some(rad))
        }
        Func::Sinh => plain(n.sinh()),
        Func::Cosh => plain(n.cosh()),
        Func::Tanh => plain(n.tanh()),
        Func::Asinh => plain(n.asinh()),
        Func::Acosh => plain(n.acosh()),
        Func::Atanh => plain(defined(n.atanh())),
        Func::Cot => plain(defined(1.0 / n.tan())),
        Func::Sec => plain(1.0 / n.cos()),
        Func::Csc => plain(defined(1.0 / n.sin())),
        Func::Abs | Func::Round | Func::Floor | Func::Ceil => unreachable!("returned above"),
    }
}
