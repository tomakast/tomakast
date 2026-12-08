//! The calendar module: events from ICS links (and, on macOS, EventKit).
//!
//! Two modules share one [`State`]: `calendar` publishes the commands and keeps the feeds
//! fresh (a refresh thread, a minute tick); `calendar-next` holds only the next-event items,
//! so the daemon can pin them to the top of Suggestions and keep them out of usage.
//!
//! EventKit is reached only through `system`, and only from the installed app bundle.

pub mod agenda;
pub mod fetch;
pub mod ics;
pub mod links_config;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod meeting;
pub mod model;
pub mod next;
pub mod notes;
pub mod refresh;
pub mod state;
pub mod views;
pub mod widgets;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use tomakast_core::{
    Action, Effect, FieldValue, Frame, Icon, Item, ItemId, ItemKind, Module, ModuleContext, Params,
    QueryReading, SearchAnswer, Settings, Toast, ToastKind, View, ViewEvent, ViewId, WidgetContext,
    WidgetDecl, WidgetEvent,
};

pub use fetch::{Cache, FetchError, LinkError, fetch, link_key, normalize_link};
pub use ics::{Feed, parse_feed};
pub use meeting::find_meeting;
pub use model::{Access, CalendarRef, Occurrence, OpenWith, SystemCalendar};
pub use next::next_items;
pub use refresh::Refresher;
pub use state::{LinkStatus, Shared, State};

/// The commands' provider.
pub const PROVIDER: &str = "calendar";
/// The next-event items' provider.
pub const NEXT_PROVIDER: &str = "calendar-next";

/// Wake-up token of the minute tick.
pub const TICK: u64 = 1;
/// Wake-up token of a finished refresh pass.
pub const REFRESHED: u64 = 2;
/// Wake-up token of the calendar access check at start (asked and answered, or known).
pub const ACCESS: u64 = 3;
/// Wake-up token of a refresh pass starting a link (`State::pass`).
pub const PROGRESS: u64 = 4;

/// The wall clock moved this much past an expected tick: the machine slept, refresh now.
const SLEEP_JUMP: Duration = Duration::from_secs(2 * 60);

/// Where the module reads its settings and keeps its cache.
pub struct CalendarConfig {
    pub config_file: PathBuf,
    /// The cache lives in `calendar/` here.
    pub data_dir: PathBuf,
}

/// What tests replace: the clock, the zone, how URLs are opened and how links are fetched.
#[derive(Clone, Copy)]
pub struct Env {
    pub now: fn() -> DateTime<Utc>,
    /// The zone in use: the last one `zone` read.
    pub tz: chrono_tz::Tz,
    /// The system's zone now, read on every wake (the machine may have travelled); `None`
    /// when it cannot be read, and the last one stays.
    pub zone: fn() -> Option<chrono_tz::Tz>,
    pub open: fn(&str) -> anyhow::Result<()>,
    pub fetch: fn(&str) -> Result<String, FetchError>,
}

impl Env {
    /// The system clock and zone (UTC until a zone is first read), the desktop's URL opener,
    /// the network.
    pub fn system() -> Env {
        let tz = system_zone().unwrap_or_else(|| {
            tracing::warn!("calendar: the local time zone is unknown; using UTC");
            chrono_tz::UTC
        });
        Env {
            now: Utc::now,
            tz,
            zone: system_zone,
            open: tomakast_platform::open::open_url,
            fetch: fetch::fetch,
        }
    }
}

/// The system's zone (`iana-time-zone` reads it afresh each time).
fn system_zone() -> Option<chrono_tz::Tz> {
    iana_time_zone::get_timezone().ok()?.parse().ok()
}

/// Both modules, sharing one state; register both, pin and exempt [`NEXT_PROVIDER`].
pub fn modules(config: CalendarConfig) -> (CalendarModule, NextEventModule) {
    modules_with(config, Env::system())
}

/// [`modules`] with `env` given.
pub fn modules_with(config: CalendarConfig, env: Env) -> (CalendarModule, NextEventModule) {
    let shared: Shared = Arc::new(Mutex::new(State::new(env)));
    let cache = Cache::new(&config.data_dir);
    let calendar = CalendarModule {
        config,
        cache,
        shared: shared.clone(),
        config_mtime: None,
        refresher: None,
        tick_stop: None,
        ctx: None,
        schedule_open: false,
        calendars_open: false,
        unsent: Vec::new(),
        tiles: widgets::Memo::default(),
        eventkit: false,
        refreshing: None,
        renewed: None,
        just_added: None,
    };
    (calendar, NextEventModule { shared })
}

