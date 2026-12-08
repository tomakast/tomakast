//! Result formatting.

use super::currency;
use super::units::{self, Dim, Unit};
use super::{Base, Parts, Value};

/// Significant digits kept in a result.
const SIGNIFICANT: usize = 10;

/// Significant digits of a raw result: all an `f64` holds reliably.
const RAW_SIGNIFICANT: usize = 15;

/// Integers up to this print in full, without an exponent.
const MAX_PLAIN_INTEGER: f64 = 1e15;

/// Formats a value: at most 10 significant digits, trailing zeros trimmed, no grouping, the
/// unit after a space. Non-finite numbers cannot come out of the evaluator; they are named
/// here only so that formatting never prints `inf` or `NaN`.
pub fn format(value: &Value) -> String {
    match *value {
        Value::Num { number: n, unit } => match unit {
            Some(unit) if unit.dim == Dim::Currency => {
                format!("{} {}", money(n, currency::is_crypto(unit.name)), unit.name)
            }
            Some(unit) if units::minute_pace(unit) => {
                format!("{} {}", pace(n), unit.name)
            }
            Some(unit) => format!("{} {}", number(n), units::display(unit, n)),
            None => number(n),
        },
        Value::Mixed {
            number,
            unit,
            parts,
        } => mixed(number, unit, parts),
        Value::Based { number, base } => based(number, base),
        Value::Moment(m) => super::time::format(&m),
        Value::Span(from, to) => super::time::format_span(&from, &to),
        Value::Color(c) => super::color::format(&c, c.form),
        Value::Percent(share) => format!("{}%", number(share * 100.0)),
        Value::Fraction {
            number: n,
            improper,
        } => fraction(n, improper).unwrap_or_else(|()| number(n)),
        Value::Sci(n) => sci(n),
        Value::Contrast(ratio) => super::color::format_contrast(ratio),
        // A route's text is its fetched travel time, which the plugin holds, not the engine.
        Value::Route(_) => "…".into(),
        Value::Distance { number: n, unit } => {
            // Too small to show rounded (`in au`) or too large to write whole (`in nm`): as
            // any number.
            if (n != 0.0 && (n * 10.0).round() == 0.0) || n.abs() >= MAX_PLAIN_INTEGER {
                format!("{} {}", number(n), units::display(unit, n))
            } else {
                rounded_distance(n, unit)
            }
        }
    }
}

/// A distance rounded as a trip's is shown: whole units grouped by 3 (`1 051 km`), one
/// decimal below 10 (`4.2 km`), by the distance rounded to that decimal (9.96 km is `10 km`).
pub fn rounded_distance(n: f64, unit: Unit) -> String {
    let tenths = (n * 10.0).round() / 10.0;
    if tenths < 10.0 {
        format!("{tenths:.1} {}", units::display(unit, tenths))
    } else {
        format!(
            "{} {}",
            group(&format!("{n:.0}")),
            units::display(unit, n.round())
        )
    }
}

/// The value as `Copy Raw Result` copies it: a number (plain, or with a unit or currency)
/// unrounded to 15 significant digits, trailing zeros trimmed, no grouping, the unit after a
/// space (`9312.5 RUB`), a percentage the same before its `%`; any other kind of value (a
/// date, a colour, a fraction, parts, a base) its shown form, as [`format`] writes it.
pub fn raw(value: &Value) -> String {
    match *value {
        Value::Num { number: n, unit } => match unit {
            Some(unit) if unit.dim == Dim::Currency => format!("{} {}", raw_number(n), unit.name),
            Some(unit) => format!("{} {}", raw_number(n), units::display(unit, n)),
            None => raw_number(n),
        },
        Value::Distance { number: n, unit } => {
            format!("{} {}", raw_number(n), units::display(unit, n))
        }
        Value::Percent(share) => format!("{}%", raw_number(share * 100.0)),
        _ => format(value),
    }
}

/// Minutes as `m:ss`, rounded to the second (`5:00`, `9:39`); from a billion minutes on,
/// as a number.
fn pace(minutes: f64) -> String {
    if minutes.abs() >= 1e9 {
        return number(minutes);
    }
    let seconds = (minutes.abs() * 60.0).round() as u64;
    let sign = if minutes < 0.0 && seconds > 0 {
        "-"
    } else {
        ""
    };
    format!("{sign}{}:{:02}", seconds / 60, seconds % 60)
}

