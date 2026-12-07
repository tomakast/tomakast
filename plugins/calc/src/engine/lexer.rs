//! Hand-written lexer.

use super::currency;
use super::units::{self, Dim};

/// A lexical token. Words (`sqrt`, `km`, `of`, `x`) are all `Ident`; the parser decides.
#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// The value and its source text (for error messages).
    Num(f64, String),
    /// `17:42`: one or two digits, a colon and two digits, as written (`25:00` too; the
    /// parser decides whether it is a time), with the source text.
    Clock(u8, u8, String),
    /// `2024-03-15T14:30:00Z`, an ISO 8601 timestamp: unix seconds and the offset written in
    /// seconds, or, with no offset (`None`, the user's local time), the wall time read as
    /// UTC; with the source text.
    Stamp(i64, Option<i32>, String),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Caret,
    LParen,
    RParen,
    Percent,
    /// `5!`, a factorial.
    Bang,
    Assign,
    Comma,
    /// `#ff8800`: the hex digits of a colour, without the `#` (only from [`lex_colors`]).
    Hex(String),
}

impl Tok {
    /// How the token is quoted in an error message.
    pub fn describe(&self) -> String {
        match self {
            Tok::Num(_, text) | Tok::Clock(_, _, text) | Tok::Stamp(_, _, text) => text.clone(),
            Tok::Ident(s) => s.clone(),
            Tok::Plus => "+".into(),
            Tok::Minus => "-".into(),
            Tok::Star => "*".into(),
            Tok::Slash => "/".into(),
            Tok::Caret => "^".into(),
            Tok::LParen => "(".into(),
            Tok::RParen => ")".into(),
            Tok::Percent => "%".into(),
            Tok::Bang => "!".into(),
            Tok::Assign => "=".into(),
            Tok::Comma => ",".into(),
            Tok::Hex(digits) => format!("#{digits}"),
        }
    }
}

/// Splits one line into tokens. A `#` starts a comment that runs to the end of the line.
pub fn lex(line: &str) -> Result<Vec<Tok>, String> {
    lex_with(line, false)
}

/// As [`lex`], but a `#` followed by exactly 3, 4, 6 or 8 hex digits and then no letter,
/// digit or `_` is a colour ([`Tok::Hex`]); any other `#` still starts a comment.
pub fn lex_colors(line: &str) -> Result<Vec<Tok>, String> {
    lex_with(line, true)
}