/// The `calendar` module: the My Schedule and Calendars commands, the feeds, the tick.
pub struct CalendarModule {
    config: CalendarConfig,
    cache: Cache,
    shared: Shared,
    /// The config file's modification time when `[calendar]` was last read.
    config_mtime: Option<SystemTime>,
    refresher: Option<Refresher>,
    /// Dropped with the module: the tick thread ends.
    tick_stop: Option<mpsc::Sender<()>>,
    /// For a toast sent while an action is still running.
    ctx: Option<ModuleContext>,
    /// My Schedule / Calendars are on screen: the tick updates them in place.
    schedule_open: bool,
    calendars_open: bool,
    unsent: Vec<Effect>,
    /// What the Home tiles drew and were pressed on.
    tiles: widgets::Memo,
    /// The system's calendars are read: macOS, in the app bundle, once started.
    eventkit: bool,
    /// "Refresh" was chosen when `Pass::started` was this: the first pass started after it
    /// counts its links in the progress toast and ends it.
    refreshing: Option<u64>,
    /// The pass and link the progress toast was last renewed for: wake-ups that piled up
    /// renew it once.
    renewed: Option<(u64, usize)>,
    /// The link the add-link form saved, until a new form opens: a second submit of it,
    /// queued while the first was checked, is ignored.
    just_added: Option<String>,
}

impl CalendarModule {
    /// The state both modules share.
    pub fn shared(&self) -> Shared {
        self.shared.clone()
    }

    /// Reads `[calendar]` and every link's cached feed; starts no thread.
    pub fn load(&mut self) {
        self.reload();
    }

    fn config_mtime(&self) -> Option<SystemTime> {
        std::fs::metadata(&self.config.config_file)
            .and_then(|m| m.modified())
            .ok()
    }

    /// Reads `[calendar]` again; links new to the module get their cached feed. Returns
    /// whether a link was added. On an unreadable file the last settings stay.
    fn reload(&mut self) -> bool {
        self.config_mtime = self.config_mtime();
        let settings = match Settings::load(&self.config.config_file) {
            Ok(settings) => settings.calendar,
            Err(_) => {
                // The error may quote the file, links included: not logged.
                tracing::warn!(
                    "calendar: the config file does not load; keeping the last settings"
                );
                return false;
            }
        };
        let (added, env) = {
            let mut state = state::lock(&self.shared);
            (state.apply_settings(settings), state.env)
        };
        let feeds: Vec<_> = added
            .iter()
            .filter_map(|link| {
                let feed = state::read_cached(&self.cache, link, &env)?;
                Some((link, feed, self.cache.modified(link)))
            })
            .collect();
        let mut state = state::lock(&self.shared);
        for (link, feed, stored) in feeds {
            state.store_feed(link, feed);
            // Offline, the row still says when the copy it shows was fetched.
            if let Some(status) = state.status_mut(link) {
                status.updated = stored.map(DateTime::<Utc>::from);
            }
        }
        !added.is_empty()
    }

    /// Reads the system's calendar access, calendars and events again (EventKit, when in use).
    fn read_system(&self) {
        if !self.eventkit {
            return;
        }
        let (window, hidden, tz) = {
            let state = state::lock(&self.shared);
            let hidden: BTreeSet<String> = state.settings.hidden.iter().cloned().collect();
            (state::window(&state.env), hidden, state.env.tz)
        };
        let (access, calendars, events) = system::read(window, &hidden, tz);
        let mut state = state::lock(&self.shared);
        state.access = access;
        state.system_calendars = calendars;
        state.system = events;
    }
}

/// The system's calendars: EventKit on macOS, in the app bundle only (outside one the prompt
/// would be credited to the terminal). Elsewhere nothing.
#[cfg(target_os = "macos")]
mod system {
    use std::collections::BTreeSet;
    use std::ops::Range;
    use std::time::Duration;

    use chrono::{DateTime, Utc};
    use tomakast_core::ModuleContext;

    use crate::macos;
    use crate::model::{Access, Occurrence, SystemCalendar};

