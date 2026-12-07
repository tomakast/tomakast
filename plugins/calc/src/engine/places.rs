//! Cities by name, for the distance and travel-time phrases. The list is built on first use,
//! so a query with no such phrase pays nothing for it.

use std::cell::OnceCell;

use tomakast_places::cities::{self, Cities};

/// A place as (latitude, longitude), in degrees.
pub type Point = (f64, f64);

/// How a route is travelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mode {
    Car,
    Bike,
    Foot,
}

/// `time from Paris to Berlin by car`: a trip whose travel time search fetches. `from` is
/// `None` for `time to Berlin by car`, which starts at the user's location.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Route {
    pub from: Option<Point>,
    pub to: Point,
    pub mode: Mode,
}

thread_local! {
    static CITIES: OnceCell<Cities> = const { OnceCell::new() };
}

/// The latitude and longitude of the city named `text` (any case, English or Russian). A
/// name that starts with `Saint`, `St` or `St.` is also tried with the other two, as the
/// list may write any of them, and of the cities its spellings find the most populous wins:
/// `Saint Louis` and `St Louis` are St. Louis, US (not Saint-Louis, Senegal), and `St.
/// Petersburg` is Saint Petersburg, Russia (not the one in Florida). On a tie the name as
/// written wins.
pub fn city(text: &str) -> Option<Point> {
    CITIES.with(|cities| {
        let cities = cities.get_or_init(Cities::builtin);
        let (place, _) = std::iter::once(text.to_string())
            .chain(saints(text))
            .filter_map(|name| cities.find_with_population(&name))
            .reduce(|best, next| if next.1 > best.1 { next } else { best })?;
        Some((place.latitude, place.longitude))
    })
}

/// The other spellings of a name that starts with `Saint`, `St` or `St.` (any case): `St.`
/// first, then `Saint`.
fn saints(text: &str) -> impl Iterator<Item = String> {
    let (first, rest) = text.trim().split_once(' ').unwrap_or(("", ""));
    let saint = ["saint", "st", "st."]
        .iter()
        .any(|w| first.eq_ignore_ascii_case(w));
    ["St.", "Saint"]
        .into_iter()
        .filter(move |_| saint && !rest.is_empty())
        .map(move |prefix| format!("{prefix} {rest}"))
}

/// The city named by `words`, read from at most [`MAX_WORDS`] of them (more name none).
pub fn city_of(words: &[String]) -> Option<Point> {
    if word_count(words) > MAX_WORDS {
        return None;
    }
    city(&words.join(" "))
}

/// The great-circle distance between two places, in km.
pub fn km((lat_a, lon_a): Point, (lat_b, lon_b): Point) -> f64 {
    cities::km(lat_a, lon_a, lat_b, lon_b)
}

/// The most words (not counting hyphens) a city's name is read from. No main name in the
/// table has more, and it bounds the work of trying every end and split of a long query.
const MAX_WORDS: usize = 5;

/// The words of `part`, not counting the hyphens (`Rostov-on-Don` is three).
fn word_count(part: &[String]) -> usize {
    part.iter().filter(|w| *w != "-").count()
}

fn splits(words: &[String]) -> impl Iterator<Item = usize> + '_ {
    (1..words.len().saturating_sub(1)).filter(|&i| {
        ["to", "and"]
            .iter()
            .any(|w| words[i].eq_ignore_ascii_case(w))
    })
}

/// Two cities written `A to B` or `A and B` (the words after `from` / `between`), each of
/// at most [`MAX_WORDS`] words. Every `to` / `and` is tried as the split and the first that
/// names two cities wins, so a city whose name holds one of those words still works.
pub fn split_cities(words: &[String]) -> Option<(Point, Point)> {
    if word_count(words) > 2 * MAX_WORDS + 1 {
        return None;
    }
    splits(words).find_map(|i| Some((city_of(&words[..i])?, city_of(&words[i + 1..])?)))
}

/// Why `words` name no two cities: the first part that is not a city, the city missing
/// after the last word (`Paris to`), or the missing split.
pub fn split_error(words: &[String]) -> String {
    let Some(i) = splits(words).next() else {
        let last = words.last().filter(|_| words.len() > 1);
        return match last.and_then(|w| {
            ["to", "and"]
                .into_iter()
                .find(|s| w.eq_ignore_ascii_case(s))
        }) {
            Some(sep) => format!("expected a city after '{sep}'"),
            None => "expected 'to' or 'and' between two cities".into(),
        };
    };
    for part in [&words[..i], &words[i + 1..]] {
        if city_of(part).is_none() {
            return format!("unknown city '{}'", part.join(" "));
        }
    }
    "unknown city".into()
}
