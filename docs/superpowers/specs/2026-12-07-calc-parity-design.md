# calc: launcher calculator parity

Date: 2026-12-07. Status: approved by the user (2026-12-07), builder check done. Source: the "compare our calculator
with other launchers'" session. Worktree and branch: `calc-raycast`.

## Why

The user wants calc to do what the calculators of other launchers do. The two earlier designs
(`2026-11-19-calc-conversions-design.md`, `2026-11-22-calc-colors-bases-units-design.md`) got calc
most of the way. This one closes the remaining gaps, found by comparing the current manual of a
reference launcher calculator (and its changelog of 12 Nov 2026) with what calc's engine answers
today (each "today" below was run through `Sheet::eval` and `eval_query` in this session).

## What exists today (do not redo)

Arithmetic with `+ - * / ^ mod`, `pi`, `e`, `prev`/`ans`, variables; `sqrt abs round floor ceil ln
log sin cos tan`; `15% of 80`, `80 + 15%`; about 150 units in 17 dimensions with `derive`; fiat and
crypto currencies with background rates; time zones and city short names; `now today tomorrow
yesterday time`, date arithmetic, `days until 31 dec`, unix time; bases 2–36; colours in hex, rgb,
hsl, oklch and CSS names with swatches; sheets with history; Copy Result, Copy Input + Result, the
four Copy as … colour actions.

## Goals

The user picked groups 1–7 of the comparison in full, and from groups 8–9 only what needs no
contract change, uses a public API where it needs one, and is not covered by another plugin.

Everything below works in sheets and in search unless it says otherwise, and the two agree (the
`sheet_parity` tests extend to it). Search keeps its rules: a bare value gets no answer, an
operation or conversion does. Expressions stay English only.

### 1. Syntax

| Written | Means | Today |
|---|---|---|
| `10k`, `10K`, `2.5k` | 10 000, 2 500 | error |
| `5M`, `5 million`, `2bn`, `2 billion`, `1T`, `1 trillion`, `3 thousand` | multipliers | error |
| `3 x 4`, `3x4`, `3 × 4`, `6 ÷ 2` | `*` and `/` | error |
| `1,000 + 1`, `1,234,567.5` | thousands separators | error |
| `2(3+4)`, `(1+2)(3+4)`, `2pi`, `2x` (with a variable `x`) | implicit multiplication | error |
| `5!` | factorial | error |
| `sqrt 16`, `sqrt 16 * 2` (= 8) | a function applied to the next value, without parentheses | error ("needs parentheses") |
| `square root of 625`, `cube root of 27`, `2 power 10`, `2 to the power of 10` | word forms | error |

Rules (my calls):