    /// How long the access thread waits for the prompt's answer; a later answer shows on the
    /// next tick.
    const ASK_TIMEOUT: Duration = Duration::from_secs(60);

    pub fn available() -> bool {
        macos::in_app_bundle()
    }

    /// On a thread of its own (the request runs its run loop): asks for access when it was
    /// never asked, then wakes the module with [`crate::ACCESS`] for the first read.
    pub fn ask(ctx: ModuleContext) {
        let spawned = std::thread::Builder::new()
            .name("calendar-access".into())
            .spawn(move || {
                if macos::access() == Access::NotDetermined {
                    let access = macos::request_access(ASK_TIMEOUT);
                    tracing::info!(?access, "calendar: asked for calendar access");
                }
                ctx.wake(crate::ACCESS);
            });
        if let Err(err) = spawned {
            tracing::error!(%err, "calendar: could not start the access thread");
        }
    }

    pub fn read(
        window: Range<DateTime<Utc>>,
        hidden: &BTreeSet<String>,
        tz: chrono_tz::Tz,
    ) -> (Access, Vec<SystemCalendar>, Vec<Occurrence>) {
        macos::read(window, hidden, tz)
    }

    pub fn sync() {
        macos::sync();
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    use std::collections::BTreeSet;
    use std::ops::Range;

    use chrono::{DateTime, Utc};
    use tomakast_core::ModuleContext;

    use crate::model::{Access, Occurrence, SystemCalendar};

    pub fn available() -> bool {
        false
    }

    pub fn ask(_ctx: ModuleContext) {}

    pub fn read(
        _window: Range<DateTime<Utc>>,
        _hidden: &BTreeSet<String>,
        _tz: chrono_tz::Tz,
    ) -> (Access, Vec<SystemCalendar>, Vec<Occurrence>) {
        (Access::NotDetermined, Vec::new(), Vec::new())
    }

    pub fn sync() {}
}

/// A config write's outcome, with the toast to show after it.
type Written = anyhow::Result<Option<Effect>>;

fn toast(kind: ToastKind, title: &str) -> Effect {
    Effect::Toast(Toast {
        kind,
        title: title.into(),
        message: None,
    })
}

fn redraw() -> [Effect; 2] {
    [
        Effect::RedrawWidget("next".into()),
        Effect::RedrawWidget("today".into()),
    ]
}

impl CalendarModule {
    fn push_schedule(&mut self) -> Effect {
        self.schedule_open = true;
        Effect::PushView(View::List(views::schedule_view(&state::lock(&self.shared))))
    }

    fn push_calendars(&mut self) -> Effect {
        self.calendars_open = true;
        Effect::PushView(View::List(views::calendars_view(&state::lock(
            &self.shared,
        ))))
    }

    /// The update for view `id`, if it is on screen.
    fn open_view(&self, id: &str) -> Option<Effect> {
        let state = state::lock(&self.shared);
        let view = match id {
            views::SCHEDULE_VIEW if self.schedule_open => views::schedule_view(&state),
            views::CALENDARS_VIEW if self.calendars_open => views::calendars_view(&state),
            _ => return None,
        };
        Some(Effect::UpdateView(View::List(view)))
    }

    /// The open views, rebuilt.
    fn open_views(&self) -> Vec<Effect> {
        [views::SCHEDULE_VIEW, views::CALENDARS_VIEW]
            .into_iter()
            .filter_map(|id| self.open_view(id))
            .collect()
    }

    /// Sends `effects` on their own, not as a reply: an unsolicited `UpdateView` finds its
    /// view by id, while a reply's reaches only the view that sent the event. Without a
    /// context (tests) they are kept in `unsent`.
    fn send(&mut self, effects: Vec<Effect>) {
        let effects = self.keep_progress(effects);
        match &self.ctx {
            Some(ctx) => ctx.emit(effects),
            None => self.unsent.extend(effects),
        }
    }

    /// What [`send`](Self::send) kept for want of a context.
    pub fn take_unsent(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.unsent)
    }

    /// While "Refresh" runs, the progress toast follows any other toast of the module's in
    /// `effects`, a copy's "Copied to clipboard" included: that toast ends the module's
    /// progress toast in the launcher (it is the same source), so the progress goes under it
    /// again and shows when it expires. Every way out of the module passes here: `send` and
    /// the replies of the [`Module`] methods.
    fn keep_progress(&self, mut effects: Vec<Effect>) -> Vec<Effect> {
        let other = effects.iter().any(|e| match e {
            Effect::Toast(t) => t.kind != ToastKind::Progress,
            Effect::CopyText(_) => true,
            _ => false,
        });
        if other {
            effects.extend(self.progress_toast());
        }
        effects
    }