/// `number` of `unit` in parts (`2 h 25 min`, `8 years 4 months`), largest first: each part
/// but the last whole, the last rounded as any number is, the parts that are zero left out
/// (but one, when all are). A part within rounding of the next whole number is that number,
/// so that `72 in` is `6 ft`, not `5 ft 12 in`.
fn mixed(n: f64, unit: Unit, parts: Parts) -> String {
    let list: Vec<Unit> = match parts {
        Parts::Auto => ["day", "h", "min", "s"]
            .into_iter()
            .map(|name| units::lookup(name).expect("a time unit"))
            .collect(),
        Parts::Units(units) => units.into_iter().flatten().copied().collect(),
    };
    let (last, wholes) = list.split_last().expect("at least one unit");
    let total = n.abs() * unit.factor;
    let mut rest = total;
    let mut out = Vec::new();
    for part in wholes {
        let q = rest / part.factor;
        let whole = if (q - q.round()).abs() <= 1e-9 * q.abs().max(1.0) {
            q.round()
        } else {
            q.floor()
        };
        rest -= whole * part.factor;
        if rest <= total * 1e-10 {
            rest = 0.0;
        }
        if whole > 0.0 {
            out.push(format!(
                "{} {}",
                number(whole),
                units::display(*part, whole)
            ));
        }
    }
    let q = rest / last.factor;
    if out.is_empty() || q > 0.0 {
        out.push(format!("{} {}", number(q), units::display(*last, q)));
    }
    let sign = if n < 0.0 { "-" } else { "" };
    format!("{sign}{}", out.join(" "))
}

/// The largest denominator of a fraction.
const MAX_DENOMINATOR: u128 = 10_000;

/// `x` as a fraction: mixed (`1 3/4`, the sign before the whole part) or improper (`7/4`); a
/// whole number prints plain. The fraction is the first convergent of `x`'s continued
/// fraction within `1e-9 · max(1, |x|)` of it, with a denominator up to 10 000; `Err` when
/// there is none.
pub fn fraction(x: f64, improper: bool) -> Result<String, ()> {
    if !x.is_finite() {
        return Err(());
    }
    if x.fract() == 0.0 {
        return Ok(number(x));
    }
    let (n, d) = convergent(x.abs()).ok_or(())?;
    let sign = if x < 0.0 { "-" } else { "" };
    Ok(match (n / d, n % d) {
        (whole, 0) => format!("{sign}{whole}"),
        (0, _) => format!("{sign}{n}/{d}"),
        _ if improper => format!("{sign}{n}/{d}"),
        (whole, rest) => format!("{sign}{whole} {rest}/{d}"),
    })
}

/// The numerator and denominator of the first convergent of `x` (positive, not whole) close
/// enough to it, or `None` when the denominator would pass [`MAX_DENOMINATOR`] first. A
/// convergent of 0 is never close enough: a tiny value is no simple fraction, not `0`.
fn convergent(x: f64) -> Option<(u128, u128)> {
    let tolerance = 1e-9 * x.max(1.0);
    // The two convergents before the current one, numerator and denominator.
    let (mut p0, mut q0, mut p1, mut q1) = (0u128, 1u128, 1u128, 0u128);
    let mut rest = x;
    loop {
        let a = rest.floor();
        // `as` saturates: a huge term only makes the denominator too large.
        let term = a as u128;
        let p = term.saturating_mul(p1).saturating_add(p0);
        let q = term.saturating_mul(q1).saturating_add(q0);
        if q > MAX_DENOMINATOR {
            return None;
        }
        if p > 0 && (p as f64 / q as f64 - x).abs() <= tolerance {
            return Some((p, q));
        }
        (p0, q0, p1, q1) = (p1, q1, p, q);
        rest = 1.0 / (rest - a);
    }
}

/// `x` in scientific notation: a mantissa of at most 10 significant digits, trailing zeros
/// trimmed, and the exponent (`1.5e6`, `1.2e-4`).
pub fn sci(x: f64) -> String {
    let text = format!("{:.*e}", SIGNIFICANT - 1, x);
    let (mantissa, exp) = text.split_once('e').expect("`{:e}` always has an exponent");
    format!("{}e{exp}", trim(mantissa))
}

