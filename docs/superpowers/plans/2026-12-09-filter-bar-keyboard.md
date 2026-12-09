# Filter bar from the keyboard Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Reach and drive the list filter bar from the keyboard.

**Architecture:** Virtual focus `ListState.bar_focus: Option<usize>`. A pure `filter_bar::step`
decides moves. `LauncherView`'s existing action handlers apply it before their own
behaviour.

**Tech Stack:** Rust, GPUI (gpui-kit over gpui-pre 0.3.12).

**Spec:** `docs/superpowers/specs/2026-12-09-filter-bar-keyboard-design.md`

## Global Constraints

- Tab and Shift+Tab are bound only in the `LauncherBar` key context. That context is
  added while the top view is a list with non-empty `filters` and no panel is open.
  Forms keep their own Tab.
- The ring uses `theme::FOCUS_RING_WIDTH` and the strip's focus colour,
  `palette.text.alpha(0.5)`.
- The compose pad's toolbar is unchanged.

## Review Focus

- Space with the bar focused and the field empty opens the menu, not Quick Look.
- Left/Right with the bar focused in a Rows/Columns list move the bar focus, not the
  grid selection or the caret.
- A choice that comes back with fewer filters, or a pop back from a range form, leaves
  no out-of-range focus.
- A mouse press, then typing, behaves as before: there is no stale ring.
- Enter on the bar opens the menu; it does not open the selected row.

---

### Task 1: step function

**Files:** Modify `crates/ui/src/views/filter_bar.rs`.

**Produces:**
- `pub(crate) enum BarKey { Tab, ShiftTab, Left, Right, Up, Down, Enter, Space, Escape }`
- `pub(crate) enum BarMove { Unhandled, Moved, Open(usize) }`
- `pub(crate) fn step(focus: Option<usize>, key: BarKey, len: usize) -> (Option<usize>, BarMove)`

Rules:
- Unfocused: Tab with `len > 0` gives `Some(0)`. Every other key is `Unhandled` and
  leaves the focus unchanged.
- At `i`:
  - Tab gives `min(i+1, len-1)`.
  - Shift+Tab gives `i-1`, or `None` at 0.
  - Left gives `max(i-1, 0)`.
  - Right gives `min(i+1, len-1)`.
  - Up and Escape give `None`.
  - Down, Enter and Space give `Open(i)` and keep `i`.
- Test `bar_keys_move_and_open`: cover each rule, including the two edges and
  `len = 0`.

### Task 2: wiring, ring, hints

**Files:**
- `crates/ui/src/views/list.rs`: add `bar_focus`, with a getter and a setter. Clear it
  on query `Change`; clamp it on update.
- `crates/ui/src/launcher_view/toolbar.rs`: add `bar_key(BarKey, window, cx) -> bool`.
  It opens the menu through `toolbar_clicked`, and a toolbar shortcut moves the focus
  to its button.
- `crates/ui/src/launcher_view.rs`:
  - Add the key context.
  - Call `bar_key` first in `select_prev`, `select_next`, `confirm` (no panel),
    `dismiss` (after panel and preview), `field_left`, `field_right`,
    `strip_next` and `strip_prev`.
  - In `shortcut_key`, Space goes to the bar before the preview.
  - A mouse press clears the focus.
- `crates/ui/src/lib.rs`: bind tab → `StripNext` and shift-tab → `StripPrev` in
  `LauncherBar`.
- `crates/ui/src/views/filter_bar.rs`:
  - `button` takes `focused`. A focused button draws the ring as an absolute inset
    border.
  - Each button gets `aria_keyshortcuts`.
- `crates/ui/src/views/action_panel.rs`: add `with_menu_keys(chips)`, which shows the
  chips at the right of the menu's filter row.

Test: `cargo test -p tomakast-ui filter_bar`. Beyond the 91 baseline failures, none
may be new. Then install and check by hand.