    /// The links are fetched again; the system's events are read now, and show with the
    /// refresh pass's view update. The progress toast stays until the first pass that starts
    /// after this ends: one already running may not fetch a link added since.
    fn refresh(&mut self) -> Vec<Effect> {
        if self.eventkit {
            // The system's accounts sync with their servers too; what they bring comes on the
            // minute poll.
            system::sync();
        }
        self.read_system();
        // Taken before the poke: the pass it starts may start at once.
        let started = state::lock(&self.shared).pass.started;
        if self.refresher.as_ref().is_some_and(|r| !r.poke()) {
            // The refresh thread could not start: no pass would end a progress toast.
            return vec![toast(ToastKind::Error, "Could not refresh the calendars")];
        }
        self.refreshing = Some(started);
        self.renewed = None;
        vec![toast(ToastKind::Progress, "Refreshing calendars")]
    }

    /// The progress toast renewed (its 60 s with it) as a pass starts a link, so a long pass
    /// keeps it. None for a background pass or for wake-ups that piled up.
    fn renew_progress(&mut self) -> Option<Effect> {
        self.refreshing?;
        let pass = state::lock(&self.shared).pass;
        let key = (pass.started, pass.link.0);
        if self.renewed == Some(key) {
            return None;
        }
        self.renewed = Some(key);
        self.progress_toast()
    }

    /// The progress toast of a running "Refresh": with the counts once the pass that answers
    /// it runs, plain while an older one does.
    fn progress_toast(&self) -> Option<Effect> {
        let after = self.refreshing?;
        let pass = state::lock(&self.shared).pass;
        Some(match pass.link {
            (n, total) if pass.started > after && n > 0 => toast(
                ToastKind::Progress,
                &format!("Refreshing calendars ({n} of {total})"),
            ),
            _ => toast(ToastKind::Progress, "Refreshing calendars"),
        })
    }

    /// A view's event; [`Module::on_view_event`] keeps the progress toast after its toasts.
    fn view_event(&mut self, view: &ViewId, event: ViewEvent) -> Vec<Effect> {
        match (view.0.as_str(), event) {
            (views::SCHEDULE_VIEW, ViewEvent::Closed) => {
                self.schedule_open = false;
                Vec::new()
            }
            (views::CALENDARS_VIEW, ViewEvent::Closed) => {
                self.calendars_open = false;
                Vec::new()
            }
            (views::SCHEDULE_VIEW, ViewEvent::ActionChosen { row_id, action_id }) => {
                self.schedule_action(&row_id, &action_id)
            }
            (views::CALENDARS_VIEW, ViewEvent::ActionChosen { row_id, action_id }) => {
                self.calendars_action(&row_id, &action_id)
            }
            (views::ADD_LINK_VIEW, ViewEvent::FormSubmitted { values }) => {
                let text = values.into_iter().find_map(|(id, value)| match value {
                    FieldValue::Text(text) if id == views::LINK_FIELD => Some(text),
                    _ => None,
                });
                self.submit_link(&text.unwrap_or_default())
            }
            _ => Vec::new(),
        }
    }

    /// The toast that replaces "Refreshing calendars" once the pass that answers it ended.
    fn refreshed(&mut self) -> Option<Effect> {
        let after = self.refreshing?;
        let (ended, failed) = {
            let state = state::lock(&self.shared);
            let failed = state.links.iter().any(|s| s.error.is_some());
            (state.pass.ended, failed)
        };
        if ended <= after {
            // A pass that started before "Refresh" ended; the one after it answers.
            return None;
        }
        self.refreshing = None;
        Some(if failed {
            toast(ToastKind::Error, "Some calendars did not refresh")
        } else {
            toast(ToastKind::Success, "Calendars refreshed")
        })
    }

