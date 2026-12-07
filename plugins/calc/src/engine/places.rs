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

/// The latitude and longitude of the city named `text` (any case, English or Russian). The
/// city whose name is written wins, so every city is reached by its own name: `Saint-Louis`
/// is Saint-Louis, Senegal, `St. Louis` is St. Louis, US. A name that starts with `Saint`,
/// `St` or `St.` is also tried with the other two, as the list may write any of them; such a
/// spelling wins when the written name is no city's, or when it finds a city at least
/// [`NAMESAKE`] times as populous: `St. Petersburg` is Saint Petersburg, Russia (5.4 M), not
/// St. Petersburg, Florida (0.26 M). With a `country` (ISO code) only its cities are tried:
/// `St. Petersburg, US` is the one in Florida. A name no city has may be a [`SHORT_NAMES`]
/// one: `msk`, `nyc`, `ldn`.
pub fn city(text: &str, country: Option<&str>) -> Option<Point> {
    CITIES.with(|cities| {
        let cities = cities.get_or_init(Cities::builtin);
        let find = |name: &str| match country {
            Some(code) => cities.find_in(name, code),
            None => cities.find_with_population(name),
        };
        let written = find(text);
        let other = saints(text)
            .filter_map(|name| find(&name))
            .reduce(|best, next| if next.1 > best.1 { next } else { best });
        let short = || {
            let short = text.trim().to_lowercase();
            let &(_, name, code) = SHORT_NAMES.iter().find(|(s, _, _)| *s == short)?;
            country
                .is_none_or(|c| c.eq_ignore_ascii_case(code))
                .then(|| cities.find_in(name, code))?
        };
        let (place, _) = match (written, other) {
            (Some(w), Some(o)) if o.1 >= w.1.saturating_mul(NAMESAKE) => o,
            (Some(w), _) => w,
            (None, Some(o)) => o,
            (None, None) => short()?,
        };
        Some((place.latitude, place.longitude))
    })
}

/// Short names people use for cities, lower-case, with the city's name in the list and its
/// country: the everyday forms and IATA codes calc's time zones know (`zones::SHORT_NAMES`),
/// and the zone abbreviation `msk`. A short name that is some city's name (`spb`, `rom`,
/// `lim`) is that city's already, so it is not here.
const SHORT_NAMES: &[(&str, &str, &str)] = &[
    // Russian everyday forms.
    ("msk", "Moscow", "RU"),
    ("mow", "Moscow", "RU"),
    ("мск", "Moscow", "RU"),
    ("ekb", "Yekaterinburg", "RU"),
    ("екб", "Yekaterinburg", "RU"),
    ("nsk", "Novosibirsk", "RU"),
    ("нск", "Novosibirsk", "RU"),
    ("kzn", "Kazan", "RU"),
    ("vvo", "Vladivostok", "RU"),
    ("krr", "Krasnodar", "RU"),
    // English everyday forms.
    ("nyc", "New York City", "US"),
    ("la", "Los Angeles", "US"),
    ("sf", "San Francisco", "US"),
    ("dc", "Washington", "US"),
    ("vegas", "Las Vegas", "US"),
    ("nola", "New Orleans", "US"),
    ("hk", "Hong Kong", "HK"),
    ("kl", "Kuala Lumpur", "MY"),
    ("hcmc", "Ho Chi Minh City", "VN"),
    ("ldn", "London", "GB"),
    // IATA city and airport codes.
    ("lon", "London", "GB"),
    ("par", "Paris", "FR"),
    ("ber", "Berlin", "DE"),
    ("bcn", "Barcelona", "ES"),
    ("ams", "Amsterdam", "NL"),
    ("bru", "Brussels", "BE"),
    ("vie", "Vienna", "AT"),
    ("prg", "Prague", "CZ"),
    ("waw", "Warsaw", "PL"),
    ("bud", "Budapest", "HU"),
    ("lis", "Lisbon", "PT"),
    ("ath", "Athens", "GR"),
    ("dxb", "Dubai", "AE"),
    ("tlv", "Tel Aviv", "IL"),
    ("cai", "Cairo", "EG"),
    ("jnb", "Johannesburg", "ZA"),
    ("nbo", "Nairobi", "KE"),
    ("del", "Delhi", "IN"),
    ("bom", "Mumbai", "IN"),
    ("blr", "Bengaluru", "IN"),
    ("bkk", "Bangkok", "TH"),
    ("hkg", "Hong Kong", "HK"),
    ("tyo", "Tokyo", "JP"),
    ("sel", "Seoul", "KR"),
    ("bjs", "Beijing", "CN"),
    ("pek", "Beijing", "CN"),
    ("sha", "Shanghai", "CN"),
    ("mel", "Melbourne", "AU"),
    ("akl", "Auckland", "NZ"),
    ("yto", "Toronto", "CA"),
    ("yyz", "Toronto", "CA"),
    ("yvr", "Vancouver", "CA"),
    ("yul", "Montréal", "CA"),
    ("mex", "Mexico City", "MX"),
    ("sao", "São Paulo", "BR"),
    ("gru", "São Paulo", "BR"),
    ("bue", "Buenos Aires", "AR"),
    ("scl", "Santiago", "CL"),
    ("bog", "Bogotá", "CO"),
    ("chi", "Chicago", "US"),
    ("lax", "Los Angeles", "US"),
    ("sfo", "San Francisco", "US"),
    ("sea", "Seattle", "US"),
    ("bos", "Boston", "US"),
    ("mia", "Miami", "US"),
    ("atl", "Atlanta", "US"),
    ("den", "Denver", "US"),
    ("phx", "Phoenix", "US"),
    ("las", "Las Vegas", "US"),
    ("dfw", "Dallas", "US"),
    ("jfk", "New York City", "US"),
];

