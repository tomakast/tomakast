# Calendar

A built-in `calendar` module: the next event at the top of the empty-query root list, a
schedule command, and Home widgets, as Raycast's Calendar does it.

## Why

The user lives in their calendar and wants the launcher to show what is next and let them
join a meeting with one key, the way Raycast does on macOS. On macOS it must behave like
Raycast. Elsewhere the user did not know how calendars are reached, so this document decides.
Setting it up must take as little effort as possible.

The user's calendars (2026-12-07): personal events mostly in Google Calendar and a few in
Fastmail; work events in Google Workspace. The user does not want to register a Google OAuth
app for now.

## Goals

- **Next event.** On the empty query, the next event leads Suggestions from a configurable
  time before it starts (user: "a setting with a sensible default for how many minutes/hours
  before") until shortly after it starts. Enter joins its meeting.
- **Schedule command.** A command listing upcoming events by day (user: "Schedule for today,
  as in Raycast").
- **Widgets.** Calendar tiles for Home.
- **Minimal setup.** macOS: one system permission prompt, no other configuration. Linux and
  Windows: paste one link per calendar.

## Non-goals

- Creating, editing, deleting, accepting or declining events. Read-only.
- CalDAV, Google API or any OAuth (option B and C below). CalDAV for Fastmail can come later
  if pasting links gets tedious.
- Auto-join, camera preview, transcription, a menu-bar agenda (Raycast has them; not asked).
- Reminders/notifications.
- KDE Akonadi and GNOME Evolution Data Server: no usable API from Rust on KDE (Akonadi is
  reached through C++/Qt libraries only); EDS is GNOME-only. Links cover the user's calendars.

## Anti-goals

- A secret calendar link ending up in a log, a toast, an error message or a crash report.
  The link is a credential: anyone holding it reads the calendar.
- A permission prompt or settings screen on every rebuild or every start.
- The root list getting slower: the next-event item is a precomputed indexed item, never a
  network call on the keystroke path.
- Showing a cancelled or declined event as "next".

## Approaches (decided 2026-12-07)

Google's CalDAV endpoint accepts OAuth only (no app passwords), so without OAuth the only way
into a Google calendar is its "Secret address in iCal format".

- **A. ICS links only (chosen by the user).** One "calendar link" per calendar: Google's secret
  iCal address (personal; Workspace too unless the admin disabled it), Fastmail's calendar
  subscription link. One mechanism, read-only, identical on every OS.
- B. A plus CalDAV for Fastmail (email + app password discovers every calendar). Does not help
  Google, so links are still needed; a second mechanism for a minor account. Deferred.
- C. Google API with the user's own OAuth client. Rejected by the user.

On macOS, regardless of A/B/C: EventKit, which sees every account configured in Calendar.app
(Google, Workspace, Fastmail), as Raycast does.

**Known gap:** if the user's Workspace admin disabled the secret address, work events are not
reachable on Linux/Windows under A. They still are on macOS through EventKit.

## Design

### Sources

The module merges events from up to two sources into one list of occurrences:

1. **ICS links** (all platforms, macOS included). The module fetches each link, parses it and
   expands recurrences into occurrences in a window from the start of today to 8 days ahead.
2. **EventKit** (macOS only). Events of the calendars in Calendar.app the user did not hide,
   in the same window, queried from the local event store.

Links are honoured on macOS too: one code path, and it is the only way to exercise the ICS path
on the user's Mac. An event that comes from more than one calendar (two
EventKit calendars, two links, or a link and EventKit) is shown once, but only when the copies
share the iCalendar UID (a feed's `VEVENT` `UID`; EventKit's `calendarItemExternalIdentifier`)
and the same start instant, which covers each instance of a recurring event. Never match on
title or time alone. The kept copy is the first EventKit one (the system's own account; it
opens in Calendar.app), else the first in order. What a copy carries never decides: a feed can
claim any UID, so its meeting link must not displace a trusted copy. It keeps its own fields, declined state
included, and nothing is merged across copies. The merge runs in `State::occurrences`, after
the hidden-calendar filter, so a hidden calendar's copy never wins and hiding one copy shows
the other. User's decision of 2026-12-07.

An **occurrence** carries: source calendar (name, colour), title, start, end, all-day flag,
location, notes, meeting link (below), status (confirmed/tentative/cancelled), whether the user
declined it, and a way to open it (below).

### ICS fetching and parsing

- `webcal://` is rewritten to `https://`. Plain `http://` is refused (it would send the secret
  in the clear). Any other scheme is refused.
- Fetched with `ureq` (workspace dependency, rustls with webpki roots) on a thread of the
  module's own, 30 s timeout, up to 5 redirects, body capped at 32 MiB (Google feeds of
  long-lived calendars run to several MB). Not through the plugin host's `PublicOnly` agent:
  a self-hosted calendar on the LAN is legitimate for a built-in module.
