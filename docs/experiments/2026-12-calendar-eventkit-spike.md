# Calendar: EventKit spike

## Purpose

Answers the macOS risk of the calendar design (`docs/superpowers/specs/2026-12-07-calendar-design.md`,
"macOS: EventKit and permission") before the module depends on it. A throwaway app bundle,
`experiments/eventkit-spike`, asks EventKit for events the way the launcher will.

## How to run

```
experiments/eventkit-spike/run.sh            # build, make and sign Spike.app, start it
experiments/eventkit-spike/run.sh open       # the same, and open the first event via ical://
experiments/eventkit-spike/run.sh --no-open  # build and sign only
SIGN=adhoc experiments/eventkit-spike/run.sh # ad-hoc signature instead of Developer ID
```

The bundle is `app.tomakast.spike`, signed with the first "Developer ID Application" identity,
without hardened runtime. It logs to `experiments/eventkit-spike/spike.log`: the authorization
status, the answer to the prompt, and the next five events in 24 h (title, start, calendar,
`calendarItemExternalIdentifier`, `URL`, location).

## Questions

1. Does the permission prompt appear for the bundle?
2. Is it attributed to "tomakast" (the bundle name)?
3. Does the grant survive a rebuild and re-sign with the same Developer ID? And with an ad-hoc
   signature, does it ask again (confirming that signing is needed)?
4. Does `ical://ekevent/<calendarItemExternalIdentifier>?method=show&options=more` open the
   event in Calendar?

## Results

Run on 2026-12-07, macOS 27.2.1, signed with the Developer ID, two Google accounts plus two
holiday calendars in Internet Accounts.

1. Yes: the first start asked (status 0 → granted, status 3 = full access).
2. See below (asked the user).
3. Yes for the Developer ID: a rebuild and re-sign started with status 3 and no prompt. The
   ad-hoc case was not tried (the signing decision stands without it).
4. **No.** `ical://ekevent/<calendarItemExternalIdentifier>?method=show&options=more` only
   brings Calendar.app to the front. `ical://ekevent/<eventIdentifier>?method=show&options=more`
   (`eventIdentifier` = `<calendar UUID>:<external id>`) opens Calendar.app at the event.
   `spike open-eid` tries it; `spike open-item` tries `calendarItemIdentifier`.

Also seen: the same Google event can come from two calendars with the same title (the same
Google calendar added through two accounts): two occurrences with the same external id and
different `eventIdentifier` prefixes.