    fn schedule_action(&mut self, row_id: &str, action_id: &str) -> Vec<Effect> {
        if action_id == "refresh" {
            return self.refresh();
        }
        if row_id == views::CONNECT_ROW {
            return vec![self.push_calendars()];
        }
        if row_id == views::ALLOW_ROW {
            let open = state::lock(&self.shared).env.open;
            return match open(views::PRIVACY_CALENDARS) {
                Ok(()) => vec![Effect::CloseWindow],
                Err(err) => vec![Effect::Toast(Toast {
                    kind: ToastKind::Error,
                    title: "Cannot open System Settings".into(),
                    message: Some(format!("{err:#}")),
                })],
            };
        }
        let found = {
            let state = state::lock(&self.shared);
            views::schedule_occurrence_id(row_id).and_then(|id| {
                let found = state.occurrences().into_iter().find(|o| o.id == id);
                found.map(|o| (o, state.env))
            })
        };
        let Some((occurrence, env)) = found else {
            let mut effects = self
                .open_view(views::SCHEDULE_VIEW)
                .into_iter()
                .collect::<Vec<_>>();
            effects.push(toast(ToastKind::Error, "This event is gone"));
            return effects;
        };
        next::run_event_action(&occurrence, action_id, &env).unwrap_or_else(|err| {
            vec![Effect::Toast(Toast {
                kind: ToastKind::Error,
                title: "Cannot do that".into(),
                message: Some(format!("{err:#}")),
            })]
        })
    }

    fn calendars_action(&mut self, row_id: &str, action_id: &str) -> Vec<Effect> {
        match action_id {
            "add" => {
                self.just_added = None;
                return vec![Effect::PushView(View::Form(views::add_link_view(None)))];
            }
            "refresh" => return self.refresh(),
            _ => {}
        }
        let done = if let Some(id) = row_id.strip_prefix(views::SYSTEM_ROW) {
            match action_id {
                "hide" | "show" => {
                    links_config::set_hidden(&self.config.config_file, id, action_id == "hide")
                        .map(|()| None)
                }
                other => {
                    tracing::warn!(action = other, "calendar: unknown Calendars action");
                    return Vec::new();
                }
            }
        } else {
            match self.link_action(row_id, action_id) {
                Ok(done) => done,
                Err(reply) => return reply,
            }
        };
        match done {
            Ok(toast) => {
                self.reload();
                // A calendar shown again has no events in memory yet.
                self.read_system();
                next::publish(&mut state::lock(&self.shared));
                // A reply's UpdateView reaches only the view that sent the event.
                let mut effects: Vec<Effect> =
                    self.open_view(views::CALENDARS_VIEW).into_iter().collect();
                let others: Vec<Effect> =
                    self.open_view(views::SCHEDULE_VIEW).into_iter().collect();
                self.send(others);
                effects.extend(toast);
                effects.extend(redraw());
                effects
            }
            Err(_) => {
                // The error may quote the file, links included: not shown, not logged.
                tracing::warn!("calendar: could not write the config file");
                vec![toast(ToastKind::Error, "Cannot change the calendars")]
            }
        }
    }

    /// Hide, Show or Remove on a link's row: the config write's outcome with the toast to
    /// show, or (`Err`) the whole reply when nothing is written.
    fn link_action(&mut self, row_id: &str, action_id: &str) -> Result<Written, Vec<Effect>> {
        let status = state::lock(&self.shared)
            .links
            .iter()
            .find(|s| link_key(&s.link) == row_id)
            .cloned();
        let Some(status) = status else {
            let mut effects = self
                .open_view(views::CALENDARS_VIEW)
                .into_iter()
                .collect::<Vec<_>>();
            effects.push(toast(ToastKind::Error, "This calendar is gone"));
            return Err(effects);
        };
        let file = &self.config.config_file;
        Ok(match action_id {
            "hide" => links_config::set_hidden(file, row_id, true).map(|()| None),
            "show" => links_config::set_hidden(file, row_id, false).map(|()| None),
            "remove" => links_config::remove_link(file, &status.link).map(|()| {
                self.cache.remove(&status.link);
                let name = status
                    .name
                    .clone()
                    .unwrap_or_else(|| state::link_host(&status.link));
                Some(toast(ToastKind::Success, &format!("Removed {name}")))
            }),
            other => {
                tracing::warn!(action = other, "calendar: unknown Calendars action");
                return Err(Vec::new());
            }
        })
    }