- **`K` is thousand** (the user's ruling). The suffixes `k K M bn T` follow a number with no
  space (`10k`, `5M`, `2bn`); the words `thousand million billion trillion` may follow with a
  space. Kelvin
  is now only `kelvin`/`kelvins`, so `300 K in C` stops meaning kelvin. This is the one deliberate
  break of "what works today keeps its answer"; the test that pins `K` as kelvin changes with it.
  `5 m` and `5m` stay metres.
- `B` stays bytes with or without a space (`2B` → `2 B`, as today; my call after the builder
  check: the reference documents only `K`, and taking `B` would silently change a second answer).
  Billion is `bn` or `billion`. `M` and `T` name no unit today, so they are free.
- `x` is multiplication only between two numbers (`3 x 4`, `3x4`, `3 x 4 m`); everywhere else it is
  a name, so `x = 5` and `x * 2` keep working. `×` and `÷` are always operators.
- A comma between digits is a thousands separator only when it is followed by exactly three digits
  and the comma is not inside the parentheses of a function or colour call; inside them a comma
  separates arguments, as today (`rgb(1,000,0)` is three arguments). A decimal comma (`1,5`) stays
  an error; locale-aware separators are a non-goal.
- Implicit multiplication: a number directly followed by `(`, a constant (`pi`, `e` is excluded
  because `2e3` is scientific notation) or a variable name; `)(`. A number followed by a unit, a
  currency, `am`/`pm` or a month keeps its current meaning: units win.
- `!` binds tighter than `^` (`2^3!` is 2^6); defined for whole numbers 0–170, else an error
  (`factorial needs a whole number from 0 to 170`).
- A function name followed by a value instead of `(` takes that value, binding tighter than `* /`
  and looser than `^` (`sqrt 16 * 2` = 8, `sqrt 2^2` = 2).

### 2. Functions

- New one-argument functions: `cbrt`, `log2`, `exp`, `asin acos atan`, `sinh cosh tanh`,
  `asinh acosh atanh`, `cot sec csc`. `sec(` is the function and `5 sec` stays seconds, as with
  `min`.
- Inverse trigonometric functions return an angle in `rad` (`asin(1)` → `1.570796327 rad`,
  `asin(1) in deg` → `90°`); the existing angle units do the rest.
- Several arguments: `min max sum avg` (aliases `average`, `mean`), `gcd lcm`. Arguments may carry
  units of one dimension (`max(2 h 30 min, 200 min)` → `3.333333333 h`, in the first argument's
  first unit);
  `gcd`/`lcm` take whole numbers. `min` followed by `(` is the function; `5 min` stays minutes.
- `round(x, n)` rounds to `n` decimals, negative `n` to tens, hundreds (`round(123.456, -1)` →
  `120`). `round(x)` is unchanged.
- `3.14159 to nearest hundredth` → `3.14`; the targets `whole`/`integer`/`one`, `ten`, `hundred`,
  `thousand`, `tenth`, `hundredth`, `thousandth`, `half`, `quarter`, and any number
  (`17 to nearest 5` → `15`). Plural forms (`tens`, `hundreds`) too.

### 3. Percentages

| Written | Answer |
|---|---|
| `20% off 80` | `64` (discount, always subtracts) |
| `10% on 200` | `220` |
| `15% tip on $80` | `92.00 USD` (tip, always adds) |
| `750 m as % of 3 km`, `50 as % of 200` | `25%` |
| `50 is what % of 200`, `1/8 is what %` | `25%`, `12.5%` |
| `20 is 10% of what` | `200` |
| `20% vat in 120` | `20` (the tax contained in a gross amount: 120 − 120 / 1.2) |
| `15% decrease from 813`, `15% increase from 813` | `691.05`, `934.95` |
| `25% off $60 split 3` | `15.00 USD` (`split N` divides) |
| `$1000 at 5% for 10 years compounded annually` | `1 628.89 USD`; also `monthly`, `quarterly`, `weekly`, `daily` |
| `0.35 as %` | `35%` |

A result shown as a percentage is a value of its own kind, so it prints with `%` and `prev`
sees it as a percentage (`prev of 80` works). `as` joins `in`/`to` as a conversion word
everywhere (`255 as hex`, `#f80 as hsl`).

### 4. Dates and times

| Written | Answer (now = Thu 19 Nov 2026, 17:42, Moscow) |
|---|---|
| `monday`, `Monday` | `Mon, 23 Nov 2026` (the coming one; today if today is that day) |
| `next friday`, `last friday` | `Fri, 27 Nov 2026`, `Fri, 13 Nov 2026` (never today) |
| `monday in 3 weeks`, `friday in 2 weeks` | three weeks after the coming Monday |
| `35 days ago`, `2 hours ago` | a date, a date-time |
| `in 3 days`, `3 days from now`, `1 week from today`, `2 weeks from monday` | dates |
| `days since 1 march`, `days since march` | days since that date (a month alone is its 1st; the most recent past one) |
| `days left in this month`, `hours left in today`, `days left in this year`, `workdays left in this month` | durations |
| `10pm to 2am` | `4 h` (crosses midnight when the second is earlier) |
| `from 1700000000 to 1700003600` | `1 h` |
| `time diff Paris`, `diff Tokyo` | the offset from the user's zone: `-2 h`, `+6 h` |
| `2024-03-15T14:30:00Z`, `2024-03-15T14:30+02:00`, `2024-03-15T14:30` | a moment, shown in the user's zone |
| `week 44 2026`, `week 44` | `Mon, 26 Oct – Sun, 1 Nov 2026` (ISO weeks; the current year when omitted) |
| `workdays in 2026`, `workdays in december`, `workdays until 31 dec` | a count of Mon–Fri days |
| `55 h in workdays` | `6.875 workdays` (8-hour days); `workhours in 2026` → `2088 h` |
| `time in 4 hours in San Francisco` | `now + 4 h` in that zone |
| `time in Brisbane + 4 hours` | that zone's time plus 4 h, with its DST rules |

Rules (my calls):

- A bare ISO date `2026-11-19` stays arithmetic (ruling 6d of the conversions note keeps its
  answer, 1996). Only the timestamp form with `T` is a date.
- `next <weekday>` is that weekday in the next calendar week (Mon–Sun weeks), `last <weekday>` in
  the previous one: on Thu 19 Nov, `next monday` is 23 Nov and `last monday` is 9 Nov.
- `time to Berlin` keeps answering Berlin's current time, as today; only a mode (`by car`, …) or a
  prefix (`driving time`, …) makes it travel time.
- Weekday names are soft (a variable of the name wins) and are a bare value: `monday` alone in
  search answers, as `today` does today.
- Workdays are Monday to Friday; holidays are a non-goal.

### 5. Units

1. **Feet and inches.** `6′2″`, `6'2"`, `5′11″ in cm`, `6 ft 2 in`, `6 ft 2 in in cm`. More
   generally, a quantity directly followed by another quantity of the same dimension is their sum
   (`1 h 30 min`, `2 kg 300 g`, `1 m 20 cm`), shown in the first unit (`1 h 30 min` → `1.5 h`,
   `6'2"` → `6.166666667 ft`, as `1 ft + 2 in` is today). A mixed display appears only when asked
   for (rule 4); a value carries no "mixed" form through arithmetic (my call after the builder
   check).
2. **Area and volume words.** `sq ft`, `sq m`, `square feet`, `square meters`, `sq mi`, `sq km`,
   `cu ft`, `cubic meters`, `cubic feet`, `cubic inches`.
3. **Lower-case data sizes.** `mb gb tb pb` are bytes (`1 tb in gb` → `1000 GB`). `kb` stays the
   kilobit it is today (my call, keeping what works).
4. **Mixed durations.** `100 months in years and months` → `8 years 4 months`;
   `90 seconds to mixed`, `145 min to timespan` → `2 h 25 min`; `in h and min` likewise.
5. **Transfer time.** `transfer 1 TB at 100 Mbps` → `22 h 13 min 20 s` (the existing data ÷ rate,
   shown mixed).
6. **Pace.** A new inverse dimension, as fuel economy is: `min/km`, `min/mi` (aliases `min/mile`),
   `s/km`. `5:00 min/km in km/h` → `12 km/h`; `13:24 min/mile in mph` → `4.48 mph`; `12 km/h in
   min/km` → `5:00 min/km`. A clock token directly before `min/…` is minutes and seconds.
7. **Screen units.** `px`, `rem`, `em`, `pt` is still the pint. `2rem in px` → `32 px` with the
   new preference `rem_base` (text, default `16`). `px` converts to physical lengths only with
   `at N ppi` (alias `dpi`): `2 in in px at 72 ppi` → `144 px`.
8. **More units.** `rankine` (`°R`, `R` is not added: it collides with nothing today but is too
   short), `fortnight`, `decade`, `century`, `chain`, `furlong`, `nibble`.

### 6. Output forms

- `1.75 as fraction` → `1 3/4`; `as mixed` the same; `as improper` → `7/4`; `7/4 as mixed` →
  `1 3/4`. ASCII, so the copy is typeable (my call; the reference shows `1 ¾`). The fraction is the best
  rational approximation with a denominator up to 10 000 that is within 1e-9 relative of the value;
  otherwise `no simple fraction`.
- `1500000 as sci`, `in scientific` → `1.5e6`.
- `0.35 as %` (see 3).

### 7. Colours

The user's choice reverses two non-goals of the 2026-11-22 design (more forms, colour arithmetic).

- **More forms**, read and written: `hwb()`, `lab()`, `lch()`, `oklab()` (CSS Color 4 syntax and
  value ranges), and `cmyk(c%, m%, y%, k%)` (naive, device-independent formula). All are `in`/`to`/
  `as` targets. Output styles follow the existing ones (lab/lch/oklab like oklch: lightness and
  chroma or a/b to 3 decimals for ok-forms and 1–2 for CIE ones, hue 1 decimal).
- **Opacity:** `tomato at 50%` → `#ff634780`.
- **Adjust:** `lighten #12F999 by 10%` → `#44faae`, `darken … by …`, `saturate`, `desaturate`
  (absolute steps in HSL; the reference example is the pin).
- **Invert:** `invert #12F999` → `#ed0666`. **Complementary:** `complementary rebeccapurple` →
  `#669933` (hue + 180° in HSL).
- **Mix:** `mix red and blue` (50%), `mix 30% red and blue` → `#4d00b3` (30% of the first, in
  gamma-encoded sRGB, matching the reference example).
- **Contrast:** `contrast #fff on #12F999` → `1.4:1 Fail`; grades WCAG 2: `AAA` ≥ 7, `AA` ≥ 4.5,
  `AA Large` ≥ 3, else `Fail`.
- **Components:** `hue of #12F999` → `155.1°` (an angle, so `+ 180` and `in rad` work),
  `saturation of`, `lightness of`, `alpha of` (percentages / a number).
- Nesting works (`invert (mix red and blue) in hsl`). The existing four Copy as … actions stay;
  no actions for the new forms (my call: nine actions would crowd the panel).

### 8. Actions

- **Copy Raw Result** on every answer (search tile, Home tile) and as Copy Last Raw Result in a
  sheet: the number without grouping or rounding to display precision, plus its unit code
  (`9312.5 RUB`, `1.609344 km`); a colour copies the shown form.
- **Refresh Currencies** on an answer that used rates: fetches fiat and crypto now (ignoring the
  timers), toasts `Rates updated` or the error, and redraws the tile.
- Results printed as percentages: only the new forms (`as %`, `is what %`, …) print with `%`;
  `15%` and `10% + 5%` keep printing `0.15` and `0.15`.
- Not done (they need new effects in the contract): paste into the active app, put the answer in
  the search field, swap units.

### 9. Distance and travel time

- **Distance**, offline: `distance from Paris to Berlin`, `distance between Paris and Berlin`,
  optionally `in mi`. The great-circle distance between two cities of `tomakast-places`' built-in
  table (6 272 cities, many alternate and Russian names), as a length in km. When a name matches
  several cities, the most populous wins. Works in sheets and search.
- **Travel time**, through the public OSRM server of FOSSGIS
  (`routing.openstreetmap.de/routed-{car,bike,foot}/route/v1/…`, keyless, fair use; it serves
  openstreetmap.org's own routing). Forms: `time from Paris to Berlin by car` (`by bike`,
  `by bicycle`, `on foot`, `walking`), `driving time between Paris and Berlin`, `walking time …`,
  `cycling time …`, and `time to Berlin by car` from the user's location.
  - Search only (my call): sheets are evaluated synchronously and never wait for the network; in a
    sheet these lines say `travel time works in search only`.
  - The search tile appears at once with the route and the straight-line distance, and the
    driving time and road distance (`10 h 47 min · 1 051 km`) once fetched; the request is sent
    after the query rests for 300 ms, as the weather plugin does, and answers are cached in memory
    per (mode, from, to) for the session.
  - Requests carry the `User-Agent` `tomakast-calc/<version>`; a host test checks that this is
    what is sent (the host's client sets `tomakast-plugin` by default).
  - `time to …` without an origin uses `location.request` (needs `location = true`); without a
    location it says so on the tile.
  - Failure (no route, server down) shows on the tile; nothing else in calc depends on it.
  - Copy Result on the search tile copies the fetched time once it has arrived, else the
    straight-line distance.
  - Added to Home, a travel tile does not fetch (my call): it shows the straight-line distance and
    `Travel time works in search`. Background fetching from Home is a non-goal.
- Permissions grow by `http` `routing.openstreetmap.de` and `location`; the user is asked again
  once (expected).

## Non-goals

- Stocks (the user's call: no stable keyless source; Stooq turned out closed to scripts).
- Flights (no keyless status API). Weather (the weather plugin).
- Paste, put in search bar, swap units (contract changes).
- Reference items not in the groups above: physical and chemical constants (`speed of light`, molar
  mass), light years and astronomical units (still out, as in the 2026-11-22 design), flow
  (`L/s in gpm`), dBm, musical pitch, compound units like `kg·m` and newtons, strings
  (`first 10 characters of`), currency names and minor units (`won`, `cents`), `as multiplier`,
  bitwise operators, the time in any named place outside the zone and city tables, holidays.
- Locale decimal commas. Other languages.

## Anti-goals

- A line that works today giving a different answer, except `K` (thousand, by the user's ruling).
  Every existing engine and sheet test still passes, with only the kelvin pins changed.
- Search answering things that are not math: `10k` alone, `5 million` alone, `monday report`.
- Search waiting for the network.
- Breaking other plugins or the contract: no change to `plugin.wit`.

## Constraints

- `calc.wasm` gate: **16 MiB (16 777 216 bytes)**, the user's ruling of 2026-12-07 ("16 MB").
  Measured and recorded in the acceptance note. `tomakast-places` may be linked in.
- Search budgets as today (10 ms for a 1 KiB query through the host; the engine-only figures of
  the conversions note).
- Hand-written, no new crates for parsing, colour or dates (`jiff` already in use stays).
- Specs, plans and notes in English; UI text in English.

## Approaches

1. **Extend calc's own engine (chosen).** Every group is new tokens, parser forms, values and
   tables in `plugins/calc/src/engine/`, as the two earlier designs did; distance and travel time
   live in calc too, because they combine with units (`distance … in mi`) and calc already has
   HTTP, timers and tile redraws.
2. **Embed a third-party engine** (fend, numbat): rejected again, for the reasons of 2026-11-19
   (size, foreign syntax and errors, the search heuristic).
3. **A separate "lookups" plugin for distance and travel time**: rejected; it would duplicate the
   unit conversions and the answer tile, and the user would see two tiles for one query.

## Decided by the user (2026-12-07)

- Groups 1–7 in full; from 8–9 only what needs no contract change, uses a public API, and is not
  another plugin's.
- `k` and `K` both thousand.
- The size gate 16 MB.
- Stocks skipped; travel time through FOSSGIS OSRM.

## Left to the builder

- How percent, fraction, mixed-duration, week-range and contrast values are represented (new
  `Value` variants or display flags), and whether `Value` stays `Copy`.
- The parser forms of the phrase grammar (`is what % of`, `to nearest`, `distance from … to …`)
  and how they coexist with `in`/`to` and multi-word zones.
- Exact alias lists, error wording in the existing style.
- The CIE Lab/LCH formulas (D50 with Bradford adaptation, per CSS Color 4) and tests pinning known
  values.
- Tests: engine tables for every row above, the kelvin change, the search heuristic for each new
  form, sheet parity, a fake OSRM answer for travel time, the new actions.
- The acceptance note `docs/experiments/2026-12-calc-parity-acceptance.md`: size, timings, and a
  user checklist.