- Refreshed every 5 minutes, on wake from sleep (the minute tick sees the wall clock jump),
  and by the "Refresh" action. A failed fetch keeps the last good data.
- The last good body of each link is cached under `data_dir/calendar/` (file name: a hash of
  the link, file mode 0600 on Unix), so events show at startup before the network is up.
- Parsing must handle: `RRULE`, `EXDATE`, `RDATE`, `RECURRENCE-ID` overrides (moved and
  cancelled instances), `STATUS:CANCELLED`, all-day (`VALUE=DATE`), `TZID` with IANA names,
  floating times (local zone), UTC times, and a `VTIMEZONE` whose `TZID` is not an IANA name
  (fall back to the `VTIMEZONE`'s offsets, else local time, and log the calendar by name).
- The crate is the builder's choice; none is in the lock today. Candidates to verify on
  crates.io (maintenance, licence, RECURRENCE-ID support): `icalendar` + `rrule`, `calcard`.
  The workspace uses `chrono` (workspace dependency); `jiff` is pinned only in `crates/ui`.
  Pick what the chosen crate uses; do not add a second date library to the module without a
  reason.
- Acceptance fixtures in the module's tests, each a small `.ics`: weekly RRULE with EXDATE; a
  moved instance; a cancelled instance; an all-day event; events in a foreign TZID across a
  DST change; a declined event; and one real-shaped Google feed and one Fastmail feed with
  personal details replaced. Plus a synthetic multi-MB feed parsed within a budget the builder
  measures and records (it runs off the UI thread; the point is it does not take seconds).

### Meeting links

The first URL found, in this order: `CONFERENCE` (RFC 7986), `X-GOOGLE-CONFERENCE`, `URL`,
`LOCATION`, `DESCRIPTION` (EventKit: `URL`, `location`, `notes`), whose host is a known
provider: Google Meet, Zoom, Microsoft Teams, Webex, Slack huddles, FaceTime, Whereby, Jitsi
(`meet.jit.si`), Around, BlueJeans, Amazon Chime (Raycast's list, minus ones with no stable
URL shape). Opened with `tomakast_platform::open::open_url`, so Zoom and Teams links go to the
installed app through the OS's handler.

The plan's first ICS task checks a real Google feed of the user's (the user pastes a link
locally; nothing is committed) for where the Meet link actually sits, before the rule is
fixed in tests.

### What "next event" is

An occurrence qualifies when it is timed (not all-day), not cancelled, and not declined by the
user. Declined:

- EventKit: the current user's participant status is declined.
- ICS: an `ATTENDEE` whose address equals the calendar's owner has `PARTSTAT=DECLINED`. The
  owner is the feed's `X-WR-CALNAME` when it is an email address (Google's primary calendars),
  else unknown, in which case nothing counts as declined.

It shows from **N before its start until 10 minutes after its start** (or its end, if sooner).
At most 3 show, earliest start first (back-to-back meetings).

Setting `[calendar] next_event` (a choice): `off`, `5m`, `10m`, `15m`, `30m`, `1h`, `2h`, `4h`;
**default `30m`**. In the settings window it is "Show next event", on a new Calendar page
(a new `Page::Calendar` in `settings_schema.rs`, with the key in `BUILTIN_KEYS`).

### The next-event item in the root list

- An indexed item of the module, kind Command, `source` = the calendar's name, title = the
  event title, subtitle = "in 12 min · 10:00–10:30" / "now · 10:00–10:30", icon =
  `Icon::Color` of the calendar.
- Its id is per slot, not per event: `calendar-next/1`, `/2`, `/3`. Usage history and item
  hotkeys then attach to "the next event", not to a meeting that is gone in an hour.
