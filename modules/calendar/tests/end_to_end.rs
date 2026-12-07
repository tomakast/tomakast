//! The calendar module in a real `Core`, started with a live context: its refresh thread,
//! wake-ups and emits, and the toasts a user's "Refresh" gets, in order. The fetch is fake
//! (it waits a moment and fails); no network, no EventKit (not in an app bundle).

use std::time::{Duration, Instant};

use tomakast_core::store::Store;
use tomakast_core::{Core, CoreUpdate, Effect, LocalNow, RankWeights, ViewEvent, ViewId};
use tomakast_module_calendar::state::{Shared, lock};
use tomakast_module_calendar::{CalendarConfig, Env, FetchError, modules_with};

/// Long enough that the module serves each link's wake-up before the next link starts.
const FETCH: Duration = Duration::from_millis(60);
/// How long the test waits for anything.
const DEADLINE: Duration = Duration::from_secs(5);
/// No toast arrives within this after the end toast.
const SETTLE: Duration = Duration::from_millis(400);

fn slow_unreachable(_: &str) -> Result<String, FetchError> {
    std::thread::sleep(FETCH);
    Err(FetchError::Unreachable)
}

struct Running {
    core: Core,
    shared: Shared,
    _dir: tempfile::TempDir,
}

/// A core with the calendar module over 3 links, started.
fn start() -> Running {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("config.toml");
    let links: Vec<String> = (1..=3)
        .map(|i| format!("\"https://example.com/{i}.ics\""))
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
            fetch: slow_unreachable,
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
        _dir: dir,
    }
}

impl Running {
    /// Applies the core events that came in and returns the toasts among them.
    fn toasts(&mut self) -> Vec<String> {
        let rx = self.core.events();
        let mut toasts = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            let effects = match self.core.apply(ev, LocalNow::now()) {
                CoreUpdate::ModuleEffects { effects, .. }
                | CoreUpdate::ViewEffects { effects, .. } => effects,
                _ => continue,
            };
            toasts.extend(effects.into_iter().filter_map(|e| match e {
                Effect::Toast(t) => Some(t.title),
                _ => None,
            }));
        }
        toasts
    }

    /// Serves the core until `done` holds of the refresh state; the toasts meanwhile.
    fn until(
        &mut self,
        done: impl Fn(&tomakast_module_calendar::state::Pass) -> bool,
    ) -> Vec<String> {
        let deadline = Instant::now() + DEADLINE;
        let mut toasts = Vec::new();
        while !done(&lock(&self.shared).pass) {
            assert!(
                Instant::now() < deadline,
                "the refresh thread did not get there"
            );
            toasts.extend(self.toasts());
            std::thread::sleep(Duration::from_millis(1));
        }
        toasts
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

    /// The toasts until the end toast, and for a while after it.
    fn toasts_to_the_end(&mut self) -> Vec<String> {
        let deadline = Instant::now() + DEADLINE;
        let mut toasts = Vec::new();
        while !toasts
            .iter()
            .any(|t: &String| !t.starts_with("Refreshing calendars"))
        {
            assert!(
                Instant::now() < deadline,
                "no end toast; toasts: {toasts:?}, pass {:?}",
                lock(&self.shared).pass
            );
            toasts.extend(self.toasts());
            std::thread::sleep(Duration::from_millis(1));
        }
        std::thread::sleep(SETTLE);
        toasts.extend(self.toasts());
        toasts
    }
}

/// `toasts` with a toast repeated at once shown once: the running pass may renew the plain
/// toast once per link it starts, depending on when "Refresh" came.
fn shown(mut toasts: Vec<String>) -> Vec<String> {
    toasts.dedup();
    toasts
}

const COUNTED: [&str; 5] = [
    "Refreshing calendars",
    "Refreshing calendars (1 of 3)",
    "Refreshing calendars (2 of 3)",
    "Refreshing calendars (3 of 3)",
    "Some calendars did not refresh",
];

#[test]
fn a_refresh_counts_the_links_then_ends() {
    let mut run = start();
    // The pass at start is nobody's request: no toast.
    let background = run.until(|p| p.ended >= 1);
    assert!(background.is_empty(), "{background:?}");

    run.refresh();
    assert_eq!(run.toasts_to_the_end(), COUNTED);
}

#[test]
fn a_refresh_chosen_mid_pass_counts_the_next_pass() {
    let mut run = start();
    // The pass at start is on its first link.
    let background = run.until(|p| p.started == 1 && p.link.0 >= 1);
    assert!(background.is_empty(), "{background:?}");
    assert_eq!(
        lock(&run.shared).pass.ended,
        0,
        "the pass at start ended already"
    );

    run.refresh();
    assert_eq!(shown(run.toasts_to_the_end()), COUNTED);
}