    /// The add-link form's submit: checks the link, fetches it and saves it once it parses as
    /// a calendar; otherwise the form stays with the reason under the field.
    ///
    /// The result toast goes out on its own, as the progress toast does: a reply reaches only
    /// the form, which may have been closed meanwhile, and "Checking the link…" would stay.
    fn submit_link(&mut self, text: &str) -> Vec<Effect> {
        match self.save_link(text) {
            Ok(None) => Vec::new(),
            Ok(Some(name)) => {
                self.send(vec![toast(ToastKind::Success, &format!("Added {name}"))]);
                let mut effects = vec![Effect::PopView];
                effects.extend(redraw());
                effects
            }
            Err(message) => {
                self.send(vec![toast(ToastKind::Error, &message)]);
                vec![Effect::UpdateView(View::Form(views::add_link_view(Some(
                    message,
                ))))]
            }
        }
    }

    /// [`submit_link`](Self::submit_link)'s work: the added calendar's name, `None` for a
    /// repeat of the link just added, or why it was not added.
    fn save_link(&mut self, text: &str) -> Result<Option<String>, String> {
        let fail = |message: &str| Err(message.to_owned());
        let link = match normalize_link(text) {
            Ok(link) => link,
            Err(LinkError::NotHttps) => return fail("Only https calendar links are supported"),
            Err(LinkError::NotALink) => return fail("This is not a calendar link"),
        };
        if self.just_added.as_ref() == Some(&link) {
            // Enter pressed again while the first submit ran; that one popped the form.
            return Ok(None);
        }
        let (env, listed) = {
            let state = state::lock(&self.shared);
            (state.env, state.settings.links.contains(&link))
        };
        if listed {
            return fail("This calendar is already added");
        }
        // The fetch below blocks this worker (the 30 s timeout bounds it), so the progress
        // toast goes out first, through the context.
        if let Some(ctx) = &self.ctx {
            ctx.emit(vec![toast(
                ToastKind::Progress,
                "Checking the link\u{2026}",
            )]);
        }
        let body = match (env.fetch)(&link) {
            Ok(body) => body,
            Err(err) => return fail(&err.to_string()),
        };
        let Ok(feed) = state::read_feed(&body, &link, &env) else {
            return fail(&FetchError::NotACalendar.to_string());
        };
        if let Err(err) = self.cache.store(&link, &body) {
            tracing::warn!(calendar = %feed.name, %err, "calendar: could not cache the feed");
        }
        if links_config::add_link(&self.config.config_file, &link).is_err() {
            // The error may quote the file, links included: not shown, not logged.
            tracing::warn!("calendar: could not write the config file");
            return fail("Could not save the link to the config file");
        }
        self.reload();
        self.just_added = Some(link.clone());
        let name = feed.name.clone();
        {
            let mut state = state::lock(&self.shared);
            state.store_feed(&link, feed);
            if let Some(status) = state.status_mut(&link) {
                status.updated = Some((env.now)());
                status.error = None;
            }
            next::publish(&mut state);
        }
        if let Some(refresher) = &self.refresher {
            refresher.poke();
        }
        // The lists under the form are not the sender: their updates go out on their own.
        let updates = self.open_views();
        self.send(updates);
        Ok(Some(name))
    }
}

fn command(local: &str, title: &str, keywords: &[&str]) -> Item {
    Item {
        id: ItemId::new(PROVIDER, local),
        title: title.into(),
        subtitle: None,
        keywords: keywords.iter().map(|&k| k.to_owned()).collect(),
        icon: Some(Icon::Named("calendar".into())),
        kind: ItemKind::Command,
        actions: vec![Action {
            id: "open".into(),
            title: "Open".into(),
            shortcut: None,
        }],
        source: None,
    }
}

fn command_items() -> Vec<Item> {
    vec![
        command(
            "schedule",
            "My Schedule",
            &[
                "schedule for today",
                "today",
                "agenda",
                "calendar",
                "events",
            ],
        ),
        command(
            "calendars",
            "Calendars",
            &["manage calendars", "add calendar", "calendar links"],
        ),
        command(
            "refresh",
            "Refresh Calendars",
            &["reload calendars", "sync calendars", "update calendars"],
        ),
    ]
}

/// Time to the next minute boundary of the wall clock, a little past it, at least a second.
fn until_next_minute(now: SystemTime) -> Duration {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let into = Duration::from_nanos((since.as_nanos() % 60_000_000_000) as u64);
    (Duration::from_secs(60) - into + Duration::from_millis(50)).max(Duration::from_secs(1))
}

