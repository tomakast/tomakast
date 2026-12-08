//! Calendar: when the next event shows in the launcher's suggestions.

use gpui_kit::WeakEntity;

use super::appearance::choice_row;
use super::{note, with_unrecognized};
use crate::settings::SettingsPage;
use crate::settings::layout::{Group, Page, PageIcon, Section};
use crate::settings::window::{NEXT_EVENT, SettingsWindow};
use crate::theme::Palette;

pub(super) fn page(
    view: &SettingsWindow,
    this: &WeakEntity<SettingsWindow>,
    palette: &Palette,
) -> Page {
    let page = Page::new(
        SettingsPage::Calendar,
        Section::Launcher,
        "Calendar",
        PageIcon::Named("calendar"),
    )
    .group(
        Group::new()
            .row(choice_row(view, this, NEXT_EVENT))
            .row(note(
                "calendar-note",
                "Add calendars with the Calendars command in the launcher.".into(),
                palette,
            )),
    );
    with_unrecognized(page, view, this, |path| path[0] == "calendar")
}