fn lex_with(line: &str, colors: bool) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = line.chars().collect();
    let mut toks = Vec::new();
    // The indexes of the commas written between two digits (`1,000`).
    let mut glued = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '#' => match hex_color(&chars, i).filter(|_| colors) {
                Some(end) => {
                    toks.push(Tok::Hex(chars[i + 1..end].iter().collect()));
                    i = end;
                }
                None => break,
            },
            ',' => {
                if i > 0 && chars[i - 1].is_ascii_digit() && next_is_digit(&chars, i) {
                    glued.push(toks.len());
                }
                push(&mut toks, Tok::Comma, &mut i);
            }
            c if c.is_whitespace() => i += 1,
            '+' => push(&mut toks, Tok::Plus, &mut i),
            '-' => push(&mut toks, Tok::Minus, &mut i),
            '*' | '×' => push(&mut toks, Tok::Star, &mut i),
            '/' | '÷' => push(&mut toks, Tok::Slash, &mut i),
            '^' => push(&mut toks, Tok::Caret, &mut i),
            '(' => push(&mut toks, Tok::LParen, &mut i),
            ')' => push(&mut toks, Tok::RParen, &mut i),
            '%' => push(&mut toks, Tok::Percent, &mut i),
            '!' => push(&mut toks, Tok::Bang, &mut i),
            '=' => push(&mut toks, Tok::Assign, &mut i),
            // `6'2"`, `5′11″`: feet and inches right after a number's digits.
            '\'' | '′' if after_number(&toks, &chars, i) => {
                push(&mut toks, Tok::Ident("ft".into()), &mut i);
            }
            '"' | '″' if after_number(&toks, &chars, i) => {
                push(&mut toks, Tok::Ident("in".into()), &mut i);
            }
            c if c.is_ascii_digit() && stamp_end(&chars, i).is_some() => {
                let end = stamp_end(&chars, i).expect("checked by the guard");
                let text: String = chars[i..end].iter().collect();
                let (unix, offset) = stamp(&text).ok_or("not a date")?;
                toks.push(Tok::Stamp(unix, offset, text));
                i = end;
            }
            c if c.is_ascii_digit() && clock(&chars, i).is_some() => {
                let (hour, minute, end) = clock(&chars, i).expect("checked by the guard");
                toks.push(Tok::Clock(hour, minute, chars[i..end].iter().collect()));
                i = end;
            }
            c if c.is_ascii_digit() || (c == '.' && next_is_digit(&chars, i)) => {
                let (n, end) = match radix_literal(&chars, i)? {
                    Some(found) => found,
                    None => suffixed(&chars, number(&chars, i)?)?,
                };
                toks.push(Tok::Num(n, chars[i..end].iter().collect()));
                i = end;
            }
            c if c.is_alphabetic() || c == '_' || c == '°' => {
                let start = i;
                i = word_end(&chars, i + 1);
                // `L/100km` written with no spaces is one unit, fuel economy (with spaces it
                // stays volume over length).
                if matches!(chars[start..i], ['l' | 'L']) && word_at(&chars, i, "/100km") {
                    i += "/100km".len();
                    toks.push(Tok::Ident("L/100km".into()));
                    continue;
                }
                let word: String = chars[start..i].iter().collect();
                // `min/km` written with no spaces is one unit, a pace (with spaces it stays
                // a duration over a length, as it was).
                if chars.get(i) == Some(&'/') && chars.get(i + 1).is_some_and(|c| c.is_alphabetic())
                {
                    let end = word_end(&chars, i + 1);
                    let pace = format!("{word}/{}", chars[i + 1..end].iter().collect::<String>());
                    if units::lookup(&pace).is_some_and(|u| u.dim == Dim::Pace) {
                        toks.push(Tok::Ident(pace));
                        i = end;
                        continue;
                    }
                }
                toks.push(Tok::Ident(word));
            }
            c if currency::is_symbol(c.encode_utf8(&mut [0; 4])) => {
                push(&mut toks, Tok::Ident(c.into()), &mut i);
            }
            c => return Err(format!("unexpected character '{c}'")),
        }
    }
    Ok(merge_thousands(toks, &glued))
}

/// The end of the word whose next character is at `i`: letters, digits and `_`, and inside a
/// name an apostrophe between two letters (`Xi'an`, `O'Hare`) or a dot after a letter that
/// another letter follows, directly or after spaces (`St. Louis`). Neither was any token
/// before, so no line that worked reads differently. A dot at the end or before anything
/// else is no part of the word (`pi.`, `1 USD in EUR.`), and the error is the one it was.
fn word_end(chars: &[char], mut i: usize) -> usize {
    let letter = |at: usize| chars.get(at).is_some_and(|c| c.is_alphabetic());
    while let Some(&c) = chars.get(i) {
        let inside = match c {
            '\'' | '’' => letter(i - 1) && letter(i + 1),
            '.' => {
                letter(i - 1)
                    && chars[i + 1..]
                        .iter()
                        .find(|c| !c.is_whitespace())
                        .is_some_and(|c| c.is_alphabetic())
            }
            c => c.is_alphanumeric() || c == '_',
        };
        if !inside {
            break;
        }
        i += 1;
    }
    i
}

/// `1,234,567.5`: a comma written between a whole number and a group of exactly three digits
/// (the last may have a fraction) is a thousands separator, outside any parentheses; inside
/// them a comma separates arguments (`rgb(1,000,0)`), and `(1,000)` stays an error. A comma
/// with a space on either side separates nothing (`1, 000` is an error). `glued` holds the
/// indexes of the commas written between two digits.
fn merge_thousands(toks: Vec<Tok>, glued: &[usize]) -> Vec<Tok> {
    if glued.is_empty() {
        return toks;
    }
    let mut out: Vec<Tok> = Vec::with_capacity(toks.len());
    let mut open = 0usize;
    let mut i = 0;
    while i < toks.len() {
        match toks[i] {
            Tok::LParen => open += 1,
            Tok::RParen => open = open.saturating_sub(1),
            _ => {}
        }
        if open == 0
            && glued.contains(&i)
            && let [Tok::Comma, Tok::Num(_, group)] = &toks[i..toks.len().min(i + 2)]
            && is_group(group)
            && let Some(Tok::Num(_, whole)) = out.last()
            && whole.bytes().all(|b| b.is_ascii_digit() || b == b',')
            && let text = format!("{whole},{group}")
            && let Ok(number) = text.replace(',', "").parse::<f64>()
            && number.is_finite()
        {
            *out.last_mut().expect("matched above") = Tok::Num(number, text);
            i += 2;
            continue;
        }
        out.push(toks[i].clone());
        i += 1;
    }
    out
}

