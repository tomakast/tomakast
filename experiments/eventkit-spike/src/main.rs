//! Throwaway spike: does macOS ask an app bundle for calendar access, under which name, does the
//! grant survive a rebuild, and does `ical://ekevent/<id>` open an event? Everything goes to
//! `spike.log` in this folder (the bundle has no terminal). `spike open` opens the first event.

use std::fs::OpenOptions;
use std::io::Write;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use objc2::runtime::Bool;
use objc2_event_kit::{EKAuthorizationStatus, EKEntityType, EKEventStore};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSError, NSRunLoop};

const LOG: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/spike.log");

fn log(line: impl AsRef<str>) {
    let line = line.as_ref();
    println!("{line}");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(LOG) {
        let _ = writeln!(f, "{line}");
    }
}

fn main() {
    // `open` uses calendarItemExternalIdentifier, `open-eid` eventIdentifier, `open-item`
    // calendarItemIdentifier.
    let mode = std::env::args().skip(1).find(|a| a.starts_with("open") || a == "links");
    let open = mode.as_deref().is_some_and(|m| m.starts_with("open"));
    log(format!("--- spike start (open={open})"));
    // SAFETY: a class method without side effects.
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    log(format!("authorization status: {status:?}"));

    // SAFETY: `new` of NSObject.
    let store = unsafe { EKEventStore::new() };
    let run_loop = NSRunLoop::currentRunLoop();
    let pump = |until: &dyn Fn() -> bool, timeout: Duration| {
        let deadline = Instant::now() + timeout;
        while !until() && Instant::now() < deadline {
            let slice = NSDate::dateWithTimeIntervalSinceNow(0.1);
            // SAFETY: the default mode, a valid date.
            unsafe { run_loop.runMode_beforeDate(NSDefaultRunLoopMode, &slice) };
        }
    };

    if status == EKAuthorizationStatus::NotDetermined {
        let done = Arc::new(AtomicBool::new(false));
        let granted = Arc::new(AtomicBool::new(false));
        let block = {
            let (done, granted) = (done.clone(), granted.clone());
            RcBlock::new(move |ok: Bool, _err: *mut NSError| {
                granted.store(ok.as_bool(), Ordering::SeqCst);
                done.store(true, Ordering::SeqCst);
            })
        };
        let ptr: *mut DynBlock<dyn Fn(Bool, *mut NSError)> = &*block as *const _ as *mut _;
        // SAFETY: a block of the declared signature, alive until the call returns and copied
        // by the framework if it keeps it.
        unsafe { store.requestFullAccessToEventsWithCompletion(ptr) };
        pump(&|| done.load(Ordering::SeqCst), Duration::from_secs(60));
        log(format!(
            "prompt answered: {} granted: {}",
            done.load(Ordering::SeqCst),
            granted.load(Ordering::SeqCst)
        ));
    }

    // SAFETY: as above.
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    log(format!("status now: {status:?}"));

    let start = NSDate::now();
    let end = NSDate::dateWithTimeIntervalSinceNow(24. * 3600.);
    // SAFETY: valid dates, no calendar filter.
    let events = unsafe {
        let predicate = store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, None);
        store.eventsMatchingPredicate(&predicate)
    };
    log(format!("events in the next 24 h: {}", events.len()));
    let mut first_id = None;
    // `links` lists every event of the next 7 days and, per field, only the hosts of the links
    // in it (never the paths or the text): where a meeting link sits.
    let links = mode.as_deref() == Some("links");
    if links {
        let end = NSDate::dateWithTimeIntervalSinceNow(7. * 24. * 3600.);
        // SAFETY: valid dates, no calendar filter.
        let week = unsafe {
            let predicate =
                store.predicateForEventsWithStartDate_endDate_calendars(&start, &end, None);
            store.eventsMatchingPredicate(&predicate)
        };
        log(format!("events in the next 7 days: {}", week.len()));
        for event in week.iter() {
            // SAFETY: getters of an event the store handed over.
            unsafe {
                let url = event.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string());
                let location = event.location().map(|s| s.to_string());
                let notes = event.notes().map(|s| s.to_string());
                log(format!(
                    "links: {:?} | {:?} | url {:?} | location {:?} | notes {:?}",
                    event.title().to_string(),
                    event.calendar().map(|c| c.title().to_string()),
                    hosts(url.as_deref()),
                    hosts(location.as_deref()),
                    hosts(notes.as_deref()),
                ));
                // Whether the notes are HTML: the tags only, never the text.
                if let Some(n) = notes.as_deref() {
                    let tags: Vec<&str> = ["<a ", "<br", "<p>", "<b>", "<u>", "<i>", "&nbsp;", "&amp;"]
                        .into_iter()
                        .filter(|t| n.contains(t))
                        .collect();
                    log(format!("  notes markup: {tags:?}"));
                }
            }
        }
    }
    for event in events.iter().take(5) {
        // SAFETY: getters of an event the store handed over.
        unsafe {
            let id = event.calendarItemExternalIdentifier().map(|s| s.to_string());
            let eid = event.eventIdentifier().map(|s| s.to_string());
            let item = event.calendarItemIdentifier().to_string();
            let chosen = match mode.as_deref() {
                Some("open-eid") => eid.clone(),
                Some("open-item") => Some(item.clone()),
                _ => id.clone(),
            };
            first_id = first_id.or(chosen);
            log(format!("  eventIdentifier {eid:?} | calendarItemIdentifier {item:?}"));
            log(format!(
                "event: {:?} | start {} | calendar {:?} | id {:?} | url {:?} | location {:?}",
                event.title().to_string(),
                event.startDate().description(),
                event.calendar().map(|c| c.title().to_string()),
                id,
                event.URL().and_then(|u| u.absoluteString()).map(|s| s.to_string()),
                event.location().map(|s| s.to_string()),
            ));
        }
    }

    if open {
        match first_id {
            Some(id) => {
                let url = format!("ical://ekevent/{id}?method=show&options=more");
                log(format!("opening {url}"));
                let status = Command::new("/usr/bin/open").arg(&url).status();
                log(format!("open exited: {status:?}"));
            }
            None => log("no event to open"),
        }
    }
    log("--- spike end");
}

/// The hosts of the http(s) links in `text`, nothing else of it.
fn hosts(text: Option<&str>) -> Vec<String> {
    let Some(text) = text else { return Vec::new() };
    text.split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"')
        .filter_map(|w| w.strip_prefix("https://").or_else(|| w.strip_prefix("http://")))
        .map(|rest| rest.split(['/', '?', '#']).next().unwrap_or("").to_owned())
        .collect()
}
