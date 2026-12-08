# calc: launcher calculator parity — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** calc answers what the reference launcher calculator answers (groups 1–7 of the spec in full; copy-raw, refresh-rates, city distance and travel time from groups 8–9).

**Architecture:** Everything but travel time is new tokens, parser forms, `Value` kinds and tables in calc's hand-written engine (`plugins/calc/src/engine/`), tested natively with the existing table tests. Distance reads the `tomakast-places` city list. Travel time is an engine value (`Value::Route`) that only search shows; the plugin glue (`lib.rs`, `views.rs`, a new `travel.rs`) fetches OSRM after a 300 ms rest and redraws the tile.

**Tech Stack:** Rust 2024, `jiff` (bundled tzdb, already a dependency), `tomakast-plugin` SDK, `tomakast-places` (new dependency of calc), wasm32-wasip2.

**Spec:** `docs/superpowers/specs/2026-12-07-calc-parity-design.md` (read it with this plan; where a test value below differs from the spec, the plan's value is the corrected one).

## Global Constraints

- No change to `crates/plugin-api/wit/since_v0.1.0/plugin.wit`.
- No new crates for parsing, colour or dates; `tomakast-places` (in-repo) is the only new dependency.
- `calc.wasm` gate: 16 MiB (16 777 216 bytes), measured in the acceptance note.
- Search budgets as today: the existing `search_is_fast`, `sheet_of_1000_lines_is_fast`, `zone_sheet_of_10000_lines_is_fast` tests keep passing.
- Every existing engine, sheet-parity, views and host test keeps its expected value, except the kelvin pins that Task 1 changes (`K` is thousand; kelvin is `kelvin`).
- Specs, plans, notes and UI text in English. Error messages in the existing style (lowercase, no final period).
- Test clock everywhere: `ctx()` in `engine/mod.rs` tests = 2026-11-19T14:42:00Z, zone Europe/Moscow ("Thu, 19 Nov 2026, 17:42 MSK").
- Run engine tests with `cd plugins/calc && cargo test --lib`; the wasm build with `CARGO_TARGET_DIR=target/plugins cargo build --release --target wasm32-wasip2 --manifest-path plugins/calc/Cargo.toml` from the repo root; host tests with `cargo test -p tomakast-plugin-host --test calc`.
- Commit after each task, message `advanced-calc: <task title>`, ending with the session's attribution lines.

## Review Focus

1. Variables that share a new word (`x`, `k`, `monday`, `next`, `ago`, `split`, `mix`, `invert`, `hue`, `transfer`, `distance`): `x = 5` then `x * 2` → `10`; `monday = 3` then `monday + 1` → `4`; `mix = 2` then `mix * 3` → `6`. Owner: Task 1 (x, k), Task 4 (weekdays), Task 7 (colour verbs), Task 9 (distance). Each owner adds the line to its test.
2. Search answering non-math because of a new word: `next steps`, `mix tape`, `distance learning`, `week 1 plan`, `transfer money`, `5k run` → `None`. Owner: Task 11 adds them to `query_heuristic`'s "only looks like math" list.
3. Comma thousands vs arguments: inside any parentheses a comma separates, so `max(1,000,2)` is `max(1, 0, 2)` → `2` and `rgb(1,000,0)` stays three arguments; `1,00` → error. Owner: Task 1 (add `max(1,000,2)` → `2` once Task 2 has `max`: Task 2 adds that row).
4. Moments around DST and month ends: `monday in 3 weeks` across the end of March in Europe, `days left in this month` on the last day of a month → `0 days`. Owner: Task 4 (use `run_at`).
5. Network failures in travel time: an HTTP error, a non-`Ok` OSRM `code`, a response for a route the user already typed past. The tile shows `No route` / the error, a stale answer is cached but never redraws a different query's tile. Owner: Task 10.

---

### Task 1: Syntax — multipliers, `x × ÷`, thousands commas, implicit multiplication, `!`, bare-argument functions, word forms

**Files:**
- Modify: `plugins/calc/src/engine/lexer.rs` (token `Bang`, `×`→`Star`, `÷`→`Slash`, number suffixes `k K M bn T`; quotes are Task 5's)
- Modify: `plugins/calc/src/engine/parser.rs`
- Modify: `plugins/calc/src/engine/eval.rs` (factorial)
- Modify: `plugins/calc/src/engine/units.rs` (`K` → aliases only `kelvin`, `kelvins`; the unit's printed name stays `K`)
- Test: `plugins/calc/src/engine/mod.rs` (new `#[test] fn syntax_conveniences`; update `temperature_is_affine` pins)

**Interfaces:**
- Produces: `Tok::Bang`; `Expr::Factorial(Box<Expr>)`; `Parser::call_arg()` (a function's argument without parentheses); the multiplier table `const MULTIPLIERS: [(&str, f64); N]` in `parser.rs` (suffixes `k K M bn T`, words `thousand million billion trillion`).

- [ ] **Step 1: Write the failing test** `syntax_conveniences` in `engine/mod.rs` tests:

```rust
table(&[
    ("10k", "10000"), ("10K", "10000"), ("2.5k", "2500"), ("5M", "5000000"),
    ("5 million", "5000000"), ("2bn", "2000000000"), ("2 billion", "2000000000"),
    ("1T", "1000000000000"), ("1 trillion", "1000000000000"), ("3 thousand", "3000"),
    ("10k * 2", "20000"), ("2B", "2 B"), ("5m", "5 m"),
    ("3 x 4", "12"), ("3x4", "12"), ("3 x 4 m", "12 m"), ("3 × 4", "12"), ("6 ÷ 2", "3"),
    ("1,000 + 1", "1001"), ("1,234,567.5", "1234567.5"), ("1,00", "error: unexpected ','"),
    ("2(3+4)", "14"), ("(1+2)(3+4)", "21"), ("2pi", "6.283185307"),
    ("5!", "120"), ("0!", "1"), ("2^3!", "64"), ("171!", "error: factorial needs a whole number from 0 to 170"),
    ("2.5!", "error: factorial needs a whole number from 0 to 170"),
    ("sqrt 16", "4"), ("sqrt 16 * 2", "8"), ("sqrt 2^2", "2"),
    ("square root of 625", "25"), ("cube root of 27", "3"), ("2 power 10", "1024"),
    ("2 to the power of 10", "1024"),
    ("300 kelvin in C", "26.85 °C"),
]);
assert_eq!(run("x = 5\nx * 2\n3 x 4\n2x"), ["x = 5", "10", "12", "10"]);
assert_eq!(run("k = 2\nk * 3"), ["k = 2", "6"]);
```
Change the kelvin pins in `temperature_is_affine`: `("300 K in C", …)` → `("300 kelvin in C", "26.85 °C")`, `("0 K in F", …)` → `("0 kelvin in F", "-459.67 °F")`, `("20 C - 5 K", …)` → `("20 C - 5 kelvin", "15 °C")`. (`cube root of` needs `cbrt`, which Task 2 adds; for this task implement `cube root of` directly as `x^(1/3)` with the sign kept, and Task 2 routes it to `Func::Cbrt`.)

- [ ] **Step 2: Run** `cd plugins/calc && cargo test --lib syntax_conveniences` — Expected: FAIL (`unexpected 'k'`).

- [ ] **Step 3: Implement.**
  - Lexer: `×` → `Tok::Star`, `÷` → `Tok::Slash`, `!` → `Tok::Bang`. Number suffixes: when `k K M T` or `bn` follows the digits immediately and then no letter, digit or `_`, the lexer folds it into the number (`Tok::Num(10000.0, "10k")`); with a space it stays a word (`5 M` is an error, `2 B` bytes).
  - Thousands: a token pass `merge_thousands(toks)` in `parser.rs` (next to `merge_compound_units`): `Num(a) Comma Num(b)` where `b`'s text is exactly 3 ASCII digits and `a`'s text is digits, at paren depth 0 (every `LParen` counts) → one `Num`; repeat for `1,234,567`. So `(1,000)` stays an error — accepted.
  - Multiplier words `thousand million billion trillion` in `after_number`, with or without a space. `K` is removed from the unit table's names (`kelvin`, `kelvins` stay, the printed name stays `K`); `units::lookup("K")` returns `None`.
  - `x` as multiplication: in `expr()`, `Tok::Ident("x")` is `Op::Mul` (bp 4,5) when the previous token was a `Num` and the next token is a `Num`. The lexer splits `3x4` into `Num(3) Ident(x4)`; handle it in the same token pass: `Num Ident("x<digits>")` → `Num Ident("x") Num`.
  - Implicit multiplication: in `expr()`, when the next token is `LParen`, or an `Ident` that is `pi` or a variable-like name (not a unit, currency, function, keyword, month, `am`/`pm`, `in`/`to`/`as`/`of`/`mod`, multiplier), and the left side is a number literal or a closing parenthesis, treat it as `*` with bp 4,5. `2e` stays scientific notation (lexer).
  - `!`: postfix in `prefix()`'s `%` loop position but binding tighter than `^`: apply to the atom before `^` is parsed. Evaluate with `Expr::Factorial`; whole 0–170 else the error text above.
  - Bare argument: in `name()`, a `Func` not followed by `(` (and not a colour name, the existing `tan in hex` rule stays) parses `self.expr(7)` (tighter than unary minus 6 and `* /`, looser than `^` 8) as its argument.
  - Word forms in `name()`: `square root of <expr(7)>` → `Call(Sqrt)`, `cube root of` → cube root; `power` and `to the power of` are infix with `^`'s binding powers (8, 8).

- [ ] **Step 4: Run** `cargo test --lib` — Expected: all PASS (the whole suite, not just the new test).
- [ ] **Step 5: Commit** `advanced-calc: syntax conveniences`.

---

### Task 2: Functions — new one-argument functions, multi-argument calls, `round(x, n)`, `to nearest`

**Files:**
- Modify: `plugins/calc/src/engine/parser.rs` (`Func` variants, `Expr::CallN`, `to nearest`)
- Modify: `plugins/calc/src/engine/eval.rs`
- Test: `plugins/calc/src/engine/mod.rs` (`fn more_functions`)

**Interfaces:**
- Consumes: Task 1's `call_arg()`.
- Produces: `Func::{Cbrt, Log2, Exp, Asin, Acos, Atan, Sinh, Cosh, Tanh, Asinh, Acosh, Atanh, Cot, Sec, Csc}`; `enum FuncN { Min, Max, Sum, Avg, Gcd, Lcm, Round }`; `Expr::CallN(FuncN, Vec<Expr>)`; `Expr::Nearest(Box<Expr>, f64)` (the step).

- [ ] **Step 1: Write the failing test** `more_functions`:

```rust
table(&[
    ("cbrt(27)", "3"), ("cbrt(-8)", "-2"), ("cube root of 27", "3"), ("log2(8)", "3"), ("exp(0)", "1"),
    ("asin(1)", "1.570796327 rad"), ("asin(1) in deg", "90 deg"), ("acos(1)", "0 rad"),
    ("atan(1) in deg", "45 deg"), ("sinh(0)", "0"), ("cosh(0)", "1"), ("cot(pi/4)", "1"),
    ("sec(0)", "1"), ("csc(pi/2)", "1"), ("5 sec", "5 s"), ("asin(2)", "error: not a number"),
    ("min(3, 5)", "3"), ("max(3, 5, 4)", "5"), ("sum(1, 2, 3)", "6"), ("avg(1, 2, 3)", "2"),
    ("average(2, 4)", "3"), ("mean(2, 4)", "3"), ("gcd(48, 18)", "6"), ("lcm(4, 6)", "12"),
    ("max(2 h 30 min, 200 min)", "3.333333333 h"), ("min(1 km, 500 m)", "500 m"),
    ("sum(1 km, 1 kg)", "error: cannot add km and kg"), ("gcd(1.5, 3)", "error: gcd needs whole numbers"),
    ("min()", "error: min needs at least one value"), ("5 min", "5 min"),
    ("round(123.456, -1)", "120"), ("round(23.456, 1)", "23.5"), ("round(2.5)", "3"),
    ("3.14159 to nearest hundredth", "3.14"), ("3.3 to nearest quarter", "3.25"),
    ("17 to nearest 5", "15"), ("1234 to nearest hundred", "1200"), ("1234 to nearest hundreds", "1200"),
    ("2.6 to nearest whole", "3"), ("0.123 to nearest tenth", "0.1"), ("7 to nearest half", "7"),
]);
```
(`max(2 h 30 min, …)` needs Task 5's quantity sums; until Task 5 lands, write that row as `max(150 min, 200 min)` → `200 min` and Task 5 adds the mixed-input row.)

- [ ] **Step 2: Run** `cargo test --lib more_functions` — FAIL.
- [ ] **Step 3: Implement.** Inverse trig returns `Value::Num` with unit `rad`. `min(` / `sec(` are functions only when followed by `(`; otherwise the unit, as today. Multi-arg: parse comma-separated `expr(0)` until `)`; all arguments must share one dimension (convert to the first argument's unit with `units::convert`, error `cannot add X and Y` as `binary` words it); the result is in the first argument's unit. `round` with two arguments: `(x * 10^n).round() / 10^n`, `n` a whole number. `to nearest <step>`: in `expr()`, `to` followed by `nearest` parses a step word (`whole|integer|one` 1, `ten(s)` 10, `hundred(s)` 100, `thousand(s)` 1000, `tenth(s)` 0.1, `hundredth(s)` 0.01, `thousandth(s)` 0.001, `half|halves` 0.5, `quarter(s)` 0.25) or a number; result `(x / step).round() * step`, printed through `format::number` (so `0.1`, not `0.1000000001`). `cube root of` → `Func::Cbrt`.
- [ ] **Step 4: Run** `cargo test --lib` — PASS.
- [ ] **Step 5: Commit** `advanced-calc: more functions`.

---

### Task 3: New value kinds, `as`, percentage phrases, fraction / scientific output

**Files:**
- Modify: `plugins/calc/src/engine/mod.rs` (`Value` variants, `quantity()`, `eval_toks` percent tracking, `is_mathy`)
- Modify: `plugins/calc/src/engine/parser.rs`, `eval.rs`, `format.rs`
- Modify: `plugins/calc/src/views.rs` (`result_caption` for the new kinds: `Percentage`, `Fraction`, `Number`)
- Test: `plugins/calc/src/engine/mod.rs` (`fn percentage_phrases`, `fn output_forms`)

**Interfaces:**
- Produces (in `engine/mod.rs`, `Value` stays `Copy`):
  - `Value::Percent(f64)` — the fraction (0.25), printed `25%` (number via `format::number(x * 100)` + `%`); `quantity()` → `Some((x, None))`; `eval_toks` treats a `Value::Percent` result as a percentage for `prev` and variables.
  - `Value::Fraction { number: f64, improper: bool }` — printed by `format::fraction(number, improper) -> Result<String, ()>`; `quantity()` → `Some((number, None))`.
  - `Value::Sci(f64)` — printed `1.5e6` (mantissa at most 10 significant digits, trimmed); `quantity()` → `Some((x, None))`.
  - `Target::{Percent, Fraction { improper: bool }, Sci}`; `as` is a conversion word everywhere (`in`/`to`/`as`), but `as % of` is the phrase below.
  - `Expr::Phrase(Phrase, Vec<Expr>)` with `enum Phrase { Off, On, Tip, AsPercentOf, WhatPercentOf, WhatPercent, OfWhat, Vat, Decrease, Increase, Split, Compound(Period) }`, `enum Period { Annually, Quarterly, Monthly, Weekly, Daily }`.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test]
fn percentage_phrases() {
    table(&[
        ("20% off 80", "64"), ("10% on 200", "220"), ("15% tip on $80", "92.00 USD"),
        ("750 m as % of 3 km", "25%"), ("50 as % of 200", "25%"),
        ("50 is what % of 200", "25%"), ("1/8 is what %", "12.5%"), ("20 is 10% of what", "200"),
        ("20% vat in 120", "20"), ("15% decrease from 813", "691.05"), ("15% increase from 813", "934.95"),
        ("25% off $60 split 3", "15.00 USD"), ("100 split 4", "25"),
        ("$1000 at 5% for 10 years compounded annually", "1 628.89 USD"),
        ("$1000 at 5% for 10 years compounded monthly", "1 647.01 USD"),
        ("0.35 as %", "35%"), ("15%", "0.15"), ("10% + 5%", "0.15"),
        ("255 as hex", "0xff"), ("#f80 as hsl", "hsl(32, 100%, 50%)"),
        ("50 as % of 0", "error: division by zero"), ("5 km as % of 3 kg", "error: cannot divide km by kg"),
    ]);
    assert_eq!(run("50 as % of 200\nprev of 80"), ["25%", "20"]);
    assert_eq!(run("split = 3\nsplit * 2"), ["split = 3", "6"]);
}

#[test]
fn output_forms() {
    table(&[
        ("1.75 as fraction", "1 3/4"), ("1.75 as mixed", "1 3/4"), ("1.75 as improper", "7/4"),
        ("7/4 as mixed", "1 3/4"), ("0.5 as fraction", "1/2"), ("2 as fraction", "2"),
        ("-1.75 as fraction", "-1 3/4"), ("1/3 as fraction", "1/3"),
        ("pi as fraction", "error: no simple fraction"), ("5 km as fraction", "error: a fraction needs a plain number"),
        ("1500000 as sci", "1.5e6"), ("1500000 in scientific", "1.5e6"), ("0.00012 as sci", "1.2e-4"),
        ("1.75 as fraction + 1", "2.75"),
    ]);
}
```

- [ ] **Step 2: Run** `cargo test --lib percentage_phrases output_forms` — FAIL.
- [ ] **Step 3: Implement.** Phrases are infix forms read in `expr()` after a percentage or value (`off`, `on`, `tip on`, `vat in`, `decrease from`, `increase from`, `is what % of`, `is what %`, `is X% of what`, `as % of`, `split`, `at R% for D compounded P`); all words are soft (a variable named so still works, as `split` above). Semantics: off `b·(1−p)`, on/tip `b·(1+p)`, vat `g − g/(1+p)`, decrease/increase `b·(1∓p)`, as % of `a/b` (same dimension, converted) → `Percent`, what % of → same, `is what %` → `Percent(a)`, of what `a/p`, split `a/n`, compound `P·(1+r/k)^(k·years)` where the duration converts to years (`k` = 1, 4, 12, 52, 365). Units and currencies flow through (`$80` keeps USD). Fraction: best rational approximation by continued fractions with denominator ≤ 10 000 whose value is within `1e-9 · max(1, |x|)` of `x`; `mixed` prints `w n/d` (sign before `w`), `improper` `n/d`; whole numbers print plain. `is_mathy`: every new `Expr` is math.
- [ ] **Step 4: Run** `cargo test --lib` — PASS. Also `cargo test --lib sheet_parity`.
- [ ] **Step 5: Commit** `advanced-calc: percentage phrases and output forms`.

---

### Task 4: Dates and times

**Files:**
- Modify: `plugins/calc/src/engine/lexer.rs` (ISO timestamp token)
- Modify: `plugins/calc/src/engine/parser.rs`, `eval.rs`, `time.rs`, `format.rs`
- Modify: `plugins/calc/src/views.rs` (caption `Week` for a span)
- Test: `plugins/calc/src/engine/mod.rs` (`fn weekdays_and_relative_dates`, `fn day_counts_and_weeks`)

**Interfaces:**
- Produces: `Value::Span(Moment, Moment)` (printed `Mon, 26 Oct – Sun, 1 Nov 2026`; with different years each side carries its year: `Mon, 28 Dec 2026 – Sun, 3 Jan 2027`); `Tok::Stamp(i64 /*unix*/, Option<i32> /*offset secs; None = local*/ , String)`; `time::weekday(ctx, weekday: u8 /*0=Mon*/, which: Which) -> Result<Moment, String>` with `enum Which { Coming, Next, Last }`; `time::workdays(from: Moment, to: Moment) -> i64` (Mon–Fri days in `[from, to)` by civil date); a time unit `workday` (8 h, aliases `workdays`) in `units.rs` and `workhours` keyword.

- [ ] **Step 1: Write the failing tests:**

```rust
#[test]
fn weekdays_and_relative_dates() {
    table(&[
        ("monday", "Mon, 23 Nov 2026"), ("Monday", "Mon, 23 Nov 2026"), ("thursday", "Thu, 19 Nov 2026"),
        ("next friday", "Fri, 27 Nov 2026"), ("last friday", "Fri, 13 Nov 2026"),
        ("next monday", "Mon, 23 Nov 2026"), ("last monday", "Mon, 9 Nov 2026"),
        ("monday in 3 weeks", "Mon, 14 Dec 2026"), ("friday in 2 weeks", "Fri, 4 Dec 2026"),
        ("35 days ago", "Thu, 15 Oct 2026"), ("2 hours ago", "Thu, 19 Nov 2026, 15:42 MSK"),
        ("in 3 days", "Sun, 22 Nov 2026"), ("3 days from now", "Sun, 22 Nov 2026, 17:42 MSK"),
        ("1 week from today", "Thu, 26 Nov 2026"), ("2 weeks from monday", "Mon, 7 Dec 2026"),
        ("10pm to 2am", "4 h"), ("9am to 5:30pm", "8.5 h"),
        ("from 1700000000 to 1700003600", "1 h"),
        ("time diff Paris", "-2 h"), ("diff Tokyo", "6 h"),
        ("2024-03-15T14:30:00Z", "Fri, 15 Mar 2024, 17:30 MSK"),
        ("2024-03-15T14:30+02:00", "Fri, 15 Mar 2024, 15:30 MSK"),
        ("2024-03-15T14:30", "Fri, 15 Mar 2024, 14:30 MSK"),
        ("2026-11-19", "1996"),
        ("time in 4 hours in San Francisco", "Thu, 19 Nov 2026, 10:42 PST"),
        ("time in Brisbane + 4 hours", "Fri, 20 Nov 2026, 04:42 AEST"),
        ("time to Berlin", "Thu, 19 Nov 2026, 15:42 CET"),
    ]);
    assert_eq!(run("monday = 3\nmonday + 1"), ["monday = 3", "4"]);
    // DST: Europe switches on 28 Mar 2027.
    assert_eq!(run_at(1_805_000_000, "Europe/Berlin", "monday in 3 weeks").len(), 1);
}

#[test]
fn day_counts_and_weeks() {
    table(&[
        ("days since 1 march", "263 days"), ("days since march", "263 days"),
        ("days left in this month", "11 days"), ("hours left in today", "6.3 h"),
        ("days left in this year", "42 days"), ("workdays left in this month", "7 workdays"),
        ("week 44 2026", "Mon, 26 Oct – Sun, 1 Nov 2026"), ("week 47", "Mon, 16 Nov – Sun, 22 Nov 2026"),
        ("week 53 2026", "Mon, 28 Dec 2026 – Sun, 3 Jan 2027"), ("week 54 2026", "error: no week 54 in 2026"),
        ("workdays in 2026", "261 workdays"), ("workdays in december", "23 workdays"),
        ("workdays until 31 dec", "30 workdays"), ("55 h in workdays", "6.875 workdays"),
        ("workhours in 2026", "2088 h"),
    ]);
    // On the last day of a month nothing is left.
    assert_eq!(run_at(1_796_036_400, "Europe/Moscow", "days left in this month"), ["0 days"]);
}
```
(`1_796_036_400` = 2026-11-30T12:20Z; `1_805_000_000` ≈ 2027-03-14. Check both with `jiff` before relying on them, adjust the instant — not the expectation — if off.)

- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** Weekday names (`monday`…`sunday`, `mon`…`sun` are **not** added: `sun`/`sat` are too common) are soft names resolved in `name_value` when no variable has the name, and are bare values in search (`is_mathy` true, as `today`). `Which::Next` = that weekday in the next Mon–Sun week, `Last` in the previous one; `Coming` = today or later. `<date> in N <time unit>` and `N <unit> from <date|now|today>` add; `N <unit> ago` subtracts from `now` (a day-or-longer unit from `today`'s midnight gives a date, shorter a date-time — mirror how `today + 3 days` vs `now + 2 h` print today). `in N <unit>` at the start of a line = `today`/`now` + N (same rule). `<clock> to <clock>` → duration, adding 24 h when the second is earlier; `from <unix> to <unix>` → duration in the largest unit that keeps it whole (`3600 s` → `1 h`), as `between` does. `[time] diff <zone>` → the zone's UTC offset minus the user's, in `h`. ISO timestamps: the lexer reads `YYYY-MM-DDTHH:MM(:SS)?(Z|±HH:MM)?` (no spaces) into `Tok::Stamp`; anything without `T` lexes as today (arithmetic). `time in N <unit> in <zone>` and `<zone moment> ± duration`: make `in`'s right side accept a following `+`/`-` duration when the target is a zone. `days since <date|month>`: a month alone is its 1st, the most recent not after today. `X left in this month|today|this year`: from now (hours) or today (days) to the start of the next period, days counted as `until` counts them, minus one for "this month/year" day counts so that the last day gives 0. Workdays: Mon–Fri; `in <year|month>` whole period, `until <date>` from tomorrow through the date, `left in this month` from tomorrow through the month's last day. `week N [year]`: ISO 8601 weeks.
- [ ] **Step 4: Run** `cargo test --lib` — PASS.
- [ ] **Step 5: Commit** `advanced-calc: dates and times`.

---

### Task 5: Units — sums, feet and inches, area/volume words, data case, mixed durations, transfer, pace, more units

**Files:**
- Modify: `plugins/calc/src/engine/lexer.rs` (`′ ″ ' "` after a number)
- Modify: `plugins/calc/src/engine/units.rs`, `parser.rs`, `eval.rs`, `format.rs`
- Modify: `plugins/calc/src/views.rs` (`dim_words(Dim::Pace)` = `Pace`)
- Test: `plugins/calc/src/engine/mod.rs` (`fn unit_conveniences`)

**Interfaces:**
- Produces: `Dim::Pace` (inverse, base seconds per metre: `min/km` = `inverse`? No — pace grows as speed falls, so `min/km` is an **inverse** unit of `Dim::Speed`, base m/s: `base = factor / number` with `min/km` factor `1000/60`, `min/mi` factor `1609.344/60`, `s/km` factor `1000`); printed as `m:ss` (`5:00 min/km`) by `format`. `Value::Mixed { number: f64, unit: Unit, parts: Parts }` with `enum Parts { Auto, Units([Option<Unit>; 3]) }`; `Target::Mixed(Parts)`.

- [ ] **Step 1: Write the failing test:**

```rust
#[test]
fn unit_conveniences() {
    table(&[
        ("6 ft 2 in", "6.166666667 ft"), ("6 ft 2 in in cm", "187.96 cm"), ("6'2\" in cm", "187.96 cm"),
        ("6′2″ to m", "1.8796 m"), ("5'11\" in cm", "180.34 cm"), ("1 h 30 min", "1.5 h"),
        ("2 kg 300 g", "2.3 kg"), ("1 m 20 cm", "1.2 m"), ("1 h 30 min + 10 min", "1.666666667 h"),
        ("max(2 h 30 min, 200 min)", "3.333333333 h"),
        ("200 sq ft in m2", "18.58064 m2"), ("1 square meter in sq ft", "10.76391042 sq ft"),
        ("2 cubic meters in l", "2000 l"), ("1 cu ft in l", "28.31684659 l"),
        ("1 tb in gb", "1000 GB"), ("5 mb in kb", "40000 kbit"), ("1 pb in tb", "1000 TB"),
        ("100 months in years and months", "8 years 4 months"), ("90 seconds to mixed", "1 min 30 s"),
        ("145 min to timespan", "2 h 25 min"), ("150 min in h and min", "2 h 30 min"),
        ("6.25 ft in ft and in", "6 ft 3 in"), ("1 h in min and s", "60 min"),
        ("transfer 1 TB at 100 Mbps", "22 h 13 min 20 s"),
        ("5:00 min/km in km/h", "12 km/h"), ("13:24 min/mile in mph", "4.47761194 mph"),
        ("12 km/h in min/km", "5:00 min/km"), ("10 km/h in min/mi", "9:39 min/mi"),
        ("491.67 rankine in C", "0 °C"), ("1 fortnight in days", "14 days"), ("1 decade in years", "10 years"),
        ("1 century in years", "100 years"), ("1 chain in yd", "22 yd"), ("1 furlong in m", "201.168 m"),
        ("1 nibble in bit", "4 bit"),
        ("1 kg 2 m", "error: cannot add kg and m"),
    ]);
}
```
(If `yd` is not in the unit table, add it with aliases `yard yards`; check `units::lookup("yd")` first.)

- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** Sums: in `after_number`, after a unit, if the next tokens are `Num Unit` of the same dimension, build `Bin(Add)`; `in` as inch inside `6 ft 2 in in cm` is resolved by the existing `split_inch_conversion` once the sum consumes `2 in`. Quotes: a `'`/`′` right after a number is `ft`, `"`/`″` is `in` (lexer emits `Tok::Ident("ft")` / `Tok::Ident("in")` and the sum rule joins them); a `"` elsewhere stays an error. Area/volume words: in `merge_compound_units`, `sq|square <len>` → `<len>2`, `cu|cubic <len>` → `<len>3`, with plural length names; printed names `sq ft`, `sq mi`, `sq in` for the imperial squares (keep `m2`, `km2`, `cm2` as today). Lower-case `mb gb tb pb` are aliases of the byte units; `kb` stays `kbit`. Mixed: `in years and months`, `in h and min`, `in ft and in` (2 or 3 units joined by `and`, same dimension, largest first) → `Parts::Units`; `to mixed|timespan` → `Parts::Auto` (time: `day h min s`, skipping zero parts, no leading/trailing zero parts; other dims: error `mixed needs a duration`). Each part but the last is whole (floor), the last rounded to 10 significant digits; months are 1/12 year (the calendar-free factors already in `units.rs`). `transfer <data> at <rate>` = data ÷ rate shown `Parts::Auto`. Pace: a `Tok::Clock(m, s)` directly before `min/km|min/mi|min/mile` is `m + s/60` minutes; `format` prints pace units as `m:ss <name>` (rounded to whole seconds, `60` carries). More units: `rankine` (`°R`; affine factor 5/9, offset 0), `fortnight` (14 d), `decade`, `century` (10 and 100 years, plural forms), `chain` (20.1168 m), `furlong` (201.168 m), `nibble` (4 bit). All new names soft; extend `unit_names_collide_with_nothing_new`.
- [ ] **Step 4: Run** `cargo test --lib` — PASS.
- [ ] **Step 5: Commit** `advanced-calc: unit conveniences`.

---

### Task 6: Screen units with a `rem_base` preference

**Files:**
- Modify: `plugins/calc/src/engine/units.rs` (`Dim::Screen`: `px` 1, `rem`/`em` 16), `mod.rs` (`Context.rem: f64`, default 16, builder `Context::with_rem(self, px: f64) -> Self`), `parser.rs` (`at N ppi|dpi` after a target), `eval.rs`
- Modify: `plugins/calc/plugin.toml` (`[[preferences]] key = "rem_base", title = "REM/EM base (px)", kind = "text", default = "16"`), `plugins/calc/src/lib.rs` (`with_context` reads `preferences::get("rem_base")`, a positive number else 16)
- Modify: `plugins/calc/src/views.rs` (`dim_words(Dim::Screen)` = `Screen size`)
- Test: `plugins/calc/src/engine/mod.rs` (`fn screen_units`)

**Interfaces:**
- Produces: `Context::with_rem`, `Dim::Screen`, `Target::UnitAt(Unit, f64 /*ppi*/)` (or an `Expr::Convert` with the ppi carried — builder's choice).

- [ ] **Step 1: Write the failing test:**

```rust
#[test]
fn screen_units() {
    table(&[
        ("2rem in px", "32 px"), ("32px in rem", "2 rem"), ("1.5 em in px", "24 px"),
        ("2 in in px at 72 ppi", "144 px"), ("144 px in in at 72 dpi", "2 in"),
        ("2 in in px", "error: px needs a resolution: add 'at 96 ppi'"),
    ]);
    let ctx = ctx().with_rem(10.0);
    assert_eq!(Sheet::eval("2rem in px", &ctx).iter().map(show).collect::<Vec<_>>(), ["20 px"]);
}
```
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** `rem`/`em` conversion scales by `ctx.rem / 16`. `px` ↔ length only through `at N ppi` (1 in = N px). `pt` stays the pint. Calc's `on_event(PreferencesChanged)` already redraws pads; keep its comment accurate ("the time zone or `rem_base` changed").
- [ ] **Step 4: Run** `cargo test --lib` and `cargo test -p tomakast-plugin-host --test calc` — PASS (the manifest's new preference must load).
- [ ] **Step 5: Commit** `advanced-calc: screen units`.

---

### Task 7: Colours — more forms, opacity, adjust, invert, complementary, mix, contrast, components

**Files:**
- Modify: `plugins/calc/src/engine/color.rs` (`Form::{Hwb, Lab, Lch, Oklab, Cmyk}`, `from_hwb`, `from_lab`, `from_lch`, `from_oklab`, `from_cmyk`, formatters, `lighten`, `saturate`, `invert`, `complement`, `mix`, `contrast`, `hue/saturation/lightness`)
- Modify: `plugins/calc/src/engine/parser.rs` (`ColorFn::{Hwb, Lab, Lch, Oklab, Cmyk}`; `TARGET_WORDS`; verbs), `eval.rs`, `format.rs`, `mod.rs`
- Modify: `plugins/calc/src/views.rs` (caption `Contrast` for a contrast value)
- Test: `plugins/calc/src/engine/mod.rs` (`fn colour_operations`)

**Interfaces:**
- Produces: `Value::Contrast(f64)` printed `1.4:1 Fail` (ratio with 1 decimal, trimmed; `21:1 AAA`); `Expr::ColorOp(ColorOp, Vec<Expr>)` with `enum ColorOp { At, Lighten, Darken, Saturate, Desaturate, Invert, Complement, Mix, Contrast, Hue, Saturation, Lightness, Alpha }`.

- [ ] **Step 1: Write the failing test:**

```rust
#[test]
fn colour_operations() {
    table(&[
        ("tomato at 50%", "#ff634780"), ("lighten #12F999 by 10%", "#44faae"),
        ("darken #44faae by 10%", "#12f999"), ("invert #12F999", "#ed0666"),
        ("complementary rebeccapurple", "#669933"), ("mix 30% red and blue", "#4d00b3"),
        ("mix red and blue", "#800080"), ("contrast #fff on #12F999", "1.4:1 Fail"),
        ("contrast black on white", "21:1 AAA"), ("contrast #777 on white", "4.5:1 AA"),
        ("hue of #12F999", "155.0649351 deg"), ("hue of #12F999 + 180 deg", "335.0649351 deg"),
        ("lightness of #12F999", "52.35294118%"), ("alpha of tomato at 50%", "0.5019607843"),
        ("#ff0000 in hwb", "hwb(0 0% 0%)"), ("hwb(0 0% 0%)", "#ff0000"),
        ("#ff0000 in oklab", "oklab(0.628 0.225 0.126)"), ("#ff0000 in lab", "lab(54.29 80.8 69.89)"),
        ("#ff0000 in lch", "lch(54.29 106.84 40.85)"), ("#ff0000 in cmyk", "cmyk(0%, 100%, 100%, 0%)"),
        ("cmyk(0%, 100%, 100%, 0%)", "#ff0000"), ("lab(54.29 80.8 69.89)", "#ff0000"),
        ("invert (mix red and blue) in hsl", "hsl(120, 100%, 49.8%)"),
        ("invert 5", "error: invert needs a color"), ("mix red and 5", "error: mix needs two colors"),
    ]);
    assert_eq!(run("mix = 2\nmix * 3\ninvert = 4\ninvert"), ["mix = 2", "6", "invert = 4", "4"]);
}
```
(The CIE values are CSS Color 4's for `#ff0000` — D50, Bradford; the builder verifies them against the spec's formulas and adjusts the last digit only if the reference rounds differently. `contrast #777 on white` is 4.48:1 → prints `4.5:1` but grades by the unrounded ratio: `AA Large`. Fix the row to `"4.5:1 AA Large"` if so.)

- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** Verbs are soft words at the start of a value (`lighten X by P`, `darken`, `saturate`, `desaturate`: absolute ±P on HSL lightness/saturation, clamped; `invert X`: 1 − channel; `complementary X`: HSL hue + 180; `mix [P] X and Y`: P of X (default 50%), gamma-encoded sRGB, alpha mixed alike; `contrast X on Y`: WCAG 2 relative luminance, grade AAA ≥ 7, AA ≥ 4.5, AA Large ≥ 3, else Fail; `hue|saturation|lightness|alpha of X`: hue an angle in `deg`, saturation/lightness `Value::Percent`, alpha a plain number). `X at P%` sets alpha. The verb's result keeps the input's display form. Forms: CSS Color 4 `hwb(h w% b%)`, `lab(L a b)`, `lch(L C h)`, `oklab(L a b)`, plus `cmyk(c%, m%, y%, k%)` (naive: k = 1 − max(r,g,b)); outputs: hwb like hsl (≤1 decimal), lab/lch 2 decimals trimmed, oklab 3 decimals trimmed, cmyk whole percents. The existing four Copy as … actions stay; none are added.
- [ ] **Step 4: Run** `cargo test --lib` — PASS.
- [ ] **Step 5: Commit** `advanced-calc: colour operations and forms`.

---

### Task 8: Actions — Copy Raw Result, Refresh Currencies

**Files:**
- Modify: `plugins/calc/src/engine/format.rs` (`pub fn raw(value: &Value) -> String`)
- Modify: `plugins/calc/src/views.rs` (`ACTIONS` += `("copy-raw", "Copy Raw Result")`; `HOME_ACTIONS` += `("copy-raw-live", "Copy Raw Result")`; a rates answer (`used.fiat || used.crypto`) also gets `("refresh-rates", "Refresh Currencies")` on both tiles; the pad gets `("copy-last-raw", "Copy Last Raw Result")`)
- Modify: `plugins/calc/src/lib.rs` (`answer_event`, `sheet_event`, `on_event(HttpDone)` toast), `plugins/calc/src/rates.rs` (`Feeds::refresh_now(&mut self, now: i64)`, `Feeds::manual: bool`)
- Test: `views.rs` tests (`fn raw_and_refresh_actions`), `rates.rs` tests (`fn refresh_now_fetches_both_feeds`), `format.rs` tests (`fn raw_numbers`)

**Interfaces:**
- Produces: `format::raw(&Value) -> String`; `views::raw_for(input: &str, ctx: &Context) -> Option<String>`; `Feeds::refresh_now`.

- [ ] **Step 1: Write the failing tests.** `raw_numbers`: `raw(100 usd in rub)` → `"9312.5 RUB"`, `raw(1 mi in km)` → `"1.609344 km"`, `raw(0.1 + 0.2)` → `"0.3"`, `raw(1/3)` → `"0.333333333333333"` (15 significant digits, trimmed, no grouping), `raw(#ff8800)` → `"rgb(255, 136, 0)"` (a colour copies its shown form), `raw(now)` → the shown date. `raw_and_refresh_actions`: the action ids of `answer("100 usd in rub")` are `["copy", "copy-both", "copy-raw", "refresh-rates"]`, of `answer("2+2")` `["copy", "copy-both", "copy-raw"]`; the Home frame of `100 usd in rub` has `["copy-live", "copy-both-live", "copy-raw-live", "refresh-rates"]`. `refresh_now_fetches_both_feeds`: after `refresh_now`, both feeds have a request in flight even when neither is due.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** `refresh-rates` calls `rates::with(|f| f.refresh_now(now))` and returns no effect; when the requests it started answer (`answered`), `on_event(HttpDone)` adds `Effect::toast(Toast::success("Rates updated"))` (or `Toast::error("Rates not updated: <reason>")`) and `Effect::redraw_widget(ANSWER)` to the pad updates, once per manual refresh. Copy raw: recompute from the tile's input (`raw_for`), fall back to the shown result.
- [ ] **Step 4: Run** `cargo test --lib` and `cargo test -p tomakast-plugin-host --test calc` — PASS.
- [ ] **Step 5: Commit** `advanced-calc: copy raw result and refresh currencies`.

---

### Task 9: Distance between cities

**Files:**
- Modify: `plugins/calc/Cargo.toml` (`tomakast-places = { path = "../../crates/places" }`)
- Modify: `crates/places/src/cities.rs` (make the haversine `km` `pub fn km(lat1, lon1, lat2, lon2) -> f64`, no behaviour change)
- Create: `plugins/calc/src/engine/places.rs` (`pub fn city(text: &str) -> Option<(f64, f64)>`, a `thread_local`/`OnceLock` `Cities::builtin()`; `pub fn split_cities(words: &[String]) -> Option<((f64,f64),(f64,f64))>`)
- Modify: `plugins/calc/src/engine/parser.rs` (`distance from A to B`, `distance between A and B`, then optional `in <unit>`), `eval.rs`
- Test: `plugins/calc/src/engine/mod.rs` (`fn distances`)

**Interfaces:**
- Produces: `engine::places::city(text) -> Option<(f64, f64)>` (lat, lon), used by Task 10; `Expr::Distance((f64,f64),(f64,f64))` evaluating to `Value::Num` in `km`.

- [ ] **Step 1: Write the failing test:**

```rust
#[test]
fn distances() {
    let km = |q: &str| one(q).trim_end_matches(" km").parse::<f64>().unwrap();
    assert!((870.0..885.0).contains(&km("distance from Paris to Berlin")));
    assert!((870.0..885.0).contains(&km("distance between Paris and Berlin")));
    assert!((630.0..640.0).contains(&km("distance from Москва to Санкт-Петербург")));
    assert!((5560.0..5590.0).contains(&km("distance from New York to London")));
    assert!(one("distance from Paris to Berlin in mi").ends_with(" mi"));
    table(&[("distance from Paris to Nowhereville", "error: unknown city 'Nowhereville'")]);
    assert_eq!(run("distance = 5\ndistance * 2"), ["distance = 5", "10"]);
}
```
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** The words between `from`/`between` and `to`/`and` are one city (multi-word, any case, Cyrillic, via `Cities::find`); try the longest split first when the name itself contains `to`/`and` (rare; the first split that names two cities wins). `distance` is a soft word. Measure `cargo test --lib search_is_fast` stays within budget: build `Cities` lazily, only when a query contains `distance` or travel words.
- [ ] **Step 4: Run** `cargo test --lib` — PASS.
- [ ] **Step 5: Commit** `advanced-calc: distance between cities`.

---

### Task 10: Travel time through OSRM (search only)

**Files:**
- Modify: `plugins/calc/src/engine/mod.rs` (`Value::Route(Route)`; `Sheet::eval` turns a route into `LineResult::Error("travel time works in search only")`)
- Modify: `plugins/calc/src/engine/parser.rs`, `eval.rs`
- Create: `plugins/calc/src/travel.rs` (cache, pending request, URL, response parsing, debounce)
- Modify: `plugins/calc/src/views.rs` (the route tile: input as typed, result `10 h 47 min · 1 051 km` or `…` while fetching, caption `Driving` / `Cycling` / `Walking`; a Home tile with no query shows the straight-line distance and caption `Travel time works in search`)
- Modify: `plugins/calc/src/lib.rs` (`TimerFired`, `HttpDone`, `Location` routing; copy uses the cache)
- Modify: `plugins/calc/plugin.toml` (`http += "routing.openstreetmap.de"`, `location = true`)
- Test: `engine/mod.rs` (`fn travel_queries`), `travel.rs` tests, `crates/plugin-host/tests/calc.rs` (`travel_time_fetches_after_rest`, with a fake HTTP responder)

**Interfaces:**
- Consumes: Task 9's `engine::places::city`.
- Produces: `pub struct Route { pub from: Option<(f64, f64)>, pub to: (f64, f64), pub mode: Mode }`, `pub enum Mode { Car, Bike, Foot }` (Copy); `travel::url(mode, from, to) -> String` = `https://routing.openstreetmap.de/routed-{car|bike|foot}/route/v1/driving/{lon},{lat};{lon},{lat}?overview=false`; `travel::parse(status: u16, body: &[u8]) -> Result<(f64 /*s*/, f64 /*m*/), String>`; `travel::format(seconds, metres) -> String` (`10 h 47 min · 1 051 km`; under an hour `25 min · 18 km`; under 10 km one decimal: `4.2 km`).

- [ ] **Step 1: Write the failing tests.** Engine:

```rust
#[test]
fn travel_queries() {
    let route = |q: &str| matches!(eval_query(q, &ctx()), Some(Value::Route(_)));
    for q in ["time from Paris to Berlin by car", "time from Paris to Berlin by bike",
              "time from Paris to Berlin on foot", "driving time between Paris and Berlin",
              "walking time from Paris to Berlin", "cycling time between Paris and Berlin",
              "time to Berlin by car"] {
        assert!(route(q), "{q}");
    }
    assert!(!route("time to Berlin"));
    assert_eq!(one("time from Paris to Berlin by car"), "error: travel time works in search only");
}
```
`travel.rs`: `parse(200, br#"{"code":"Ok","routes":[{"duration":38824.3,"distance":1050893.2}]}"#)` → `Ok((38824.3, 1050893.2))`; `parse(200, br#"{"code":"NoRoute","routes":[]}"#)` → `Err("No route")`; `parse(503, b"")` → `Err("Routing server error 503")`; `format(38824.3, 1050893.2)` → `"10 h 47 min · 1 051 km"`; `format(1500.0, 4200.0)` → `"25 min · 4.2 km"`. Host: search `time from Paris to Berlin by car`, the tile shows `…`; fire the 300 ms timer; the fake HTTP gets one request to `routing.openstreetmap.de/routed-car/…` with header `user-agent: tomakast-calc/0.1.0`; answer it with the JSON above; the plugin emits `redraw-widget("answer")` and the tile then shows `10 h 47 min · 1 051 km`; `copy` copies that.
- [ ] **Step 2: Run** — FAIL.
- [ ] **Step 3: Implement.** Mirror the weather plugin's rest timer (`plugins/weather/src/lib.rs` `SEARCH_REST_MS`, `start_rest`/`stop_rest`): each search with a route stores it as pending and restarts a 300 ms one-shot timer; on fire, if not cached and no request for it is in flight, send the request (`Request` with the `user-agent` header). Cache by `(mode, from, to)` rounded to 4 decimals, for the session, both successes and errors (an error is retried on the next search of that route). `from: None`: call `location::request()` once per search rest; use the answer's coordinates; without one, the tile says `Location unknown`. A response whose key is not the current pending route is cached but redraws nothing. `HttpDone` must tell route answers from rate answers (keep a set of route request ids in `travel.rs`).
- [ ] **Step 4: Run** `cargo test --lib`, `cargo test -p tomakast-plugin-host --test calc` — PASS.
- [ ] **Step 5: Commit** `advanced-calc: travel time`.

---

### Task 11: Search heuristic sweep, sheet parity, acceptance note

**Files:**
- Modify: `plugins/calc/src/engine/mod.rs` (`query_heuristic`), `plugins/calc/src/sheet_parity.rs`
- Create: `docs/experiments/2026-12-calc-parity-acceptance.md`
- Modify: `docs/superpowers/backlog.md` only if it lists calc items this closes (check; otherwise leave it)

- [ ] **Step 1: Extend `query_heuristic`.** Answers: `10k * 2` → `20000`, `3 x 4` → `12`, `5!` → `120`, `sqrt 16` → `4`, `20% off 80` → `64`, `1.75 as fraction` → `1 3/4`, `monday` → `Mon, 23 Nov 2026`, `35 days ago` → `Thu, 15 Oct 2026`, `week 44 2026`, `1 tb in gb` → `1000 GB`, `tomato at 50%` → `#ff634780`, `distance from Paris to Berlin` (some answer). No answer: `10k`, `5 million`, `2B`, `next steps`, `mix tape`, `distance learning`, `week 1 plan`, `transfer money`, `5k run`, `monday report`, `1,000`.
- [ ] **Step 2: Extend `sheet_parity`** with one line from each task's table, so search and sheets agree.
- [ ] **Step 3: Run** `cargo test --lib`, `cargo test -p tomakast-plugin-host --test calc`, `cargo clippy --manifest-path plugins/calc/Cargo.toml --all-targets -- -D warnings`, and the wasm release build; record `ls -l target/plugins/wasm32-wasip2/release/calc.wasm` against the 16 MiB gate and the timings of `search_is_fast` / `sheet_of_1000_lines_is_fast` (run with `--release --ignored` if they are ignored in debug; check how the conversions note measured them).
- [ ] **Step 4: Write the acceptance note**: size vs gate, timings, and a user checklist of 20–30 queries to type with `just try` (one or two per group), including travel time and Refresh Currencies.
- [ ] **Step 5: Commit** `advanced-calc: search sweep and acceptance note`.
