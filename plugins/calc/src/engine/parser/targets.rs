//! What `in` / `to` / `as` converts to: the target words, units, zones and bases, and the
//! readers of a conversion's target.

use super::*;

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
pub(super) fn base_target(toks: &[Tok]) -> Option<Result<(Target, usize), String>> {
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

/// The target at the start of `toks` (a keyword, then a unit, then a currency, then a zone),
/// and how many tokens it takes.
pub(super) fn target_at(toks: &[Tok]) -> Option<(Target, usize)> {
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

impl Parser<'_> {
    /// The target that must follow `in` / `to`: a keyword (`hex`, `decimal`, `date`,
    /// `unix`), then a unit, then a currency, then a zone (which may take several words).
    pub(super) fn target_after(&mut self, word: &str) -> Result<Target, String> {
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
    pub(super) fn resolution(&mut self, target: Target) -> Result<Target, String> {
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
    pub(super) fn parts(&mut self, first: Unit) -> Result<Target, String> {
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
    pub(super) fn conversion_follows(&self) -> bool {
        matches!(self.peek(), Some(Tok::Ident(w)) if w == "in")
            && (base_target(&self.toks[self.pos + 1..]).is_some()
                || self.toks.get(self.pos + 1) == Some(&Tok::Percent)
                || match target_at(&self.toks[self.pos + 1..]) {
                    Some((Target::Unit(unit), _)) => unit.dim == Dim::Currency,
                    Some(_) => true,
                    None => false,
                })
    }
}
