# Calendar: acceptance (2026-12-07)

Spec: `docs/superpowers/specs/2026-12-07-calendar-design.md`.
Plan: `docs/superpowers/plans/2026-12-07-calendar.md`.
Spike: `docs/experiments/2026-12-calendar-eventkit-spike.md` (its "Results" are still empty:
the spike has not been run, so the three EventKit questions it asks, the prompt, its
attribution and the grant surviving a rebuild, are open and repeated below).

## How to read this

- "Automated" rows cite the tests that prove the behaviour (`cargo test -p
  tomakast-module-calendar`, run on the Mac; the module has no platform-specific code in the
  ICS path, so the same tests prove Linux). A test proves the logic, not the screen.
- "Manual" rows are for the user. The Result column is empty until someone does the step.
  Agents never ran `just try` or the installed bundle (both grab the keyboard and the menu
  bar), so every manual row is open.
- Platforms: **macOS EventKit** (the installed `.app` bundle, system permission),
  **macOS link** (an ICS link on the Mac, also what `just try` uses outside a bundle),
  **Linux link** (an ICS link on KDE/GNOME).

## Big feed

`big_feed_parses_in_budget` (`modules/calendar/tests/ics.rs`): a 5.29 MB feed of 5000 events
(4500 single, 500 recurring, Google's PRODID) parses in about 30-55 ms in a release build on
an arm64 Mac, after the review fixes (107-112 ms before them). The test asserts under 2 s in
a release build and only the event count in a debug build.

## Goals

### Next event

| # | Check | Kind | macOS EventKit | macOS link | Linux link |
|---|---|---|---|---|---|
| N1 | The next event leads Suggestions on the empty query from `next_event` before its start; default 30 min | Automated: `next_shows_from_lead_time`, `next_item_for_event_in_lead_time` (`agenda`, `modules`) | | | |
| N2 | It goes away 10 minutes after the start, or at its end if sooner | Automated: `next_hides_ten_minutes_after_start` | | | |
| N3 | At most 3, in start order; ties by title | Automated: `next_caps_at_three_in_start_order`, `equal_starts_order_by_title` | | | |
| N4 | All-day, cancelled and declined events are never "next" | Automated: `next_skips_all_day_cancelled_declined`, `cancelled_instance_is_marked`, `declined_by_owner` | | | |
| N5 | `next_event = "off"` shows nothing | Automated: `next_off_shows_nothing`, `no_next_item_when_off` | | | |
| N6 | Enter on the item joins its meeting (opens the link, closes the window); without a link it opens the detail | Automated: `next_actions_copy_and_open_detail` | Manual: Enter in the installed bundle | Manual | Manual |
| N7 | Meeting link found in the right field, by host (Meet, Zoom, Teams, Slack huddles) | Automated: `meet_link_found_in_description`, `x_google_conference_wins`, `conference_and_url_come_first_in_the_meeting_search`, `first_known_host_in_field_order`, `hosts_match_on_label_boundaries` | | | |
| N8 | The item appears and disappears on its own as the minute ticks, with no keystroke | Manual: wait through the lead time with the launcher open | | | |
| N9 | Typing slows nothing: the item is precomputed, no network on the keystroke path | By construction (`next::publish` runs on the tick and refresh, not in search); manual feel check | | | |

### Schedule command

| # | Check | Kind | macOS EventKit | macOS link | Linux link |
|---|---|---|---|---|---|
| S1 | "My Schedule" lists the next 7 days by day: Today, Tomorrow, weekday names; all-day first | Automated: `schedule_sections_today_tomorrow_weekday`, `schedule_all_day_first`, `schedule_rows` | | | |
| S2 | Today drops finished events; an event running over midnight shows on both days | Automated: `schedule_today_drops_finished`, `schedule_shows_ongoing_from_yesterday`, `timed_event_ending_at_midnight_not_on_next_day` | | | |
| S3 | DST days start and end at local midnight | Automated: `schedule_dst_day_boundaries` | | | |
| S4 | Row actions: Join, Open Event, copy link, copy details, Refresh | Automated: `schedule_action_runs_the_event_action` | Manual: Open Event opens Calendar.app at the event (spike question 4) | Manual | Manual |
| S5 | Without any source the view offers "Connect a calendar" | Automated: `schedule_without_sources_offers_connect` | | | |
| S6 | Opening it from root (`calendar/schedule`) and live update while open | Automated: `commands_push_their_views`, `other_views_are_updated_on_their_own` | Manual: leave it open over a minute boundary | Manual | Manual |

### Widgets

| # | Check | Kind | macOS EventKit | macOS link | Linux link |
|---|---|---|---|---|---|
| W1 | Declared: `next` (quarter, single), `today` (single, double), no params | Automated: `declares_both_widgets` | | | |
| W2 | Searching "calendar", "schedule", "agenda", "next meeting" (and layouts) offers both tiles; "calc" offers none | Automated: `search_offers_tiles`, `search_reads_other_layouts` | | | |
| W3 | `next` shows "in 12 min", title, time range; `single` adds the calendar name and a Join button; no event: "No more events today" | Automated: `next_tile_texts`, `next_tile_without_link_has_no_join_and_without_event_says_so` | | | |
| W4 | `today` lists today's ongoing and later events, all-day ones first with "All day", then by start, as many as fit the height (4 at 120 px) | Automated: `today_tile_lists_what_fits`, `today_tile_has_all_day_events_first`, `today_tile_leaves_out_what_is_over`, `rows_fit_pinned` | | | |
| W5b | `next` single fits its 100 px of content (text left, calendar and Join right) | Automated: `next_tile_columns_fit_the_height` (line height 1.618, button 28 px assumed); manual look | | | |
| W6 | `next`: a click or Enter runs the first tile action (Join Meeting, else Open Event) on the event that was drawn; the Join button too; `today`: a press and a release on one row joins or opens that event; Enter opens My Schedule; the search tiles carry the same actions | Automated: `tile_click_joins`, `next_click_acts_on_the_event_that_was_drawn`, `row_click_needs_a_press_and_a_release_on_the_same_row`, `today_action_opens_the_schedule`, `search_tiles_carry_the_actions` | Manual: click, Enter and Ctrl+K on real tiles; click on a `today` row (unit tests cannot show that the canvas over a row fills it) | Manual | Manual |
| W5 | Frames pass the host's frame check | Automated: every widget test runs `check_frame` | | | |
| W7 | "Add to Home" on a search tile puts it on Home; the tile survives a restart | Manual | | | |
| W8 | Settings, Home page lists "Next Event · Calendar" and "Today · Calendar", not "unknown" | Manual (Core's `widget_decl` and the page's fallback are in `dc2c743`) | | | |
| W9 | Both redraw on the minute tick (`RedrawWidget("next")`, `("today")`) | Automated for the effects: `config_change_applies_on_tick`; manual for the picture | | | |
| W10 | Tiles look right: spacing, row height 24 px, no clipping at quarter, single and double widths, light and dark theme | Manual | | | |

### Minimal setup

| # | Check | Kind | macOS EventKit | macOS link | Linux link |
|---|---|---|---|---|---|
| M1 | One system prompt, shown once, attributed to tomakast, no other configuration | Manual (spike questions 1-2) | | n/a | n/a |
| M2 | The grant survives `just install` rebuilding and re-signing with the Developer ID identity; with an ad-hoc signature it is asked again | Manual (spike question 3) | | n/a | n/a |
| M3 | Outside an `.app` bundle (`just try`, `cargo run`) the module never asks for access | Manual: no prompt from the terminal | | n/a | n/a |
| M4 | Denied access: the Calendars view says so and offers links | Manual | | n/a | n/a |
| M5 | "Calendars", "Add calendar": a pasted link is checked, fetched, parsed and saved; bad input stays in the form with the reason | Automated: `adding_link_saves_after_fetch`, `adding_bad_link_keeps_form`, `adding_duplicate_link_is_refused`, `add_form_has_the_link_field` | n/a | Manual: paste a real Google secret address and a Fastmail link | Manual: the same |
| M6 | `webcal://` becomes `https://`; `http://` and other schemes are refused | Automated: `normalize_trims_and_rewrites_webcal`, `normalize_refuses_http_and_junk`, `https_only_never_follows_to_http` | n/a | | |
| M7 | Hide, show and remove a calendar; removal deletes the cache | Automated: `hide_and_show_write_the_config`, `removing_link_drops_cache`, `removing_the_last_link_leaves_a_loadable_file`, `hidden_link_events_are_left_out` | n/a | | |
| M8 | A hand edit of `[calendar]` applies within a minute | Automated: `config_change_applies_on_tick` | n/a | Manual | Manual |
| M9 | Refresh every 5 min, on wake from sleep, and on "Refresh"; offline keeps the cached copy and says when it was fetched | Automated: `refresher_passes_at_start_and_on_poke`, `failed_fetch_keeps_cached_feed`, `cached_feed_reports_when_it_was_stored`; manual for the sleep jump | n/a | Manual: close the lid, open it | Manual |

### Feed correctness (ICS, same on every platform)

| # | Check | Kind |
|---|---|---|
| F1 | RRULE with EXDATE, RDATE, COUNT, UNTIL (UTC and wall time), endless rules only inside the window | Automated: `weekly_rule_skips_exdate`, `rdate_instances_honour_exdate_and_overrides`, `count_and_utc_until_end_the_series`, `endless_rule_expands_only_in_window`, `two_endless_series_both_expand`, `utc_recurring_rule_keeps_utc_exdate_and_override`, `rdate_equal_to_an_instance_is_one_occurrence` |
| F2 | Moved and cancelled instances (RECURRENCE-ID) | Automated: `moved_instance_replaces_original`, `cancelled_instance_is_marked` |
| F3 | Time zones: wall clock kept over DST, gaps and overlaps, floating and UTC times, all-day as local midnight, Windows zone names, unknown zone falls back to local | Automated: `dst_keeps_wall_clock`, `wall_time_in_a_dst_gap_moves_forward`, `dtstart_in_dst_overlap_or_gap_keeps_the_series`, `floating_time_is_local`, `utc_time_is_utc`, `all_day_is_local_midnight`, `windows_zone_name_is_mapped`, `unknown_zone_falls_back_to_local`, `many_zone_aliases_stay_fast` |
| F4 | Google and Fastmail shapes: name, colour, DURATION, owner decline | Automated: `fastmail_feed_reads_name_color_rdate_and_duration`, `declined_by_owner` |
| F5 | Hostile and large input stays in budget and never panics | Automated: `hostile_durations_do_not_panic`, `many_dense_rules_stay_in_budget`, `big_feed_parses_in_budget`, `not_a_calendar_is_an_error` |
| F6 | Body at most 32 MiB, 30 s timeout, at most 5 redirects, https only | Automated: `fetch_reports_status`, `https_only_never_follows_to_http`, `fetch_accepts_calendar_body` |

### Anti-goals

| # | Check | Kind |
|---|---|---|
| A1 | A calendar link is never logged, toasted, shown or in an error string | Automated: `fetch_error_never_contains_link`, `link_status_debug_hides_the_link`; manual: grep the log after adding and refreshing a real link |
| A2 | Config and cache are private (0600 on Unix) | Automated: `a_file_with_links_is_made_private`, `cache_roundtrip_is_private` |
| A3 | No prompt or settings screen on every start or rebuild | Manual (M1-M3) |
| A4 | The root list gets no slower | By construction (see N9); manual feel check |
| A5 | Cancelled and declined events are never "next" | Automated (N4) |

## Not built, on the backlog

CalDAV for Fastmail, Google OAuth, VTIMEZONE offsets for zones with no name that IANA or
Windows tables know (the module falls back to the local zone for them). See
`docs/superpowers/backlog.md`.