/// Three digits, then maybe a fraction: a group after a thousands comma.
fn is_group(text: &str) -> bool {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    whole.len() == 3
        && whole.bytes().all(|b| b.is_ascii_digit())
        && fraction.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `word` is written at `start` and no letter, digit or `_` follows it.
fn word_at(chars: &[char], start: usize, word: &str) -> bool {
    let end = start + word.chars().count();
    chars
        .get(start..end)
        .is_some_and(|c| c.iter().copied().eq(word.chars()))
        && !chars
            .get(end)
            .is_some_and(|&c| c.is_alphanumeric() || c == '_')
}

/// The end of a colour `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa` whose `#` is at `start`.
fn hex_color(chars: &[char], start: usize) -> Option<usize> {
    let digits = chars[start + 1..]
        .iter()
        .take_while(|c| c.is_ascii_hexdigit())
        .count();
    let end = start + 1 + digits;
    let glued = chars
        .get(end)
        .is_some_and(|&c| c.is_alphanumeric() || c == '_');
    (matches!(digits, 3 | 4 | 6 | 8) && !glued).then_some(end)
}

fn push(toks: &mut Vec<Tok>, tok: Tok, i: &mut usize) {
    toks.push(tok);
    *i += 1;
}

/// Reads `\d{1,2}:\d{2}` at `start`, not followed by another digit: the hour, the minute
/// and the index after it.
fn clock(chars: &[char], start: usize) -> Option<(u8, u8, usize)> {
    let digit = |i: usize| chars.get(i).and_then(|c| c.to_digit(10)).map(|d| d as u8);
    let (hour, colon) = match (digit(start)?, digit(start + 1)) {
        (tens, Some(ones)) => (tens * 10 + ones, start + 2),
        (ones, None) => (ones, start + 1),
    };
    if chars.get(colon) != Some(&':') || digit(colon + 3).is_some() {
        return None;
    }
    let minute = digit(colon + 1)? * 10 + digit(colon + 2)?;
    Some((hour, minute, colon + 3))
}

/// The end of an ISO 8601 timestamp `YYYY-MM-DDTHH:MM`, with optional `:SS` and an optional
/// `Z` or `±HH:MM`, written at `start` with no spaces and followed by no letter, digit or `_`.
/// A date alone (`2026-11-19`) is no timestamp: it stays arithmetic.
fn stamp_end(chars: &[char], start: usize) -> Option<usize> {
    // `d` is a digit; any other character stands for itself.
    let shape = |i: usize, pattern: &str| {
        pattern.chars().enumerate().all(|(k, p)| {
            chars.get(i + k).is_some_and(|&c| match p {
                'd' => c.is_ascii_digit(),
                _ => c == p,
            })
        })
    };
    if !shape(start, "dddd-dd-ddTdd:dd") {
        return None;
    }
    let mut end = start + 16;
    if shape(end, ":dd") {
        end += 3;
    }
    if shape(end, "Z") {
        end += 1;
    } else if shape(end, "+dd:dd") || shape(end, "-dd:dd") {
        end += 6;
    }
    let glued = chars
        .get(end)
        .is_some_and(|&c| c.is_alphanumeric() || c == '_');
    (!glued).then_some(end)
}

/// The instant of a timestamp [`stamp_end`] found: unix seconds and the offset written, or
/// the wall time read as UTC and `None` when no offset is written. `None` for a date or a
/// time that does not exist (`2024-02-30`, `25:00`).
fn stamp(text: &str) -> Option<(i64, Option<i32>)> {
    let field = |from: usize, len: usize| text.get(from..from + len)?.parse::<i16>().ok();
    let date = jiff::civil::Date::new(field(0, 4)?, field(5, 2)? as i8, field(8, 2)? as i8).ok()?;
    let rest = &text[16..];
    let (second, zone) = match rest.strip_prefix(':') {
        Some(after) => (field(17, 2)?, &after[2..]),
        None => (0, rest),
    };
    let time =
        jiff::civil::Time::new(field(11, 2)? as i8, field(14, 2)? as i8, second as i8, 0).ok()?;
    let wall = date
        .to_datetime(time)
        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
        .ok()?
        .timestamp()
        .as_second();
    let offset = match zone.as_bytes() {
        [] => return Some((wall, None)),
        [b'Z'] => 0,
        [sign @ (b'+' | b'-'), ..] => {
            let (hours, minutes) = (
                zone[1..3].parse::<i32>().ok()?,
                zone[4..6].parse::<i32>().ok()?,
            );
            if hours > 23 || minutes > 59 {
                return None;
            }
            let seconds = hours * 3600 + minutes * 60;
            if *sign == b'-' { -seconds } else { seconds }
        }
        _ => return None,
    };
    Some((wall - i64::from(offset), Some(offset)))
}

/// Whether `i` comes right after a number's last digit, with no space (`6'`, not `x2'`).
fn after_number(toks: &[Tok], chars: &[char], i: usize) -> bool {
    matches!(toks.last(), Some(Tok::Num(..))) && i > 0 && chars[i - 1].is_ascii_digit()
}

fn next_is_digit(chars: &[char], i: usize) -> bool {
    chars.get(i + 1).is_some_and(char::is_ascii_digit)
}

/// Reads `0x…`, `0b…` or `0o…` (at least one digit) starting at `start`. Returns `None` when
/// the text is not one, so that `0x` stays `0` and the word `x`.
fn radix_literal(chars: &[char], start: usize) -> Result<Option<(f64, usize)>, String> {
    let base = match (chars[start], chars.get(start + 1)) {
        ('0', Some('x')) => 16,
        ('0', Some('b')) => 2,
        ('0', Some('o')) => 8,
        _ => return Ok(None),
    };
    let mut i = start + 2;
    let mut value = 0_u64;
    while let Some(digit) = chars.get(i).and_then(|c| c.to_digit(base)) {
        // At most 2^53 before this step, so it cannot overflow a u64.
        value = value * u64::from(base) + u64::from(digit);
        if value > MAX_EXACT {
            return Err("too large".into());
        }
        i += 1;
    }
    Ok((i > start + 2).then_some((value as f64, i)))
}

/// The largest whole number a based literal may hold: 2^53, where `f64` stops being exact.
const MAX_EXACT: u64 = 1 << 53;

/// Reads a number starting at `start`: digits with `_` grouping between digits, an optional
/// fraction and an optional exponent. Returns the value and the index after it.
fn number(chars: &[char], start: usize) -> Result<(f64, usize), String> {
    let mut text = String::new();
    let mut i = start;
    digits(chars, &mut i, &mut text);
    if chars.get(i) == Some(&'.') {
        text.push('.');
        i += 1;
        digits(chars, &mut i, &mut text);
    }
    // An exponent needs digits after `e` (and an optional sign); otherwise the `e` is left
    // for the parser, which rejects `2e` like any other number glued to a word.
    if matches!(chars.get(i), Some('e' | 'E')) {
        let mut j = i + 1;
        let sign = matches!(chars.get(j), Some('+' | '-'));
        if sign {
            j += 1;
        }
        if chars.get(j).is_some_and(char::is_ascii_digit) {
            text.push('e');
            if sign {
                text.push(chars[i + 1]);
            }
            i = j;
            digits(chars, &mut i, &mut text);
        }
    }
    // A huge literal parses to infinity, and a huge exponent too.
    match text.parse::<f64>() {
        Ok(n) if n.is_finite() => Ok((n, i)),
        Ok(_) => Err("too large".into()),
        Err(_) => Err(format!("bad number '{text}'")),
    }
}

/// A multiplier suffix written right after a number's digits (`10k`, `2bn`) and followed by
/// no letter, digit or `_`, folded into the number; with a space between, it is a word.
fn suffixed(chars: &[char], (n, end): (f64, usize)) -> Result<(f64, usize), String> {
    match units::SUFFIXES
        .iter()
        .find(|(suffix, _)| word_at(chars, end, suffix))
    {
        Some((suffix, factor)) if (n * factor).is_finite() => Ok((n * factor, end + suffix.len())),
        Some(_) => Err("too large".into()),
        None => Ok((n, end)),
    }
}

/// Appends a run of digits, allowing a single `_` between two digits.
fn digits(chars: &[char], i: &mut usize, text: &mut String) {
    while let Some(&c) = chars.get(*i) {
        if c.is_ascii_digit() {
            text.push(c);
            *i += 1;
        } else if c == '_'
            && chars.get(*i + 1).is_some_and(char::is_ascii_digit)
            && chars
                .get(i.wrapping_sub(1))
                .is_some_and(char::is_ascii_digit)
        {
            *i += 1;
        } else {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(
            lex("1_000.5e-1"),
            Ok(vec![Tok::Num(100.05, "1_000.5e-1".into())])
        );
        assert_eq!(lex(".5"), Ok(vec![Tok::Num(0.5, ".5".into())]));
        assert_eq!(lex("5."), Ok(vec![Tok::Num(5.0, "5.".into())]));
        assert_eq!(
            lex("2e"),
            Ok(vec![Tok::Num(2.0, "2".into()), Tok::Ident("e".into())])
        );
        assert_eq!(lex("1e999"), Err("too large".into()));
        assert_eq!(lex("10k"), Ok(vec![Tok::Num(10_000.0, "10k".into())]));
        assert_eq!(lex("2bn"), Ok(vec![Tok::Num(2e9, "2bn".into())]));
        // Only a whole word is a suffix, and only with no space before it.
        assert_eq!(
            lex("10kg"),
            Ok(vec![Tok::Num(10.0, "10".into()), Tok::Ident("kg".into())])
        );
        assert_eq!(
            lex("5 M"),
            Ok(vec![Tok::Num(5.0, "5".into()), Tok::Ident("M".into())])
        );
        assert_eq!(
            lex("1__0"),
            Ok(vec![Tok::Num(1.0, "1".into()), Tok::Ident("__0".into())])
        );
    }

    #[test]
    fn based_literals_and_words() {
        for (text, n) in [("0xff", 255.0), ("0b1010", 10.0), ("0o17", 15.0)] {
            assert_eq!(lex(text), Ok(vec![Tok::Num(n, text.into())]));
        }
        assert_eq!(
            lex("0x"),
            Ok(vec![Tok::Num(0.0, "0".into()), Tok::Ident("x".into())])
        );
        assert_eq!(lex("0x20000000000000").map(|t| t.len()), Ok(1));
        assert_eq!(lex("0x20000000000001"), Err("too large".into()));
        for word in ["°C", "m²", "São"] {
            assert_eq!(lex(word), Ok(vec![Tok::Ident(word.into())]));
        }
    }

    #[test]
    fn clock_times() {
        assert_eq!(lex("17:42"), Ok(vec![Tok::Clock(17, 42, "17:42".into())]));
        assert_eq!(
            lex("5:30pm"),
            Ok(vec![
                Tok::Clock(5, 30, "5:30".into()),
                Tok::Ident("pm".into())
            ])
        );
        assert_eq!(lex("25:00"), Ok(vec![Tok::Clock(25, 0, "25:00".into())]));
        assert_eq!(
            lex("12:345"),
            Err("unexpected character ':'".into()),
            "three minute digits are not a clock"
        );
        assert_eq!(lex("123:45"), Err("unexpected character ':'".into()));
        assert_eq!(lex("5:3"), Err("unexpected character ':'".into()));
    }

    #[test]
    fn comment_and_symbols() {
        assert_eq!(lex("# only"), Ok(vec![]));
        assert_eq!(
            lex("x = (1 + 2) % # c"),
            Ok(vec![
                Tok::Ident("x".into()),
                Tok::Assign,
                Tok::LParen,
                Tok::Num(1.0, "1".into()),
                Tok::Plus,
                Tok::Num(2.0, "2".into()),
                Tok::RParen,
                Tok::Percent,
            ])
        );
        assert_eq!(lex("@"), Err("unexpected character '@'".into()));
        assert_eq!(
            lex("3 × 4 ÷ 2!"),
            Ok(vec![
                Tok::Num(3.0, "3".into()),
                Tok::Star,
                Tok::Num(4.0, "4".into()),
                Tok::Slash,
                Tok::Num(2.0, "2".into()),
                Tok::Bang,
            ])
        );
        assert_eq!(lex("$"), Ok(vec![Tok::Ident("$".into())]));
    }
}
