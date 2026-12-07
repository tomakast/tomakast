# Calc Raycast parity: acceptance

Date: 2026-12-07. Branch `calc-raycast`, measured at `38b2a30` (the final review fixes).
Machine: macOS (Darwin 27.2.0, arm64). Spec:
`docs/superpowers/specs/2026-12-07-calc-raycast-parity-design.md`.

Three parts: [the numbers](#the-numbers), [rulings and known issues](#rulings-and-known-issues)
and the [user checklist](#user-checklist) (result cells blank).

## The numbers

| What | Measured | Budget | How |
|---|---|---|---|
| `calc.wasm` | **1,739,104 bytes** (1.66 MiB): +706,023 over main's 1,033,081 (`0fc319c`, measured the same way) | gate 16 MiB (16,777,216); 15,038,112 bytes (14.34 MiB) spare | `CARGO_TARGET_DIR=target/plugins cargo build --release --target wasm32-wasip2 --manifest-path plugins/calc/Cargo.toml`, then `ls -l target/plugins/wasm32-wasip2/release/calc.wasm` |
| Search, engine only | worst of 1000 random queries ≤ 1 KiB: **49 µs**; the 1 KiB city phrases (`distance from a to a …`, `distance to a to a …`, `time from a to a … by car`): **36 to 190 µs** (`distance from a to a …` 190 µs since a failed pair is also tried as one city and a length) | 10 ms | `cargo test --release --manifest-path plugins/calc/Cargo.toml -- --nocapture search_is_fast` |
| 1000-line sheet, engine only | **3.80 ms** | 50 ms | the same, `sheet_of_1000_lines_is_fast` |
| 10 000-line zone sheet, engine only | **26.3 ms** | 200 ms | the same, `zone_sheet_of_10000_lines_is_fast` |
| Parsing the rate bodies | er-api **52.8 µs**, coingecko **5.8 µs** | 5 ms | the same, `parsing_rates_is_fast` |
| 1 KiB search query, through the host | **1.27 ms** | 10 ms | `cargo test --release -p tomakast-plugin-host --test calc -- --nocapture` (`pad_and_search_stay_within_budget`, `zone_and_currency_queries_stay_within_budget`, `city_phrases_stay_within_budget`) |
| `now in New York` / `100 usd in rub`, through the host | **1.28 ms** / **1.51 ms** | 10 ms | the same |
| 1 KiB `distance from a to a …`, through the host | **1.46 ms** (16.6 ms in review, before the 5-word cap) | 10 ms | the same |
| First city query of a session (`distance from Paris to Berlin`), through the host | **11.9 ms** (12.1 ms in a second run): **over** the 10 ms budget, once | 10 ms | the same; printed, not asserted |
| 1000-line sheet recompute, through the host | **4.50 ms** | 50 ms | the same |

Against the colours note (2026-11-22) the 1000-line sheet is slower (2.38 → 3.80 ms engine,
5.24 → 4.50 ms host: within the noise of one machine to another), the search worst case
doubled (23 → 49 µs). All stay far inside their budgets but one: the first city query of a
session builds the city table (about 6300 cities and their other names, on first use, so a
session with no city phrase never pays it) and takes about 12 ms through the host, over the
10 ms search budget. It is paid once per session; every later city query is under 1.5 ms. A
1 KiB city phrase used to try every end and split of its words with a string join each
(16.6 ms through the host); a city's name is now read from at most 5 words (no main name in
the table has more; 21 other names of 6 or 7 words, such as `Sao Sebastiao do Rio de
Janeiro`, are no longer found), which bounds the work. The wasm grew by two thirds, mostly
the new features (places table for city distances, more words and forms): at 1.66 MiB it is
about 10.4% of the gate, 14.34 MiB spare.

Suites at the end: `cargo test --release --manifest-path plugins/calc/Cargo.toml`: 166
passed in release (debug: 162 passed, 4 timing tests ignored). `cargo test -p
tomakast-plugin-host --test calc`: 60 passed, 5 ignored (timing); 65 passed in release.
`cargo clippy --manifest-path plugins/calc/Cargo.toml --all-targets -- -D warnings` clean.

## Rulings and known issues

- **Search answers a bare quantity sum** (`1 h 30 min` is `1.5 h`, `6'2"` is `6.166666667
  ft`): it is an addition, not a bare value. **A bare ISO timestamp answers** (`2024-03-15T14:30:00Z`
  shows the moment in the user's zone). **`2026-11-19` alone still gives no answer.**
- **Search stays quiet** for `10k`, `5 million`, `2B`, `next steps`, `mix tape`, `distance
  learning`, `week 1 plan`, `transfer money`, `5k run`, `monday report` and `1,000`: pinned in
  `query_heuristic`. None of them answered, so no earlier heuristic needed a fix.
- **Search and sheets agree**: `sheet_parity.rs` has one or more lines from each group
  (`10k * 2`, `3 x 4`, `2(3+4)`, `1,000 + 1`, `5!`, `sqrt 16`, `max(…)`, `20% off 80`,
  `monday`, `35 days ago`, `week 44 2026`, `1 tb in gb`, `tomato at 50%`, `1 h 30 min`,
  `6'2"`, a timestamp, `1 px in rem`). Travel time is search only; in a sheet the line says
  so.
- **Final review rulings.** `from A to B` reads plain numbers only as unix times (both ≥
  1e9: `from 2020 to 2026` and `from 1 to 10` give no answer), a weekday at the end from the
  start (`from monday to friday` is 4 days) and ISO timestamps on both sides. `in
  <duration>` adds only to a moment (`monday in 3 weeks`, `d = 31 dec` then `d in 1 week`);
  after anything else it is main's error `expected a unit after 'in'` (`60 min in 1 h`, and
  `friday = 3` then `friday in 2 weeks`, whose test expected `cannot add a number and week`
  before). A new function name takes a bare number (`cbrt 27`, `asin 1 in deg` → `90 deg`);
  after an old name a number before `in` is still inches (`abs 12 in cm` → `30.48 cm`, as
  before). A search tile that used exchange rates is read again on every draw, so Refresh
  Currencies updates it and Copy Result copies the new value. At most one route request is
  in flight.
- **Found and fixed here: a stack regression in the parser.** `pathological_inputs_do_not_panic`
  runs the parser on a 256 KiB stack (the guest's budget) and overflowed it in a `--release`
  run, a nest of 63 `sqrt(` or 90 `days until`. It is not pre-existing: at main (`0fc319c`)
  the test passes, and a 63-deep `sqrt(` nest needs under 96 KiB there. Cause: `Value::Mixed`
  carried `Parts::Units([Option<Unit>; 3])` by value, so a `Value` and an `Expr` grew from
  48/56 to 168 bytes, and every frame of the recursive parser grew with them (that nest needed
  288 KiB). `Parts::Units` now holds `&'static Unit` entries of the unit table: `Value` and
  `Expr` are 80 bytes (pinned by `values_and_expressions_stay_small`), and the test passes in
  debug and release. Measured at `38b2a30` (native `--release`, the smallest thread stack, in
  8 KiB steps, that runs both `Sheet::eval` and `eval_query` on the line): `sqrt(` × 63
  needs 120 KiB, `days until` × 90 136 KiB, and the worst shapes, now in the test too, 200
  KiB: `2(` × 63, `5! * (` × 63 and `(2)(` × 63 (implied multiplication and a factorial
  inside the nest). That leaves 56 KiB of the 256 KiB; the wasm guest's frames are not
  measured here and may differ.
- **Pre-existing on main, not touched:** `deadline_counts_from_call_start_after_idle` in
  `crates/plugin-host/tests/epoch.rs` and 8 of the 34 tests in `manager.rs` fail on main,
  reproduced identically at `0fc319c` (`epoch.rs`: "trapped after 150.019542ms", window 100
  to 130 ms; `manager.rs:259` and `:225`, `testing.rs:58`). This branch does not touch the
  code they test; they are failures of main, not of this branch.

## User checklist

Run from the worktree root. `just try approve` builds everything, starts the launcher in a
throwaway home with calc approved, and deletes the home on exit. Only one `just try` may
run on the machine at a time. Open the launcher with your hotkey or `just toggle`; `just
log` follows the daemon's log. Values that depend on today's date are given as shapes.

```bash
just try approve
```

| # | What | Expected | Result |
|---|---|---|---|
| R1 | Syntax | `10k * 2` → `20000`; `3 x 4` → `12`; `2(3+4)` → `14`; `5!` → `120`; `sqrt 16` → `4` | |
| R2 | Thousands | `1,000 + 1` → `1001`; `1,000` and `10k` alone give no calculator tile | |
| R3 | Functions | `max(3, 9, 4)` → `9`; `round(2.567, 1)` → `2.6`; `cbrt(27)` → `3` | |
| R4 | Percentages | `20% off 80` → `64`; `15% of 80` → `12`; `1.75 as fraction` → `1 3/4`; `1500000 in scientific` → `1.5e6` | |
| R5 | Weekdays | `monday` → the next Monday (`Mon, …`), `next friday`, `last monday` | |
| R6 | Relative dates | `35 days ago`, `in 10 days`, `days left in this year`: dates and a count | |
| R7 | Week and work days | `week 44 2026` → `Mon, 26 Oct – Sun, 1 Nov 2026`; `workdays in december` a whole number | |
| R8 | Timestamps | `2024-03-15T14:30:00Z` → that moment in your zone; `2026-11-19` alone gives no tile | |
| R9 | Zone diff | `diff Tokyo` (or `time diff Tokyo`): the hours between your zone and Tokyo | |
| R10 | Quantity sums | `1 h 30 min` → `1.5 h`; `6'2"` → `6.166666667 ft`; `100 months in years and months` → years and months | |
| R11 | Unit words | `3 sq m in sq ft`; `2 cubic m in l`; `1 tb in gb` → `1000 GB` | |
| R12 | Transfer | `transfer 1 TB at 100 Mbps` → `22 h 13 min 20 s`; `transfer money` gives no tile | |
| R13 | Screen units | `1 px in rem` → `0.0625 rem`; `24 px in em`; `1920 px in inches at 96 ppi` | |
| R14 | Rem base | Set the preference "REM/EM base (px)" to `10`: `10 px in rem` → `1 rem` | |
| R15 | Colours | `tomato at 50%` → `#ff634780` with a swatch over a checkerboard; `darken #ff8800 by 20%`; `contrast black on white` → `21:1 AAA` | |
| R16 | Copy Raw Result | On `1/3`, Ctrl+K → `Copy Raw Result` puts the full-precision number on the clipboard; Enter copies the shown text | |
| R17 | Refresh Currencies | On `100 usd in eur`, Ctrl+K → `Refresh Currencies`: the rate updates and the action reports the result; with the network off it says the fetch failed and keeps the old rate | |
| R18 | Distance | `distance from Paris to Berlin` → `878 km` (straight line, as the crow flies), captioned `Distance` / `Length`; `distance from Berlin to Barcelona` → `1 500 km`, the whole result in view (the input is cut first), `in mi` → `932 mi`; Ctrl+K → `Copy Raw Result` copies every digit; `Saint-Louis` is the one in Senegal, `St. Louis` the US one; a country's code after a comma picks among namesakes: `distance from St. Petersburg, US to Tampa` → `29 km` | |
| R19 | Travel time | `time from Paris to Berlin by car` → `…` first, then a duration (about 10 h) and the road distance; `time to Berlin by bike` starts from your location (location permission) | |
| R20 | Travel in a sheet | In "Calculator", the line `time from Paris to Berlin by car` says travel time works in search only | |
| R21 | Soft words | In the sheet: `split = 3`, then `split * 2` → `6`; `week = 2`, then `week + 1` → `3` | |
| R22 | Sheet parity | In the sheet, type `20% off 80`, `monday`, `1 h 30 min`: the same text as in search | |
| R23 | Quiet search | `next steps`, `mix tape`, `distance learning`, `week 1 plan`, `5k run`, `monday report`, `5 million`, `2B`: no calculator tile | |
| R24 | Distance from here | `distance to Berlin` → `…` at once (Enter: "Nothing to copy yet"), then the distance from your location (location permission); `distance from Berlin in mi` then answers at once, nothing asked again; with location denied the tile says `Location unknown`. In the sheet, `distance to Berlin` says `location unknown` until the location comes, then shows the distance unasked; `distance = 5 km`, then `distance to mi` → `3.106855961 mi` | |

Stop with Ctrl+C in the `just try` terminal; the throwaway home is deleted on exit.
