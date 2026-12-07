//! The rewrites of a line's tokens before parsing: `3x4` is a product, `km / h` and `sq ft`
//! one unit, `12 in cm` inches converted.

use super::*;

/// `3x4`: the lexer reads `x4` as one word; after a number it is `x` and the number (`3x4.5`
/// too), so that `x` stands between two numbers and multiplies them. A variable of that name
/// (`is_var`) wins where the line can read it: `x2 = 4` then `3x2` is 12. Before a fraction
/// (`3x4.5`) no variable can stand, and it is the product.
pub(super) fn split_times(toks: Vec<Tok>, is_var: &dyn Fn(&str) -> bool) -> Vec<Tok> {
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
pub(super) fn merge_compound_units(toks: Vec<Tok>, is_var: &dyn Fn(&str) -> bool) -> Vec<Tok> {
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
pub(super) fn split_inch_conversion(toks: Vec<Tok>) -> Vec<Tok> {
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