/// The number part of an amount of money. Fiat has 2 decimals, but one below 0.01 (not 0) is
/// shown as crypto is: 8 significant digits with trailing zeros trimmed. The integer part is
/// grouped by 3 with a space. From 1e15 up it is [`number`]'s.
pub fn money(x: f64, crypto: bool) -> String {
    if x.abs() >= MAX_PLAIN_INTEGER || !x.is_finite() {
        return number(x);
    }
    if x == 0.0 {
        return if crypto { "0" } else { "0.00" }.into();
    }
    let text = if crypto || x.abs() < 0.01 {
        // Round first: the exponent of the rounded value says how many decimals are left.
        let sci = format!("{:.*e}", MONEY_DIGITS - 1, x);
        let (mantissa, exp) = sci.split_once('e').expect("`{:e}` always has an exponent");
        let exp: i32 = exp.parse().expect("`{:e}` exponent is an integer");
        if exp < -MONEY_MIN_EXP {
            return format!("{}e{exp}", trim(mantissa));
        }
        let decimals = (MONEY_DIGITS as i32 - 1 - exp).max(0) as usize;
        trim(&format!("{x:.decimals$}"))
    } else {
        format!("{x:.2}")
    };
    group(&text)
}

/// Significant digits of a small or crypto amount.
const MONEY_DIGITS: usize = 8;

/// Amounts below 1e-12 are written in scientific notation, not with a long run of zeros.
const MONEY_MIN_EXP: i32 = 12;