- Order: the engine sorts pinned items of one provider by title on ties. These items must
  show by start time; the builder makes the engine keep their order (for example ranking a
  pinned provider's items by their publication order). Small core change.
- **Pinning.** `pin_provider` pins every item of a provider, and the commands must not lead
  Suggestions. So the next-event items live under a second provider, `calendar-next`,
  registered as its own small module that shares the calendar module's state (an
  `Arc<Mutex<…>>` or a channel), and the daemon pins it. Usage is not recorded for these
  items (they would otherwise drag "next event" into history). Core records usage on every
  `ActionFinished` today, so this needs a way to opt out (for example a provider flag set at
  registration, like pinning).
- Actions: **Join meeting** (primary, when there is a link), **Open event** (primary when there
  is no link), Copy meeting link, Copy event details.
- Recomputed by a minute tick (a thread sleeping to the next minute boundary), and after every
  refresh: `replace_items` with the 0–3 current items.

### Opening an event

- macOS, EventKit event: Calendar.app at the event, by
  `ical://ekevent/<eventIdentifier>?method=show&options=more`, with `:` and `@` of the id
  left literal. The EventKit spike (`docs/experiments/2026-12-calendar-eventkit-spike.md`,
  Results 4) found that `calendarItemExternalIdentifier` in that URL only brings Calendar.app
  to the front.