/// How many times as populous a `Saint`/`St.` namesake must be to win over the city whose
/// name is written.
const NAMESAKE: u32 = 10;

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

/// The city named by `words`, read from at most [`MAX_WORDS`] of them (more name none),
/// and after a comma, a country's code: `St. Petersburg , US` (the words as read).
pub fn city_of(words: &[String]) -> Option<Point> {
    let (name, country) = match words {
        [name @ .., comma, code] if comma == "," => (name, Some(country_code(code)?)),
        _ => (words, None),
    };
    if name.is_empty() || name.iter().any(|w| w == ",") || word_count(name) > MAX_WORDS {
        return None;
    }
    city(&name.join(" "), country.as_deref())
}

/// The ISO code a word after a city's comma stands for: two letters of any case, or `USA`
/// and `UK`.
pub fn country_code(word: &str) -> Option<String> {
    match word.to_ascii_uppercase().as_str() {
        "USA" => Some("US".into()),
        "UK" => Some("GB".into()),
        code if code.len() == 2 && code.chars().all(|c| c.is_ascii_uppercase()) => {
            Some(code.into())
        }
        _ => None,
    }
}

/// The great-circle distance between two places, in km.
pub fn km((lat_a, lon_a): Point, (lat_b, lon_b): Point) -> f64 {
    cities::km(lat_a, lon_a, lat_b, lon_b)
}

/// `words` as a message shows them: `St. Petersburg, US`.
pub fn shown(words: &[String]) -> String {
    words.join(" ").replace(" , ", ", ")
}

/// The most words (not counting hyphens) a city's name is read from. No main name in the
/// table has more, and it bounds the work of trying every end and split of a long query.
const MAX_WORDS: usize = 5;

/// The words of `part`, not counting the hyphens (`Rostov-on-Don` is three) or a country
/// (`, US`).
fn word_count(part: &[String]) -> usize {
    let name = match part {
        [name @ .., comma, _] if comma == "," => name,
        _ => part,
    };
    name.iter().filter(|w| *w != "-").count()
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
    if word_count(words) > 2 * (MAX_WORDS + 2) + 1 {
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
            return format!("unknown city '{}'", shown(part));
        }
    }
    "unknown city".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every short name finds its city in its country, and none is some city's own name
    /// (that city would win, and the entry would never be read).
    #[test]
    fn every_short_name_is_a_city_and_no_city_is_named_so() {
        let cities = Cities::builtin();
        for &(short, name, code) in SHORT_NAMES {
            assert_eq!(short, short.to_lowercase(), "{short}: lower-case");
            assert!(
                cities.find_in(name, code).is_some(),
                "{short}: {name}, {code}"
            );
            assert!(cities.find(short).is_none(), "{short} is a city's name");
            assert!(city(short, None).is_some(), "{short}");
        }
    }
}
