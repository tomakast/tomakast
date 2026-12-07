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
2. **No:** the prompt said "Spike", the bundle's file name (`Spike.app`), not `CFBundleName`. The installed `tomakast.app` should therefore show "tomakast"; checked again after `just install`.
3. Yes for the Developer ID: a rebuild and re-sign started with status 3 and no prompt. The
   ad-hoc case was not tried (the signing decision stands without it).
4. **No.** `ical://ekevent/<calendarItemExternalIdentifier>?method=show&options=more` only
   brings Calendar.app to the front. `ical://ekevent/<eventIdentifier>?method=show&options=more`
   (`eventIdentifier` = `<calendar UUID>:<external id>`) opens Calendar.app at the event.
   `spike open-eid` tries it; `spike open-item` tries `calendarItemIdentifier`.

Also seen: one event shown twice, from two calendars with the same title
("…@gmail.com") and different calendar UUIDs. The two do NOT share an external id:
`1qlie9dpjbjmt1brtcgi5afuuu@google.com` and `4953625i-1qlie9dpjbjmt1brtcgi5afuuu@google.com`
(same title, start and calendar name).

Where meeting links sit (`spike links`: hosts only, 39 events in 7 days): Google Meet events (work account) have no URL or location; the link is in the notes, after which come `tel.meet` and `support.google.com` links. One personal event has Kontur Talk (`*.ktalk.ru`) in the location and Yandex Telemost in the notes; another has a `share.google` link in the location. The meeting hosts list gained `ktalk.ru` and Telemost.