/// `text`, a decimal number, with its integer part grouped by 3 using spaces.
pub fn group(text: &str) -> String {
    let (sign, text) = text.strip_prefix('-').map_or(("", text), |t| ("-", t));
    let (int, frac) = text.split_once('.').map_or((text, ""), |(i, f)| (i, f));
    let mut out = String::from(sign);
    for (i, digit) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(digit);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

/// A whole number in a base: 2, 8 and 16 with their prefix (`0xff`, `-0b101`), any other
/// base as its digits, lowercase past 9 (`73` in base 36).
fn based(number: f64, base: Base) -> String {
    let n = number.abs() as u64;
    let sign = if number < 0.0 { "-" } else { "" };
    match base {
        Base::BIN => format!("{sign}0b{n:b}"),
        Base::OCT => format!("{sign}0o{n:o}"),
        Base::HEX => format!("{sign}0x{n:x}"),
        Base(radix) => {
            let mut digits = Vec::new();
            let mut rest = n;
            loop {
                let digit = char::from_digit((rest % u64::from(radix)) as u32, radix)
                    .expect("a digit below the radix");
                digits.push(digit);
                rest /= u64::from(radix);
                if rest == 0 {
                    break;
                }
            }
            sign.chars().chain(digits.into_iter().rev()).collect()
        }
    }
}

/// Formats a bare number the way [`format`] does. Between 1e-6 and 1e15 it prints fixed
/// notation with 10 significant digits, but never fewer digits than the integer part:
/// a non-integer from 1e10 up is rounded to a whole number, so it keeps up to 15
/// significant digits (`98765432109.87` prints `98765432110`). Outside that range it prints
/// `1.5e20` / `1.5e-7`.
pub fn number(x: f64) -> String {
    digits(x, SIGNIFICANT)
}

/// [`number`] with [`RAW_SIGNIFICANT`] digits.
fn raw_number(x: f64) -> String {
    digits(x, RAW_SIGNIFICANT)
}

/// `x` as [`number`] writes it, with `significant` digits.
fn digits(x: f64, significant: usize) -> String {
    if x.is_nan() {
        return "not a number".into();
    }
    if x.is_infinite() {
        return "too large".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x.fract() == 0.0 && x.abs() <= MAX_PLAIN_INTEGER {
        return format!("{}", x as i64);
    }
    // Round to the significant digits first: the exponent of the rounded value decides
    // between fixed and scientific notation (`9.99999999999` rounds up to 10).
    let sci = format!("{:.*e}", significant - 1, x);
    let (mantissa, exp) = sci.split_once('e').expect("`{:e}` always has an exponent");
    let exp: i32 = exp.parse().expect("`{:e}` exponent is an integer");
    if (-6..15).contains(&exp) {
        let decimals = (significant as i32 - 1 - exp).max(0) as usize;
        trim(&format!("{x:.decimals$}"))
    } else {
        format!("{}e{exp}", trim(mantissa))
    }
}

/// Trims trailing zeros of a decimal fraction, and the point if nothing is left after it.
fn trim(s: &str) -> String {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_numbers() {
        use crate::engine::{Context, Rates, Table, eval_query, zones};
        let table = |pairs: &[(&'static str, f64)]| Table {
            fetched: 1_795_099_320,
            values: pairs.iter().copied().collect(),
        };
        let rates = Rates {
            fiat: Some(table(&[("USD", 1.0), ("RUB", 93.125)])),
            crypto: None,
        };
        let ctx = Context::new(1_795_099_320, zones::find("Europe/Moscow").unwrap(), &rates);
        let raw_of = |query: &str| raw(&eval_query(query, &ctx).expect(query));
        for (query, want) in [
            ("100 usd in rub", "9312.5 RUB"),
            ("1 mi in km", "1.609344 km"),
            ("0.1 + 0.2", "0.3"),
            ("1/3", "0.333333333333333"),
            ("2 / 3 * 1000000", "666666.666666667"),
            ("#ff8800", "rgb(255, 136, 0)"),
            ("now", "Thu, 19 Nov 2026, 17:42 MSK"),
            ("0.35 as %", "35%"),
            ("1/3 as %", "33.3333333333333%"),
            ("255 in hex", "0xff"),
        ] {
            assert_eq!(raw_of(query), want, "{query}");
        }
        // The shown form rounds where the raw one does not.
        assert_eq!(format(&eval_query("1/3", &ctx).unwrap()), "0.3333333333");
    }

    #[test]
    fn number_table() {
        for (x, want) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-12.0, "-12"),
            (0.5, "0.5"),
            (1.0 / 3.0, "0.3333333333"),
            (-2.0 / 3.0, "-0.6666666667"),
            (123456.789012345, "123456.789"),
            (0.1 + 0.2, "0.3"),
            (9.99999999999, "10"),
            (999999999.95, "1000000000"),
            (12345678901.4, "12345678901"),
            (98765432109.87, "98765432110"),
            (1e14, "100000000000000"),
            (999_999_999_999_999.0, "999999999999999"),
            (1e15, "1000000000000000"),
            (1e16, "1e16"),
            (1.5e20, "1.5e20"),
            (1.234567890123e15, "1.23456789e15"),
            (1e-6, "0.000001"),
            (1.5e-6, "0.0000015"),
            (1.5e-7, "1.5e-7"),
            (-1.5e-7, "-1.5e-7"),
            (1e308, "1e308"),
            (f64::NAN, "not a number"),
            (f64::INFINITY, "too large"),
            (f64::NEG_INFINITY, "too large"),
        ] {
            assert_eq!(number(x), want, "{x:e}");
        }
    }

    #[test]
    fn fraction_table() {
        for (x, improper, want) in [
            (1.75, false, Ok("1 3/4")),
            (1.75, true, Ok("7/4")),
            (-1.75, false, Ok("-1 3/4")),
            (-1.75, true, Ok("-7/4")),
            (0.5, false, Ok("1/2")),
            (-0.5, true, Ok("-1/2")),
            (2.0, false, Ok("2")),
            (1.0 / 3.0, false, Ok("1/3")),
            (0.0001, false, Ok("1/10000")),
            (0.00001, false, Err(())),
            (std::f64::consts::PI, false, Err(())),
            (1e300, false, Ok("1e300")),
            (5e-324, false, Err(())),
            (1e-10, false, Err(())),
        ] {
            assert_eq!(fraction(x, improper).ok().as_deref(), want.ok(), "{x:e}");
        }
    }

    /// A fraction value with no simple fraction (the evaluator makes none: `as fraction` says
    /// `no simple fraction` first) prints as the plain number, with the usual formatting.
    #[test]
    fn a_fraction_without_one_prints_its_number() {
        for improper in [false, true] {
            let pi = Value::Fraction {
                number: std::f64::consts::PI,
                improper,
            };
            assert_eq!(format(&pi), "3.141592654");
            assert_eq!(raw(&pi), "3.141592654");
            let tiny = Value::Fraction {
                number: 1e-10,
                improper,
            };
            assert_eq!(format(&tiny), "1e-10");
        }
    }

    #[test]
    fn sci_table() {
        assert_eq!(sci(1_500_000.0), "1.5e6");
        assert_eq!(sci(0.00012), "1.2e-4");
        assert_eq!(sci(-2.0), "-2e0");
        assert_eq!(sci(0.0), "0e0");
        assert_eq!(sci(1.0 / 3.0), "3.333333333e-1");
    }

    #[test]
    fn money_table() {
        assert_eq!(money(9312.5, false), "9 312.50");
        assert_eq!(money(6_239_375.0, false), "6 239 375.00");
        assert_eq!(money(0.05223880597014925, true), "0.052238806");
        assert_eq!(money(12345.678901, true), "12 345.679");
        assert_eq!(money(-12.3, false), "-12.30");
        assert_eq!(money(0.004, false), "0.004");
        assert_eq!(money(0.0, false), "0.00");
        assert_eq!(money(1e16, false), "1e16");
    }
}
