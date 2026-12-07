//! The soft-word phrase detectors `Parser::name` tries: calendar counts and dates, city
//! pairs and travel times, colour verbs. Each is `None` when its words are not there, so a
//! variable of that name is read instead. `Parser::name` lists them in order.

use super::*;

impl Parser<'_> {
    /// A year written as four digits at the cursor, consumed.
    pub(super) fn year(&mut self) -> Option<i32> {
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
    pub(super) fn calendar_count(&mut self, unit: Unit) -> Result<Option<(Expr, usize)>, String> {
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
    pub(super) fn date_words(&mut self, name: &str) -> Result<Option<(Expr, usize)>, String> {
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
        if name == "from" && self.value_at(0) && self.word_ahead(0, "to").is_some() {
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
    pub(super) fn words_from(&self, at: usize) -> Vec<String> {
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
    pub(super) fn city_pair(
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
    pub(super) fn travel(&mut self, name: &str) -> Result<Option<(Expr, usize)>, String> {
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
    pub(super) fn color_verb(&mut self, name: &str) -> Result<Option<(Expr, usize)>, String> {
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
                value_follows && self.word_ahead(0, "by").is_some()
            }
            ColorOp::Mix => value_follows && self.word_ahead(0, "and").is_some(),
            ColorOp::Contrast => value_follows && self.word_ahead(0, "on").is_some(),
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
}
