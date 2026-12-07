//! The calendar module in a real `Core`, started with a live context: its refresh thread,
//! wake-ups and emits, and the toasts a user's "Refresh" gets, in order. The fetch is fake: it
//! fails, each time once the test lets it through, so every step happens in a fixed order
//! whatever the machine's speed. No network, no EventKit (not in an app bundle).

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tomakast_core::store::Store;
use tomakast_core::{Core, CoreUpdate, Effect, LocalNow, RankWeights, ViewEvent, ViewId};
use tomakast_module_calendar::state::{Pass, Shared, lock};
use tomakast_module_calendar::{CalendarConfig, Env, FetchError, modules_with};

/// How long the test waits for any step.
const DEADLINE: Duration = Duration::from_secs(5);
/// No toast arrives within this after the end toast.
const SETTLE: Duration = Duration::from_millis(200);

/// Each test's gate, by the host of its links: the tests run side by side.
static GATES: Mutex<BTreeMap<String, Arc<Mutex<Receiver<()>>>>> = Mutex::new(BTreeMap::new());

/// Fails once its test lets it through.
fn gated_unreachable(link: &str) -> Result<String, FetchError> {
    let host = link.split('/').nth(2).unwrap_or_default();
    let gate = GATES.lock().unwrap().get(host).cloned();
    if let Some(gate) = gate {
        let _ = gate.lock().unwrap().recv();
    }
    Err(FetchError::Unreachable)
}

struct Running {
    core: Core,
    shared: Shared,
    gate: Sender<()>,
    /// Every toast so far, in order.
    toasts: Vec<String>,
    _dir: tempfile::TempDir,
}

/// A core with the calendar module over 3 links on `host`, started.
fn start(host: &str) -> Running {
    let (gate, rx) = mpsc::channel();
    GATES
        .lock()
        .unwrap()
        .insert(host.into(), Arc::new(Mutex::new(rx)));
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("config.toml");
    let links: Vec<String> = (1..=3)
        .map(|i| format!("\"https://{host}/{i}.ics\""))
        .collect();
    std::fs::write(
        &config_file,
        format!("[calendar]\nlinks = [{}]\n", links.join(", ")),
    )
    .unwrap();
    let (cal, _next) = modules_with(
        CalendarConfig {
            config_file,
            data_dir: dir.path().join("data"),
        },
        Env {
            fetch: gated_unreachable,
            ..Env::system()
        },
    );
    let shared = cal.shared();
    let mut core = Core::new(
        Store::open_in_memory().unwrap(),
        RankWeights::default(),
        LocalNow::now(),
    )
    .unwrap();
    core.register(Box::new(cal));
    core.start_modules();
    Running {
        core,
        shared,
        gate,
        toasts: Vec::new(),
        _dir: dir,
    }
}

impl Running {
    /// Applies the core events that came in, keeping the toasts among them.
    fn serve(&mut self) {
        let rx = self.core.events();
        while let Ok(ev) = rx.try_recv() {
            let effects = match self.core.apply(ev, LocalNow::now()) {
                CoreUpdate::ModuleEffects { effects, .. }
                | CoreUpdate::ViewEffects { effects, .. } => effects,
                _ => continue,
            };
            self.toasts
                .extend(effects.into_iter().filter_map(|e| match e {
                    Effect::Toast(t) => Some(t.title),
                    _ => None,
                }));
        }
    }

    /// Serves the core until `done` holds.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + DEADLINE;
        loop {
            self.serve();
            if done(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "no {what}; toasts {:?}, pass {:?}",
                self.toasts,
                lock(&self.shared).pass
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Until the refresh thread is at `done`.
    fn at(&mut self, done: impl Fn(&Pass) -> bool) {
        self.until("pass", |run| done(&lock(&run.shared).pass));
    }

    /// Until `n` toasts came.
    fn toasts_came(&mut self, n: usize) {
        self.until("toast", |run| run.toasts.len() >= n);
    }

    /// Once pass `pass` is on link `n` and `toasts` toasts came, lets that link's fetch end:
    /// the toast for link `n` is in before link `n + 1` starts.
    fn fetch(&mut self, pass: u64, n: usize, toasts: usize) {
        self.at(|p| p.started == pass && p.link.0 == n);
        self.toasts_came(toasts);
        self.gate.send(()).unwrap();
    }

    /// The user chooses "Refresh" in Calendars.
    fn refresh(&mut self) {
        let instance = self.core.module_instance("calendar").unwrap();
        self.core
            .send_view_event(
                "calendar",
                instance,
                &ViewId("calendar/calendars".into()),
                ViewEvent::ActionChosen {
                    row_id: String::new(),
                    action_id: "refresh".into(),
                },
            )
            .unwrap();
    }

    /// The toasts, once nothing more came for a while.
    fn settled(mut self) -> Vec<String> {
        std::thread::sleep(SETTLE);
        self.serve();
        self.toasts
    }
}

#[test]
fn a_refresh_counts_the_links_then_ends() {
    let mut run = start("one.example");
    // The pass at start is nobody's request: no toast.
    for n in 1..=3 {
        run.fetch(1, n, 0);
    }
    run.at(|p| p.ended == 1);
    run.serve();
    assert!(run.toasts.is_empty(), "{:?}", run.toasts);

    run.refresh();
    run.toasts_came(1);
    for n in 1..=3 {
        run.fetch(2, n, 1 + n);
    }
    run.toasts_came(5);
    assert_eq!(
        run.settled(),
        [
            "Refreshing calendars",
            "Refreshing calendars (1 of 3)",
            "Refreshing calendars (2 of 3)",
            "Refreshing calendars (3 of 3)",
            "Some calendars did not refresh",
        ]
    );
}

#[test]
fn a_refresh_chosen_mid_pass_counts_the_next_pass() {
    let mut run = start("two.example");
    // The pass at start is on its first link.
    run.at(|p| p.started == 1 && p.link.0 == 1);
    run.refresh();
    run.toasts_came(1);
    // The rest of it renews the plain toast and ends without ending it.
    run.gate.send(()).unwrap();
    for n in 2..=3 {
        run.at(|p| p.started == 1 && p.link.0 == n);
        run.toasts_came(n);
        run.gate.send(()).unwrap();
    }
    run.at(|p| p.ended == 1);
    // The next pass counts and ends it.
    for n in 1..=3 {
        run.fetch(2, n, 3 + n);
    }
    run.toasts_came(7);
    assert_eq!(
        run.settled(),
        [
            "Refreshing calendars",
            "Refreshing calendars",
            "Refreshing calendars",
            "Refreshing calendars (1 of 3)",
            "Refreshing calendars (2 of 3)",
            "Refreshing calendars (3 of 3)",
            "Some calendars did not refresh",
        ]
    );
}

#[test]
fn the_commands_are_found_by_their_keywords() {
    let mut run = start("three.example");
    run.until("commands", |run| {
        run.core
            .indexed_items()
            .any(|item| item.id.as_str() == "calendar/schedule")
    });
    for query in ["today", "agenda", "events", "schedule for today"] {
        let hits = run.core.search_items(query, LocalNow::now());
        let titles: Vec<&str> = hits.iter().map(|h| h.item.title.as_str()).collect();
        assert_eq!(titles.first(), Some(&"My Schedule"), "{query}: {titles:?}");
    }
}
