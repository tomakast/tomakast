//! The next-event items of the root list (`calendar-next/1..3`) and the actions on an event.

use tomakast_core::{Action, Effect, Icon, Item, ItemId, ItemKind, Toast, ToastKind, View};

use crate::agenda::{next_events, relative, time_range};
use crate::model::{Occurrence, OpenWith};
use crate::state::State;
use crate::views::{details_text, event_view};
use crate::{Env, NEXT_PROVIDER};

/// The events to show as next, slot 1 first.
fn next_occurrences(state: &State) -> Vec<Occurrence> {
    let all = state.occurrences();
    next_events(&all, (state.env.now)(), state.settings.next_event)
        .into_iter()
        .cloned()
        .collect()
}

/// The next-event items: ids `calendar-next/1..3`, by start.
pub fn next_items(state: &State) -> Vec<Item> {
    items_for(&next_occurrences(state), &state.env)
}

fn items_for(next: &[Occurrence], env: &Env) -> Vec<Item> {
    let now = (env.now)();
    next.iter()
        .enumerate()
        .map(|(i, o)| Item {
            id: ItemId::new(NEXT_PROVIDER, &(i + 1).to_string()),
            title: o.title.clone(),
            subtitle: Some(format!(
                "{} \u{b7} {}",
                relative(o.start, now),
                time_range(o, env.tz)
            )),
            keywords: Vec::new(),
            icon: Some(calendar_icon(o)),
            kind: ItemKind::Command,
            actions: event_actions(o),
            source: Some(o.calendar.name.clone()),
        })
        .collect()
}

/// The calendar's colour, else the calendar icon.
pub fn calendar_icon(o: &Occurrence) -> Icon {
    color_icon(o.calendar.color.clone())
}

/// `color` (`#rrggbb`) if it is one, else the calendar icon.
pub fn color_icon(color: Option<String>) -> Icon {
    color
        .map(Icon::Color)
        .filter(Icon::is_valid)
        .unwrap_or_else(|| Icon::Named("calendar".into()))
}

fn action(id: &str, title: &str) -> Action {
    Action {
        id: id.into(),
        title: title.into(),
        shortcut: None,
    }
}

/// Join Meeting (with a meeting link) or Open Event first, then the copies.
pub fn event_actions(o: &Occurrence) -> Vec<Action> {
    let mut actions = Vec::new();
    if o.meeting.is_some() {
        actions.push(action("join", "Join Meeting"));
    }
    actions.push(action("open", "Open Event"));
    if o.meeting.is_some() {
        actions.push(action("copy-link", "Copy Meeting Link"));
    }
    actions.push(action("copy-details", "Copy Event Details"));
    actions
}

fn copied(text: String, title: &str) -> Vec<Effect> {
    vec![
        Effect::CopyText(text),
        Effect::Toast(Toast {
            kind: ToastKind::Success,
            title: title.into(),
            message: None,
        }),
    ]
}

/// Runs one of [`event_actions`] on `o`.
pub fn run_event_action(o: &Occurrence, action_id: &str, env: &Env) -> anyhow::Result<Vec<Effect>> {
    match action_id {
        "join" => {
            let Some(meeting) = &o.meeting else {
                anyhow::bail!("this event has no meeting link");
            };
            (env.open)(meeting)?;
            Ok(vec![Effect::CloseWindow])
        }
        "open" => match &o.open {
            OpenWith::Url(url) => {
                (env.open)(url)?;
                Ok(vec![Effect::CloseWindow])
            }
            OpenWith::Detail => Ok(vec![Effect::PushView(View::Detail(event_view(o, env.tz)))]),
        },
        "copy-link" => {
            let Some(meeting) = &o.meeting else {
                anyhow::bail!("this event has no meeting link");
            };
            Ok(copied(meeting.clone(), "Meeting link copied"))
        }
        "copy-details" => Ok(copied(details_text(o, env.tz), "Event details copied")),
        other => anyhow::bail!("calendar: unknown action {other:?}"),
    }
}

/// Recomputes the next events, keeps them for the actions, and publishes their items through
/// the `calendar-next` module (once it started). Sent under the lock, so publications keep
/// their order.
pub fn publish(state: &mut State) {
    let next = next_occurrences(state);
    let items = items_for(&next, &state.env);
    state.next = next;
    if let Some(ctx) = &state.next_ctx {
        ctx.replace_items(items);
    }
}

/// The event behind a published next-event item.
pub fn published(state: &State, item: &ItemId) -> Option<Occurrence> {
    let slot: usize = item
        .as_str()
        .strip_prefix(NEXT_PROVIDER)?
        .strip_prefix('/')?
        .parse()
        .ok()?;
    state.next.get(slot.checked_sub(1)?).cloned()
}