/// The longest the tick thread waits at once. A wait does not count time asleep, the wall
/// clock does: after a wake the tick (and its publish) comes at the end of this slice.
// ponytail: up to 5 s late after a wake; a system wake notification (NSWorkspace on macOS,
// logind on Linux) would make it exact.
const TICK_SLICE: Duration = Duration::from_secs(5);

/// How long to wait before looking at the wall clock again, `None` once it reached `due` (a
/// minute boundary at most a minute ahead), or went back past it (the clock was set back).
fn tick_wait(now: SystemTime, due: SystemTime) -> Option<Duration> {
    let left = due
        .duration_since(now)
        .ok()
        .filter(|left| !left.is_zero())?;
    (left <= Duration::from_secs(61)).then(|| left.min(TICK_SLICE))
}

/// Starts the `calendar-tick` thread: wakes the module with [`TICK`] at every minute boundary,
/// and pokes the refresher when the wall clock jumped (the machine slept). It ends when the
/// returned sender is dropped.
fn start_tick(ctx: ModuleContext, refresher: Refresher) -> mpsc::Sender<()> {
    let (stop, rx) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("calendar-tick".into())
        .spawn(move || {
            loop {
                let now = SystemTime::now();
                let expected = now + until_next_minute(now);
                while let Some(wait) = tick_wait(SystemTime::now(), expected) {
                    match rx.recv_timeout(wait) {
                        Err(RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
                    }
                }
                if SystemTime::now()
                    .duration_since(expected)
                    .is_ok_and(|late| late > SLEEP_JUMP)
                {
                    refresher.poke();
                }
                ctx.wake(TICK);
            }
        });
    if let Err(err) = spawned {
        tracing::error!(%err, "calendar: could not start the tick thread");
    }
    stop
}

impl Module for CalendarModule {
    fn id(&self) -> &str {
        PROVIDER
    }

    fn start(&mut self, ctx: ModuleContext) {
        self.load();
        ctx.replace_items(command_items());
        next::publish(&mut state::lock(&self.shared));
        let (wake, on_link) = (ctx.clone(), ctx.clone());
        let refresher = Refresher::start(
            self.shared.clone(),
            Cache::new(&self.config.data_dir),
            move || on_link.wake(PROGRESS),
            move || wake.wake(REFRESHED),
        );
        self.ctx = Some(ctx.clone());
        if system::available() {
            self.eventkit = true;
            system::ask(ctx.clone());
        }
        self.tick_stop = Some(start_tick(ctx, refresher.clone()));
        self.refresher = Some(refresher);
    }

    fn run_action(&mut self, item: &Item, action_id: &str) -> anyhow::Result<Vec<Effect>> {
        let effects = match (item.id.as_str(), action_id) {
            ("calendar/schedule", "open") => vec![self.push_schedule()],
            ("calendar/calendars", "open") => vec![self.push_calendars()],
            ("calendar/refresh", "open") => self.refresh(),
            _ => anyhow::bail!("calendar: {} has no action {action_id:?}", item.id.as_str()),
        };
        Ok(self.keep_progress(effects))
    }

    fn is_dynamic_source(&self) -> bool {
        true
    }

    /// Only the widget tiles; the commands are indexed items.
    fn search_with(
        &mut self,
        query: &str,
        readings: &[QueryReading],
    ) -> anyhow::Result<SearchAnswer> {
        Ok(SearchAnswer {
            widgets: widgets::answers(query, readings, &state::lock(&self.shared)),
            ..SearchAnswer::from(Vec::new())
        })
    }

    fn widgets(&self) -> Vec<WidgetDecl> {
        widgets::decls()
    }

    fn render_widget(&mut self, widget: &str, ctx: &WidgetContext) -> anyhow::Result<Frame> {
        widgets::render(widget, ctx, &state::lock(&self.shared), &mut self.tiles)
    }

    fn on_widget_event(
        &mut self,
        widget: &str,
        _params: &Params,
        event: WidgetEvent,
    ) -> anyhow::Result<Vec<Effect>> {
        let effects = if let WidgetEvent::Action { action, .. } = &event
            && widget == "today"
            && action == widgets::SCHEDULE_ACTION
        {
            vec![self.push_schedule()]
        } else {
            widgets::on_event(widget, &event, &state::lock(&self.shared), &mut self.tiles)?
        };
        Ok(self.keep_progress(effects))
    }

    fn on_view_event(&mut self, view: &ViewId, event: ViewEvent) -> anyhow::Result<Vec<Effect>> {
        let effects = self.view_event(view, event);
        Ok(self.keep_progress(effects))
    }

    /// The minute tick, a finished refresh and the access check: the system's zone is taken
    /// and feeds read for another day or zone are read again from the cache, `[calendar]` is
    /// read again when the config file changed, the system's events on the tick and the
    /// access check, the next-event items are published, the widgets redrawn.
    // ponytail: the config file is polled each minute (the core has no settings-changed
    // hook for built-in modules); the module's own writes apply at once, other edits within
    // a minute. A `notify` watcher would make them immediate.
    // ponytail: the minute tick stands in for `EKEventStoreChangedNotification`; an edit in
    // Calendar.app shows within a minute.
    fn on_wake(&mut self, token: u64) -> anyhow::Result<Vec<Effect>> {
        if token == PROGRESS {
            return Ok(self.renew_progress().into_iter().collect());
        }
        if token != TICK && token != REFRESHED && token != ACCESS {
            return Ok(Vec::new());
        }
        // ponytail: the zone is taken on wakes only, so a render or an action's publish may use
        // one up to a minute old (rendering is no place for a cache re-parse: its deadline is
        // CPU time).
        let zone_changed = state::follow_zone_and_day(&self.shared, &self.cache);
        if self.config_mtime() != self.config_mtime
            && self.reload()
            && let Some(refresher) = &self.refresher
        {
            refresher.poke();
        }
        // A new zone moves the system's all-day events too, whatever the wake.
        if token != REFRESHED || zone_changed {
            self.read_system();
        }
        next::publish(&mut state::lock(&self.shared));
        let mut effects = self.open_views();
        effects.extend(redraw());
        if token == REFRESHED {
            effects.extend(self.refreshed());
        }
        Ok(self.keep_progress(effects))
    }
}

/// The `calendar-next` module: the next-event items, from the shared state.
pub struct NextEventModule {
    shared: Shared,
}

impl Module for NextEventModule {
    fn id(&self) -> &str {
        NEXT_PROVIDER
    }

    /// Keeps the context for the calendar module's publications and publishes once now:
    /// the two modules start in either order.
    fn start(&mut self, ctx: ModuleContext) {
        let mut state = state::lock(&self.shared);
        state.next_ctx = Some(ctx);
        next::publish(&mut state);
    }

    fn run_action(&mut self, item: &Item, action_id: &str) -> anyhow::Result<Vec<Effect>> {
        let (occurrence, env) = {
            let state = state::lock(&self.shared);
            (next::published(&state, &item.id), state.env)
        };
        let Some(occurrence) = occurrence else {
            anyhow::bail!("calendar: {} is no longer a next event", item.id.as_str());
        };
        next::run_event_action(&occurrence, action_id, &env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_waits_for_the_next_minute() {
        let at = |secs: u64, millis: u64| {
            UNIX_EPOCH + Duration::from_secs(60 * 1000 + secs) + Duration::from_millis(millis)
        };
        assert_eq!(until_next_minute(at(0, 0)), Duration::from_millis(60_050));
        assert_eq!(until_next_minute(at(20, 0)), Duration::from_millis(40_050));
        // Never a busy loop right before the boundary.
        assert_eq!(until_next_minute(at(59, 990)), Duration::from_secs(1));
    }

    #[test]
    fn tick_waits_in_slices_until_the_wall_clock_is_due() {
        let due = UNIX_EPOCH + Duration::from_secs(60 * 1000);
        // Far from the minute: a short slice, so a wake from sleep is seen at its end.
        assert_eq!(
            tick_wait(due - Duration::from_secs(40), due),
            Some(TICK_SLICE)
        );
        assert_eq!(
            tick_wait(due - Duration::from_secs(2), due),
            Some(Duration::from_secs(2))
        );
        // The wall clock is at or past the minute (asleep in between counts): tick now.
        assert_eq!(tick_wait(due, due), None);
        assert_eq!(tick_wait(due + Duration::from_secs(3600), due), None);
        // The clock was set back an hour: tick now rather than wait the hour out.
        assert_eq!(tick_wait(due - Duration::from_secs(3600), due), None);
    }
}