- ICS event: there is no reliable URL to the event in a feed. "Open event" pushes a detail
  view. At its top, the event's attributes as detail fields (`DetailField`, internal to
  built-in modules like `ListLayout`: WIT 0.1 has none), a line each with a small muted
  Lucide icon, the way a Raycast list item shows its metadata: `clock` the time, `link` the
  meeting link (first after the time: it is what the user looks for), `map-pin` the
  location, `calendar` the calendar name; each value on one line, absent ones left out. A
  field's text is the feed's, plain (the UI shows it as is, never as markdown). A field that
  is one http(s) URL shows it without its scheme and trailing slash (the real destination,
  `acme.ktalk.ru/abcdef123`) and links to it; a field holding one URL among other
  text keeps its text and links to that URL. A field's link opens on click only as a
  markdown link does (`markdown::open_link`: `checked_url`, http, https, `mailto`, through the
  view's link opener). A location that is the meeting link, or holds nothing but it, is left
  out. Under the fields, only when there are notes, a divider and the markdown: the notes as
  plain text (no HTML, no remote images; the view's markdown is inert already). The title is
  not in the markdown: the view's header shows it. The notes are escaped; the one exception:
  http, https and `mailto:` URLs found (linkify) in them become markdown links whose text is
  the URL itself, so they can be clicked; the text around them stays escaped. My Schedule's
  detail pane shows the same fields and markdown (`ListRow::detail_fields`) under the row's
  title, which the pane draws as a heading above the fields of a row that has them; it
  scrolls, and starts at the top for each row. Copy Event Details copies the attributes as labelled text lines.

### Commands

- **My Schedule** (`calendar/schedule`, keywords "schedule for today", "today", "agenda",
  "calendar", "events"). A list view (`SearchMode::CoreFilter`, filters by title), sections
  "Today", "Tomorrow", then weekday names up to 7 days ahead. Today shows ongoing and later
  events, not finished ones. Rows: title; subtitle location or calendar; accessories the time
  range (or "All day") and "Now" as a tag for an ongoing event; icon the calendar's colour;
  detail pane with the event's details. Actions as for the next-event item, plus Refresh
  (`mod+r`). Updates in place on the minute tick (`UpdateView`).
- **Calendars** (`calendar/calendars`, keywords "manage calendars", "add calendar"). A list:
  - first row "Add Calendar Link…": pushes a form with one text field (placeholder
    "Paste a calendar link (Google: Settings → calendar → Integrate calendar → Secret address
    in iCal format)"). Submit fetches the link; it is saved only when the body parses as a
    calendar (`BEGIN:VCALENDAR`), else the form stays with an error toast saying what failed
    (unreachable, not a calendar, http refused), never echoing the link;
    the fetch happens inside the `form-submitted` handling (an unsolicited `PopView` is
    ignored), with a progress toast; on success the form pops back to the Calendars list;
  - one row per link: the feed's `X-WR-CALNAME` (else the host), accessory "Updated 3 min
    ago" or the last error as a tag; actions Hide/Show, Remove, Refresh. The link itself is
    never shown;
  - on macOS, one row per EventKit calendar, grouped by account: Hide/Show.
- **Refresh Calendars** (`calendar/refresh`, keywords "reload calendars", "sync calendars",
  "update calendars"). Runs the same refresh as the lists' Refresh action, with its progress
  toast, without opening a view (like "Refresh Weather"). Added on the user's request,
  2026-12-08.
- Every Refresh (command or action) also asks EventKit to sync the system's accounts with
  their servers (`EKEventStore.refreshSourcesIfNecessary`, as Calendar.app's refresh), then
  re-reads them. The sync runs in the system's calendar agent and returns at once; what it
  brings shows on the minute poll. The system decides whether its copy is out of date.
- When there is no source at all (no links; on macOS no access), My Schedule shows one row
  "Connect a calendar" that opens Calendars. On macOS with access denied, the row is "Allow
  calendar access" and opens
  `x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars`.

### Storage and settings

`config.toml`, written with `settings_edit::set_key` + `write_config`, the way the settings
window writes:

```toml
[calendar]
next_event = "30m"
links = ["https://calendar.google.com/calendar/ical/…/private-…/basic.ics"]
hidden = ["<link hash or EventKit calendar identifier>"]
```

- The module's own writes (add, remove, hide, show) apply at once. Other edits of
  `[calendar]` (by hand, by the settings window) apply within a minute: the minute tick
  compares the file's modification time and re-reads it with `Settings::load` when it moved.
  (Amended 2026-12-07: the core has no settings-changed hook for built-in modules — `Module`
  has no such callback, and the daemon's config watcher feeds only hotkeys and preferences —
  so the minute poll replaces a `notify` watcher of the module's own.)
- `links` and `hidden` are listed as known keys (like `FILES_KEYS`) so the settings window
  does not flag them; they have no control in the settings window, the Calendars command is
  their editor.
- The links are stored in plain text, like every other setting. If the backlog's Sync feature
  syncs `config.toml`, it must treat `[calendar] links` as secret. Recorded here, not solved.
- Never logged: log a link by its calendar name or the first 8 hex digits of its hash.

### Widgets

Two widgets, declared by the module (`Module::widgets`), rendered with core `Frame`/`Node`:

- **`calendar/next`**, sizes `quarter`, `single`, no params. The next qualifying event in the
  next 24 hours regardless of the `next_event` window: "in 12 min" / "now", title, time range;
  `single` adds the calendar name and a Join button. Nothing ahead: "No more events today".
  Click: Join if there is a link, else Open event.
- **`calendar/today`**, sizes `single`, `double`, no params. Today's ongoing and later events,
  as many as fit: a colour bar, time, title. Click on a row: as above.

Both redraw on the minute tick (`Effect::RedrawWidget` through `ModuleContext::emit`).

Reaching Home, since "Add to Home" only takes a search tile (`strip/mod.rs`
`takes_add_to_home`): the module is a dynamic source and answers queries matching "calendar",
"my schedule", "agenda", "today's schedule", "today's events", "upcoming events", "next
events", "next meetings", "meetings" (and their readings; 3 characters or more, each query
word a prefix of a word of the phrase, in order, so "today", "next ev" and "upcoming" answer)
with both widgets as search tiles,
so the user adds them with the usual "Add to Home". The settings window's Home page resolves
widget declarations through `PluginCatalog` only (`settings/pages/home.rs` `widget_decl`);
it must also know built-in modules' widget declarations, else a calendar tile shows as unknown
there. How (a built-in section of the catalog, or a second list the window gets) is the
builder's call.

### macOS: EventKit and permission

- `objc2-event-kit` (matching the `objc2` 0.6 / `objc2-foundation` 0.3 already in
  `crates/location` and `crates/platform`), in a small `crates/calendar-macos` or a `macos.rs`
  in the module, launcher-independent like `crates/location`.
- Access: `requestFullAccessToEventsWithCompletion:` (macOS 14+), else
  `requestAccessToEntityType:completion:`. Asked once, when the module starts and the status
  is not determined; the system shows its prompt once, ever. Denied: the states above.
- `just install` writes `NSCalendarsFullAccessUsageDescription` and
  `NSCalendarsUsageDescription` into the bundle's `Info.plist` ("tomakast shows your upcoming
  events and lets you join meetings.").
- Events are re-read on the minute tick (a fresh `EKEventStore` each time), so an edit in
  Calendar.app shows within a minute. (Amended 2026-12-07: the minute re-read replaces
  `EKEventStoreChangedNotification`.)

**Risk, checked first.** "One prompt, then zero configuration" depends on things not verified:
that the prompt appears for the launchd-started bundle, that it is attributed to tomakast (not
a terminal), and that the grant survives `just install` rebuilding the binary (TCC ties a
grant to the code signature; an ad-hoc signature changes with every build). The plan's first
task is a throwaway EventKit spike that checks all three, from the installed bundle.

`just install` never runs `codesign` today, so the binary keeps the linker's ad-hoc signature
and a grant very likely does not survive a rebuild. The user's login keychain has a
"Developer ID Application" identity (checked 2026-12-07). Decided by the user (2026-12-07):
`just install` signs the bundle with the first "Developer ID Application" identity
`security find-identity -v -p codesigning` lists, and falls back to ad-hoc signing (with a
line saying permissions will be asked again) when there is none. This helps location
permission too. (`NSLocationUsageDescription` is also missing from the bundle's `Info.plist`;
out of scope here, noted for a follow-up.)

EventKit is used only from the installed bundle. Outside it (`just try`, `cargo run`) the
module does not ask for access: the prompt would be credited to the terminal. Detecting "in a
bundle": the executable sits in `*.app/Contents/MacOS/`.

### Platforms

| | Source | Setup |
|---|---|---|
| macOS | EventKit + links | one system prompt |
| Linux (KDE, GNOME, …) | links | paste a link per calendar |
| Windows | links | paste a link per calendar |

Nothing in the ICS path is platform-specific. Windows is built and unit-tested in CI as today;
manual testing on the user's Windows machine is left for later.

## Delivery order

1. EventKit spike (throwaway, answers the macOS risk; it changes nothing that ships).
2. ICS links on every platform: fetching, parsing, Calendars command, next event in the root
   list, My Schedule, the settings key. Usable on Linux and testable on the Mac.
3. EventKit source on macOS, the `Info.plist` keys, the access states.
4. Widgets, their search tiles, and the settings Home page knowing built-in widgets.

## Decided by the user

- Raycast's behaviour as the reference; on macOS exactly like Raycast (EventKit).
- The next event is shown from a configurable time before it starts, with a sensible default.
- Option A: ICS links, no OAuth app, no CalDAV for now.
- Work in a separate worktree.
- `just install` signs the bundle with the user's Developer ID Application identity, ad-hoc
  when there is none.

## Spec author's calls (open to challenge)

- Default lead time 30 min; choices off/5m/10m/15m/30m/1h/2h/4h. Raycast's default is 10 min
  with choices 2–30 min; the user asked for hours to be possible.
- Hidden 10 minutes after start (Raycast's default), not at the event's end as said earlier in
  the conversation: a one-hour meeting would otherwise sit at the top for the whole hour.
- Any timed event qualifies, not only events with a meeting link (Raycast's default is links
  only).
- Up to 3 next-event items.
- Enter = Join when there is a link (Raycast's root search does this too); otherwise open the
  event.
- The command is "My Schedule" (Raycast's name), with "schedule for today" as a keyword, and
  shows 7 days, not only today and not Raycast's 3 months.
- Links are managed from the launcher (Calendars command), not the settings window: it can
  validate a pasted link and show each link's state with existing views.
- The macOS permission is asked at module start, not on first use: the next event cannot show
  before access is granted, and first use might never come.
- Links also work on macOS.
- Two widgets, `next` and `today`.
- Second provider `calendar-next` for pinning, not per-item pinning in the engine.

## Left to the builder

- The ICS crate, within the requirements above.
- Module layout (one crate with a `macos.rs`, or a separate macOS crate).
- How the settings Home page learns built-in widget declarations.
- Widget visuals within the existing widget style.
- The exact refresh interval, if 5 minutes turns out wrong for Google's feed caching.
