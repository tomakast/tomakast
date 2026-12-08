//! My Schedule, Calendars, the add-link form and the event detail, over a temp config file
//! and cache, with the clock fixed and fetches faked (no network, no thread).

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Europe::Berlin;
use tomakast_core::{
    Accessory, DetailField, Effect, FieldKind, FieldValue, Icon, Item, ItemId, ItemKind, ListView,
    Module, Settings, ToastKind, View, ViewEvent, ViewId,
};
use tomakast_module_calendar::views::{
    add_link_view, calendars_view, detail_fields, detail_markdown, details_text, event_view,
    schedule_view,
};
use tomakast_module_calendar::{
    Access, Cache, CalendarConfig, CalendarModule, CalendarRef, Env, FetchError, LinkStatus,
    Occurrence, OpenWith, State, SystemCalendar, find_meeting, link_key, modules_with,
};

const LINK: &str = "https://calendar.example.com/private-secret/basic.ics";
const NEW_LINK: &str = "https://example.com/cal.ics";

const ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\nX-WR-CALNAME:Work\r\n\
BEGIN:VEVENT\r\nUID:a@x\r\nDTSTAMP:20261201T000000Z\r\nDTSTART:20261208T090000Z\r\n\
DTEND:20261208T093000Z\r\nSUMMARY:Planning\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// Monday 2026-12-07, 09:40 in Berlin.
fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 7, 8, 40, 0).unwrap()
}

fn no_open(_: &str) -> anyhow::Result<()> {
    Ok(())
}

fn fake_fetch(link: &str) -> Result<String, FetchError> {
    if link == NEW_LINK {
        Ok(ICS.to_owned())
    } else if link.contains("html") {
        Ok("<html></html>".to_owned())
    } else {
        Err(FetchError::NotACalendar)
    }
}

fn env() -> Env {
    Env {
        now,
        tz: Berlin,
        zone: || Some(Berlin),
        open: no_open,
        fetch: fake_fetch,
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    config_file: std::path::PathBuf,
    data_dir: std::path::PathBuf,
    cal: CalendarModule,
}

fn setup(config: &str) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("config.toml");
    std::fs::write(&config_file, config).unwrap();
    let data_dir = dir.path().join("data");
    let (mut cal, _next) = modules_with(
        CalendarConfig {
            config_file: config_file.clone(),
            data_dir: data_dir.clone(),
        },
        env(),
    );
    cal.load();
    Setup {
        _dir: dir,
        config_file,
        data_dir,
        cal,
    }
}

fn occ(id: &str, title: &str, start: DateTime<Utc>, minutes: i64) -> Occurrence {
    Occurrence {
        id: format!("{}:{id}:0", link_key(LINK)),
        uid: id.into(),
        calendar: CalendarRef {
            key: link_key(LINK),
            name: "Work".into(),
            color: Some("#3366ff".into()),
        },
        title: title.into(),
        start,
        end: start + chrono::Duration::minutes(minutes),
        all_day: false,
        location: Some("Room 4".into()),
        notes: Some("Bring the *slides*\nand <b>coffee</b>".into()),
        meeting: Some("https://meet.google.com/abc-defg-hij".into()),
        cancelled: false,
        declined: false,
        open: OpenWith::Detail,
    }
}

fn events() -> Vec<Occurrence> {
    let utc = |d, h, m| Utc.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap();
    vec![
        occ("standup", "Standup", utc(7, 8, 30), 30),
        occ("later", "Review", utc(7, 14, 0), 60),
        occ("tom", "Planning", utc(8, 9, 0), 30),
        occ("wed", "Retro", utc(9, 9, 0), 30),
    ]
}

fn with_state<T>(cal: &CalendarModule, f: impl FnOnce(&mut State) -> T) -> T {
    let shared = cal.shared();
    let mut state = shared.lock().unwrap();
    f(&mut state)
}

fn inject(cal: &CalendarModule) {
    with_state(cal, |s| {
        s.settings.links = vec![LINK.to_string()];
        s.links = vec![LinkStatus::new(LINK)];
        s.links[0].name = Some("Work".into());
        s.feeds.insert(link_key(LINK), events());
    });
}

fn item(local: &str) -> Item {
    Item {
        id: ItemId::new("calendar", local),
        title: local.into(),
        subtitle: None,
        keywords: Vec::new(),
        icon: None,
        kind: ItemKind::Command,
        actions: Vec::new(),
        source: None,
    }
}

fn chosen(cal: &mut CalendarModule, view: &str, row: &str, action: &str) -> Vec<Effect> {
    cal.on_view_event(
        &ViewId(view.into()),
        ViewEvent::ActionChosen {
            row_id: row.into(),
            action_id: action.into(),
        },
    )
    .unwrap()
}

fn submit(cal: &mut CalendarModule, link: &str) -> Vec<Effect> {
    cal.on_view_event(
        &ViewId("calendar/add-link".into()),
        ViewEvent::FormSubmitted {
            values: vec![("link".into(), FieldValue::Text(link.into()))],
        },
    )
    .unwrap()
}

fn links_in(config_file: &std::path::Path) -> Vec<String> {
    Settings::load(config_file).unwrap().calendar.links
}

fn action_ids(actions: &[tomakast_core::Action]) -> Vec<&str> {
    actions.iter().map(|a| a.id.as_str()).collect()
}

fn form_error(effects: &[Effect]) -> Option<String> {
    effects.iter().find_map(|e| match e {
        Effect::UpdateView(View::Form(form)) => form.fields[0].error.clone(),
        _ => None,
    })
}

fn schedule(cal: &CalendarModule) -> ListView {
    with_state(cal, |st| schedule_view(st))
}

#[test]
fn schedule_rows() {
    let s = setup("");
    inject(&s.cal);
    let view = schedule(&s.cal);
    assert_eq!(view.id.0, "calendar/schedule");
    let mut seen: Vec<String> = Vec::new();
    for sec in view.rows.iter().filter_map(|r| r.section.clone()) {
        if !seen.contains(&sec) {
            seen.push(sec);
        }
    }
    assert_eq!(seen, ["Today", "Tomorrow", "Wednesday"]);
    let standup = &view.rows[0];
    assert_eq!(standup.title, "Standup");
    assert_eq!(standup.subtitle.as_deref(), Some("Room 4"));
    assert_eq!(
        standup.accessories,
        [
            Accessory::Text("09:30\u{2013}10:00".into()),
            Accessory::Tag("Now".into())
        ]
    );
    assert_eq!(standup.icon, Some(Icon::Color("#3366ff".into())));
    assert_eq!(
        view.rows[1].accessories,
        [Accessory::Text("15:00\u{2013}16:00".into())]
    );
    let md = standup.detail_markdown.as_deref().unwrap();
    assert!(md.contains("slides"), "{md}");
    assert!(
        !md.contains("Standup"),
        "the title is above the fields: {md}"
    );
    assert_eq!(
        field_lines(&standup.detail_fields),
        [
            "clock Monday, 7 December \u{b7} 09:30\u{2013}10:00",
            "link meet.google.com/abc-defg-hij -> https://meet.google.com/abc-defg-hij",
            "map-pin Room 4",
            "calendar Work",
        ]
    );
    assert_eq!(
        action_ids(&standup.actions),
        ["join", "open", "copy-link", "copy-details", "refresh"]
    );
    let refresh = standup.actions.last().unwrap();
    assert_eq!(refresh.title, "Refresh Calendars");
    assert_eq!(refresh.shortcut.as_deref(), Some("mod+r"));
}

#[test]
fn schedule_without_sources_offers_connect() {
    let mut s = setup("");
    let view = schedule(&s.cal);
    assert_eq!(view.rows.len(), 1);
    assert_eq!(view.rows[0].title, "Connect a Calendar");
    let effects = chosen(&mut s.cal, "calendar/schedule", &view.rows[0].id, "open");
    let [Effect::PushView(View::List(calendars))] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert_eq!(calendars.id.0, "calendar/calendars");
}

#[test]
fn schedule_action_runs_the_event_action() {
    let mut s = setup("");
    inject(&s.cal);
    let view = schedule(&s.cal);
    let row = view.rows[0].id.clone();
    let effects = chosen(&mut s.cal, "calendar/schedule", &row, "copy-link");
    assert!(matches!(&effects[0], Effect::CopyText(t) if t.contains("meet.google.com")));
    let effects = chosen(&mut s.cal, "calendar/schedule", &row, "open");
    let [Effect::PushView(View::Detail(detail))] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert!(detail.id.0.starts_with("calendar/event:"));
}

#[test]
fn commands_push_their_views() {
    let mut s = setup("");
    let effects = s.cal.run_action(&item("schedule"), "open").unwrap();
    assert!(
        matches!(effects.as_slice(), [Effect::PushView(View::List(v))] if v.id.0 == "calendar/schedule")
    );
    let effects = s.cal.run_action(&item("calendars"), "open").unwrap();
    assert!(
        matches!(effects.as_slice(), [Effect::PushView(View::List(v))] if v.id.0 == "calendar/calendars")
    );
    // An open schedule is refreshed on the tick, a closed one is not.
    let effects = s.cal.on_wake(tomakast_module_calendar::TICK).unwrap();
    assert!(
        effects.iter().any(
            |e| matches!(e, Effect::UpdateView(View::List(v)) if v.id.0 == "calendar/schedule")
        )
    );
    s.cal
        .on_view_event(&ViewId("calendar/schedule".into()), ViewEvent::Closed)
        .unwrap();
    let effects = s.cal.on_wake(tomakast_module_calendar::TICK).unwrap();
    assert!(
        !effects.iter().any(
            |e| matches!(e, Effect::UpdateView(View::List(v)) if v.id.0 == "calendar/schedule")
        )
    );
}

#[test]
fn calendars_rows() {
    let s = setup("");
    inject(&s.cal);
    let other = "https://example.org/secret/x.ics";
    with_state(&s.cal, |st| {
        st.links[0].updated = Some(now() - chrono::Duration::minutes(3));
        st.links.push(LinkStatus::new(other));
        st.links[1].error = Some("Could not reach the calendar".into());
        st.settings.links.push(other.into());
    });
    let view = with_state(&s.cal, |st| calendars_view(st));
    assert_eq!(view.id.0, "calendar/calendars");
    assert_eq!(view.rows[0].title, "Add Calendar Link\u{2026}");
    assert_eq!(view.rows[1].title, "Work");
    assert_eq!(
        view.rows[1].accessories,
        [Accessory::Text("Updated 3 min ago".into())]
    );
    assert_eq!(view.rows[2].title, "example.org");
    assert_eq!(
        view.rows[2].accessories,
        [Accessory::Tag("Could not reach the calendar".into())]
    );
    assert_eq!(
        action_ids(&view.rows[1].actions),
        ["hide", "remove", "refresh"]
    );
    assert_eq!(view.rows[1].id, link_key(LINK));
    let text = format!("{:?}", view.rows);
    assert!(!text.contains("secret"), "{text}");
    with_state(&s.cal, |st| st.settings.hidden.push(link_key(LINK)));
    let view = with_state(&s.cal, |st| calendars_view(st));
    assert_eq!(
        action_ids(&view.rows[1].actions),
        ["show", "remove", "refresh"]
    );
}

#[test]
fn add_form_has_the_link_field() {
    let form = add_link_view(Some("Nope".into()));
    assert_eq!(form.id.0, "calendar/add-link");
    assert_eq!(form.submit_title, "Add Calendar");
    assert_eq!(form.fields[0].id, "link");
    assert_eq!(form.fields[0].label, "Calendar link");
    assert_eq!(form.fields[0].error.as_deref(), Some("Nope"));
    assert!(matches!(&form.fields[0].kind, FieldKind::Text { .. }));
}

#[test]
fn adding_link_saves_after_fetch() {
    let mut s = setup("");
    let effects = submit(&mut s.cal, &format!("  {NEW_LINK}  "));
    assert_eq!(links_in(&s.config_file), [NEW_LINK]);
    assert!(effects.contains(&Effect::PopView));
    // The result toast goes out on its own, as the progress toast did: it reaches the window
    // even when the form was closed meanwhile (a reply to it would be dropped whole).
    assert!(toasts(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        toasts(&s.cal.take_unsent()),
        [(ToastKind::Success, "Added Work")]
    );
    // The feed is cached and its events are in already.
    assert!(Cache::new(&s.data_dir).load(NEW_LINK).is_some());
    with_state(&s.cal, |st| {
        assert_eq!(st.links.len(), 1);
        assert_eq!(st.links[0].name.as_deref(), Some("Work"));
        assert!(st.links[0].updated.is_some());
        assert_eq!(st.occurrences().len(), 1);
    });
}

/// Enter pressed twice while the link is checked: the second submit, queued behind the first,
/// answers nothing (the form is gone), not "already added". A new form does refuse it.
#[test]
fn a_second_submit_of_the_link_just_added_is_ignored() {
    let mut s = setup("");
    assert!(submit(&mut s.cal, NEW_LINK).contains(&Effect::PopView));
    assert_eq!(submit(&mut s.cal, NEW_LINK), Vec::<Effect>::new());
    assert_eq!(links_in(&s.config_file), [NEW_LINK]);

    chosen(&mut s.cal, "calendar/calendars", "", "add");
    assert_eq!(
        form_error(&submit(&mut s.cal, NEW_LINK)).as_deref(),
        Some("This calendar is already added")
    );
}

#[test]
fn adding_bad_link_keeps_form() {
    let mut s = setup("");
    let effects = submit(&mut s.cal, "https://example.com/other.ics");
    assert!(links_in(&s.config_file).is_empty());
    assert_eq!(
        form_error(&effects).as_deref(),
        Some("This link is not a calendar")
    );
    assert!(!effects.contains(&Effect::PopView));
    assert!(toasts(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        toasts(&s.cal.take_unsent()),
        [(ToastKind::Error, "This link is not a calendar")]
    );
    // A body that does not parse is the same error.
    let effects = submit(&mut s.cal, "https://example.com/html.ics");
    assert_eq!(
        form_error(&effects).as_deref(),
        Some("This link is not a calendar")
    );
    // And http is refused without a fetch.
    let effects = submit(&mut s.cal, "http://example.com/cal.ics");
    assert!(form_error(&effects).is_some());
    assert!(links_in(&s.config_file).is_empty());
}

#[test]
fn adding_duplicate_link_is_refused() {
    let mut s = setup(&format!("[calendar]\nlinks = [\"{NEW_LINK}\"]\n"));
    let effects = submit(&mut s.cal, "webcal://example.com/cal.ics");
    assert_eq!(
        form_error(&effects).as_deref(),
        Some("This calendar is already added")
    );
    assert_eq!(links_in(&s.config_file), [NEW_LINK]);
}

#[test]
fn removing_link_drops_cache() {
    let mut s = setup(&format!("[calendar]\nlinks = [\"{NEW_LINK}\"]\n"));
    let cache = Cache::new(&s.data_dir);
    cache.store(NEW_LINK, ICS).unwrap();
    s.cal.run_action(&item("calendars"), "open").unwrap();
    let effects = chosen(
        &mut s.cal,
        "calendar/calendars",
        &link_key(NEW_LINK),
        "remove",
    );
    assert!(links_in(&s.config_file).is_empty());
    assert!(cache.load(NEW_LINK).is_none());
    with_state(&s.cal, |st| assert!(st.links.is_empty()));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::UpdateView(View::List(_))))
    );
}

#[test]
fn hide_and_show_write_the_config() {
    let mut s = setup(&format!("[calendar]\nlinks = [\"{NEW_LINK}\"]\n"));
    let key = link_key(NEW_LINK);
    chosen(&mut s.cal, "calendar/calendars", &key, "hide");
    assert_eq!(
        Settings::load(&s.config_file).unwrap().calendar.hidden,
        std::slice::from_ref(&key)
    );
    with_state(&s.cal, |st| {
        assert_eq!(st.settings.hidden, std::slice::from_ref(&key))
    });
    chosen(&mut s.cal, "calendar/calendars", &key, "show");
    assert!(
        Settings::load(&s.config_file)
            .unwrap()
            .calendar
            .hidden
            .is_empty()
    );
}

#[test]
fn feed_text_is_escaped_and_keeps_line_breaks() {
    let mut o = occ("x", "*Big* [one](http://e.com)", now(), 30);
    o.notes = Some("# not a heading\nline two\n\n1. item\n<img src=x>".into());
    let md = detail_markdown(&o);
    assert!(!md.contains("Big"), "{md}");
    assert!(
        md.contains("\\# not a heading\\\nline two\n\n1\\. item\\\n\\<img src=x\\>"),
        "{md}"
    );
    let view = event_view(&o, Berlin);
    assert_eq!(view.markdown, md);
    assert_eq!(view.fields, detail_fields(&o, Berlin));
    assert_eq!(view.title, "*Big* [one](http://e.com)");
}

/// What the UI's parser makes of `md` (`Parser::new`, as `crates/ui/src/markdown.rs`): each
/// link as (text, destination), and the whole text. Fails on an image or HTML.
fn parsed(md: &str) -> (Vec<(String, String)>, String) {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut links = Vec::new();
    let mut open: Option<(String, String)> = None;
    let mut text = String::new();
    for event in Parser::new(md) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                assert!(open.is_none(), "a link in a link: {md}");
                open = Some((String::new(), dest_url.to_string()));
            }
            Event::End(TagEnd::Link) => links.push(open.take().unwrap()),
            Event::Text(t) | Event::Code(t) => {
                if let Some((link_text, _)) = &mut open {
                    link_text.push_str(&t);
                }
                text.push_str(&t);
            }
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_)) => text.push_str("\n\n"),
            Event::Start(Tag::Image { .. }) | Event::Html(_) | Event::InlineHtml(_) => {
                panic!("{event:?} in {md}")
            }
            _ => {}
        }
    }
    (links, text)
}

/// The links of an event with `notes`, and its notes as the UI shows them. Every link shows
/// its own destination.
fn notes_links(notes: &str) -> (Vec<String>, String) {
    let mut o = occ("x", "Sync", now(), 30);
    o.location = None;
    o.meeting = None;
    o.notes = Some(notes.into());
    let (links, text) = parsed(&detail_markdown(&o));
    for (link_text, dest) in &links {
        assert_eq!(link_text, dest, "{notes}");
    }
    // The notes are the last paragraph.
    let shown = text.trim_end().rsplit("\n\n").next().unwrap().to_owned();
    (links.into_iter().map(|(_, dest)| dest).collect(), shown)
}

#[test]
fn a_meeting_link_in_the_notes_is_a_link() {
    let (links, shown) = notes_links("https://meet.google.com/abc-defg-hij");
    assert_eq!(links, ["https://meet.google.com/abc-defg-hij"]);
    assert_eq!(shown, "https://meet.google.com/abc-defg-hij");
}

#[test]
fn text_around_a_link_stays_text() {
    let notes = "1. Join *here*: https://zoom.us/j/1?pwd=a_b&x=1 (or [dial](in)) _now_!\n\
                 - item <q>https://example.com/a\\b</q> &amp; https://e.com/?q=&amp;r";
    let (links, shown) = notes_links(notes);
    assert_eq!(
        links,
        [
            "https://zoom.us/j/1?pwd=a_b&x=1",
            "https://example.com/a\\b",
            "https://e.com/?q=&amp;r",
        ]
    );
    assert_eq!(shown, notes);
}

#[test]
fn a_link_after_a_bang_is_no_image() {
    let (links, shown) = notes_links("Look!https://example.com/a.png");
    assert_eq!(links, ["https://example.com/a.png"]);
    assert_eq!(shown, "Look!https://example.com/a.png");
}

#[test]
fn only_web_and_mail_links_are_links() {
    let notes = "javascript:alert(1) javascript://x.com/%0aalert(1) ftp://files.example.com/a \
                 file:///etc/passwd mailto:me@example.com me@example.com";
    let (links, shown) = notes_links(notes);
    assert_eq!(links, ["mailto:me@example.com"]);
    assert_eq!(shown, notes);
}

#[test]
fn a_mailto_at_the_end_of_a_url_overlaps_nothing() {
    for notes in [
        "http://a.b/mailto:|x@d.com",
        "http://a.b/mailto:}x@d.com",
        "http://a.b/mailto:x@d.com",
        "https://a.b/?to=mailto:x@d.com",
    ] {
        let (_, shown) = notes_links(notes);
        assert_eq!(shown, notes);
    }
}

#[test]
fn markdown_in_the_notes_makes_no_link() {
    let notes = "[x](http://evil) <https://evil.example.com> [y]: https://evil.example.com";
    let (links, shown) = notes_links(notes);
    // The bare URLs are links showing themselves; "x" and "y" link nowhere.
    assert_eq!(
        links,
        [
            "http://evil",
            "https://evil.example.com",
            "https://evil.example.com"
        ]
    );
    assert_eq!(shown, notes);
}

#[test]
fn an_html_anchor_shows_its_url_once() {
    let notes = "Join: <a href=\"https://meet.google.com/x\">https://meet.google.com/x</a>";
    let (links, shown) = notes_links(notes);
    assert_eq!(links, ["https://meet.google.com/x"]);
    assert_eq!(shown, "Join: https://meet.google.com/x");
}

/// A description as Google writes it: `<br>`, `<p>`, `<b>`, an anchor showing its own URL.
const GOOGLE_NOTES: &str = "<p>Agenda: the <b>launcher</b>, part 2</p>Bring the numbers&nbsp;\
                            &amp; charts<br><br/><br>Join with Google Meet: <a \
                            href=\"https://meet.google.com/abc-defg-hij\" id=\"ow1\" \
                            __is_owner=\"true\">https://meet.google.com/abc-defg-hij</a><br>";

#[test]
fn html_notes_read_as_lines() {
    let mut o = occ("x", "Sync", now(), 30);
    o.location = None;
    o.meeting = None;
    o.notes = Some(GOOGLE_NOTES.into());
    let (links, text) = parsed(&detail_markdown(&o));
    let url = "https://meet.google.com/abc-defg-hij";
    assert_eq!(links, [(url.to_owned(), url.to_owned())]);
    let lines = format!(
        "Agenda: the launcher, part 2\nBring the numbers & charts\n\nJoin with Google Meet: {url}"
    );
    assert!(text.ends_with(&format!("{lines}\n\n")), "{text}");
    // Copy Event Details gets the same plain text.
    let copied = details_text(&o, Berlin);
    assert!(copied.ends_with(&format!("\n\n{lines}")), "{copied}");
    // Meeting detection reads the raw notes.
    assert_eq!(find_meeting(&[GOOGLE_NOTES]).as_deref(), Some(url));
}

#[test]
fn an_anchor_with_other_text_shows_its_url_after_it() {
    let notes = "Slides: <a href=\"https://docs.example.com/d/1?a=1&amp;b=2\">deck</a><br>";
    let (links, shown) = notes_links(notes);
    assert_eq!(links, ["https://docs.example.com/d/1?a=1&b=2"]);
    assert_eq!(shown, "Slides: deck (https://docs.example.com/d/1?a=1&b=2)");
}

#[test]
fn html_entities_are_decoded_and_stay_inert() {
    let notes =
        "<b>Q&amp;A</b>: &lt;img src=x&gt; &quot;a&quot; &#39;b&#39; &#x2014; &amp;lt;i&gt;";
    // `parsed` fails on any HTML in the markdown.
    let (links, shown) = notes_links(notes);
    assert!(links.is_empty());
    assert_eq!(shown, "Q&A: <img src=x> \"a\" 'b' \u{2014} &lt;i>");
}

#[test]
fn a_script_in_html_notes_is_dropped() {
    let notes = "<p>Hi</p><script>alert(1)</script><img src=x onerror=alert(2)>there";
    let (links, shown) = notes_links(notes);
    assert!(links.is_empty());
    assert_eq!(shown, "Hi\nthere");
}

#[test]
fn plain_notes_with_angle_brackets_are_unchanged() {
    let (_, shown) = notes_links("a < b and c > d");
    assert_eq!(shown, "a < b and c > d");
}

/// Each field as "<icon> <text>", with " -> <link>" when it links.
fn field_lines(fields: &[DetailField]) -> Vec<String> {
    fields
        .iter()
        .map(|f| {
            let Icon::Named(icon) = &f.icon else {
                panic!("{f:?}")
            };
            match &f.link {
                Some(link) => format!("{icon} {} -> {link}", f.text),
                None => format!("{icon} {}", f.text),
            }
        })
        .collect()
}

#[test]
fn location_and_meeting_fields_link_their_urls() {
    let mut o = occ("x", "Sync", now(), 30);
    o.location = Some("Room 4, https://maps.example.com/r4".into());
    o.meeting = Some("https://meet.google.com/abc".into());
    assert_eq!(
        field_lines(&detail_fields(&o, Berlin))[1..3],
        [
            "link meet.google.com/abc -> https://meet.google.com/abc",
            // Text around the URL stays; the field links to it.
            "map-pin Room 4, https://maps.example.com/r4 -> https://maps.example.com/r4",
        ]
    );
    // A location that is a URL shows it without its scheme and trailing slash.
    o.location = Some("HTTPS://maps.example.com/r4/".into());
    o.meeting = None;
    assert_eq!(
        field_lines(&detail_fields(&o, Berlin))[1],
        "map-pin maps.example.com/r4 -> HTTPS://maps.example.com/r4/"
    );
    // Two URLs, or none the views may open: no link.
    for location in [
        "https://a.example.com https://b.example.com",
        "javascript:alert(1)",
        "ftp://files.example.com/a",
    ] {
        o.location = Some(location.into());
        assert_eq!(
            field_lines(&detail_fields(&o, Berlin))[1],
            format!("map-pin {location}")
        );
    }
    // The title is in no field and never linked.
    o.title = "https://example.com".into();
    o.location = None;
    assert!(parsed(&detail_markdown(&o)).0.is_empty());
}

#[test]
fn a_location_that_is_the_meeting_link_is_left_out() {
    let meeting = "https://acme.ktalk.ru/abcdef123";
    let mut o = occ(
        "x",
        "\u{41f}\u{441}\u{438}\u{445}\u{43e}\u{43b}\u{43e}\u{433}",
        now(),
        30,
    );
    o.meeting = Some(meeting.into());
    let icons = |o: &Occurrence| -> Vec<String> {
        field_lines(&detail_fields(o, Berlin))
            .iter()
            .map(|l| l.split(' ').next().unwrap().to_owned())
            .collect()
    };
    for location in [
        meeting.to_owned(),
        format!("  {meeting}/ \n"),
        format!("\n{meeting}\n"),
        format!("<{meeting}>"),
        "https://meet.example.com/a?x=1&amp;y=2".to_owned(),
    ] {
        if location.contains("&amp;") {
            o.meeting = Some("https://meet.example.com/a?x=1&y=2".into());
        }
        o.location = Some(location.clone());
        assert_eq!(icons(&o), ["clock", "link", "calendar"], "{location:?}");
    }
    o.meeting = Some(meeting.into());
    assert_eq!(
        field_lines(&detail_fields(&o, Berlin))[1],
        "link acme.ktalk.ru/abcdef123 -> https://acme.ktalk.ru/abcdef123"
    );
    // A location with more than the link stays.
    o.location = Some(format!("Room 4, {meeting}"));
    assert_eq!(icons(&o), ["clock", "link", "map-pin", "calendar"]);
    // No meeting: the location is shown, linked.
    o.meeting = None;
    o.location = Some(meeting.into());
    assert_eq!(icons(&o), ["clock", "map-pin", "calendar"]);
}

/// The blocks of `md` as the UI's parser sees them: each heading, paragraph and rule as a
/// line of its text, "---" for a rule; the bold runs as `<b>text</b>`.
fn blocks(md: &str) -> Vec<String> {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut blocks = Vec::new();
    let mut block = String::new();
    for event in Parser::new(md) {
        match event {
            Event::Start(Tag::Heading { .. }) => block.push_str("# "),
            Event::Start(Tag::Strong) => block.push_str("<b>"),
            Event::End(TagEnd::Strong) => block.push_str("</b>"),
            Event::Text(t) | Event::Code(t) => block.push_str(&t),
            Event::SoftBreak => block.push(' '),
            Event::HardBreak => block.push('\n'),
            Event::End(TagEnd::Heading(_) | TagEnd::Paragraph) => {
                blocks.push(std::mem::take(&mut block));
            }
            Event::Rule => blocks.push("---".into()),
            Event::Start(Tag::Image { .. }) | Event::Html(_) | Event::InlineHtml(_) => {
                panic!("{event:?} in {md}")
            }
            Event::Start(Tag::Paragraph | Tag::Link { .. }) | Event::End(TagEnd::Link) => {}
            other => panic!("{other:?} in {md}"),
        }
    }
    blocks
}

#[test]
fn the_detail_is_fields_then_the_notes() {
    let mut o = occ("x", "Sync", now(), 30);
    o.location = Some("Room 4".into());
    o.meeting = Some("https://meet.google.com/abc".into());
    o.notes = Some("Agenda\nNumbers".into());
    assert_eq!(
        field_lines(&detail_fields(&o, Berlin)),
        [
            "clock Monday, 7 December \u{b7} 09:40\u{2013}10:10",
            "link meet.google.com/abc -> https://meet.google.com/abc",
            "map-pin Room 4",
            "calendar Work",
        ]
    );
    assert_eq!(blocks(&detail_markdown(&o)), ["Agenda\nNumbers"]);

    // Only the attributes the event has; no notes, no markdown.
    o.notes = None;
    o.meeting = None;
    o.location = Some("   ".into());
    assert_eq!(
        field_lines(&detail_fields(&o, Berlin)),
        [
            "clock Monday, 7 December \u{b7} 09:40\u{2013}10:10",
            "calendar Work"
        ]
    );
    assert_eq!(detail_markdown(&o), "");
}

#[test]
fn a_location_on_several_lines_stays_one_field() {
    let mut o = occ("x", "Sync", now(), 30);
    o.meeting = None;
    o.location = Some("Room 4\n\nBuilding B\nhttps://maps.example.com/b".into());
    assert_eq!(
        field_lines(&detail_fields(&o, Berlin))[1],
        "map-pin Room 4 Building B https://maps.example.com/b -> https://maps.example.com/b"
    );
}

/// The event's own text is plain in the fields, and its notes make no heading, rule or link of
/// their own in the markdown.
#[test]
fn event_text_makes_no_markup() {
    let evil = "**Meeting** [x](http://evil)\n---\n# Big";
    let mut o = occ("x", evil, now(), 30);
    // Not the meeting line alone, or it would be left out.
    o.location = Some(format!("{evil} 2"));
    o.meeting = Some(evil.into());
    o.calendar.name = evil.into();
    o.notes = Some(evil.into());
    let one_line = "**Meeting** [x](http://evil) --- # Big";
    let fields = detail_fields(&o, Berlin);
    let texts: Vec<&str> = fields[1..].iter().map(|f| f.text.as_str()).collect();
    assert_eq!(texts, [one_line, &format!("{one_line} 2"), one_line]);
    // The bare URL among the text is the one link of each.
    assert_eq!(fields[1].link.as_deref(), Some("http://evil"));
    assert_eq!(fields[2].link.as_deref(), Some("http://evil"));
    assert_eq!(fields[3].link, None);

    let md = detail_markdown(&o);
    let blocks = blocks(&md);
    // The notes, as their text: no bold, heading or rule.
    assert_eq!(blocks, [evil]);
    // Only the bare URL is a link.
    let (links, _) = parsed(&md);
    assert!(
        links
            .iter()
            .all(|(text, dest)| text == dest && dest == "http://evil"),
        "{links:?}"
    );
}

#[test]
fn link_status_debug_hides_the_link() {
    let mut status = LinkStatus::new(LINK);
    status.name = Some("Work".into());
    let text = format!("{status:?}");
    assert!(
        !text.contains("private-secret") && !text.contains("example.com"),
        "{text}"
    );
    assert!(
        text.contains(&link_key(LINK)[..8]) && text.contains("Work"),
        "{text}"
    );
}

#[test]
fn duplicate_links_in_the_config_load_once() {
    let s = setup(&format!(
        "[calendar]\nlinks = [\"{NEW_LINK}\", \"webcal://example.com/cal.ics\", \"{LINK}\"]\n"
    ));
    with_state(&s.cal, |st| {
        assert_eq!(st.links.len(), 2);
        assert_eq!(st.settings.links, [NEW_LINK, LINK]);
    });
}

#[test]
fn cached_feed_reports_when_it_was_stored() {
    let dir = tempfile::tempdir().unwrap();
    let config_file = dir.path().join("config.toml");
    std::fs::write(
        &config_file,
        format!("[calendar]\nlinks = [\"{NEW_LINK}\"]\n"),
    )
    .unwrap();
    Cache::new(dir.path()).store(NEW_LINK, ICS).unwrap();
    let (mut cal, _next) = modules_with(
        CalendarConfig {
            config_file,
            data_dir: dir.path().to_owned(),
        },
        env(),
    );
    cal.load();
    with_state(&cal, |st| assert!(st.links[0].updated.is_some()));
}

fn list_updates(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::UpdateView(View::List(v)) => Some(v.id.0.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn other_views_are_updated_on_their_own() {
    let mut s = setup("");
    s.cal.run_action(&item("schedule"), "open").unwrap();
    s.cal.run_action(&item("calendars"), "open").unwrap();
    // The form sent the event: the lists under it get unsolicited updates, not reply ones.
    let effects = submit(&mut s.cal, NEW_LINK);
    assert!(effects.contains(&Effect::PopView));
    assert!(list_updates(&effects).is_empty(), "{effects:?}");
    let sent = s.cal.take_unsent();
    assert_eq!(
        list_updates(&sent),
        ["calendar/schedule", "calendar/calendars"]
    );
    // Calendars sent the event: its own update is the reply, the schedule's goes out alone.
    let effects = chosen(
        &mut s.cal,
        "calendar/calendars",
        &link_key(NEW_LINK),
        "hide",
    );
    assert_eq!(list_updates(&effects), ["calendar/calendars"]);
    assert_eq!(list_updates(&s.cal.take_unsent()), ["calendar/schedule"]);
}

#[test]
fn schedule_row_ids_do_not_depend_on_skipped_days() {
    let s = setup("");
    inject(&s.cal);
    let view = schedule(&s.cal);
    assert!(
        view.rows[0].id.starts_with("2026-12-07/"),
        "{}",
        view.rows[0].id
    );
    assert!(
        view.rows[2].id.starts_with("2026-12-08/"),
        "{}",
        view.rows[2].id
    );
}

#[test]
fn removing_a_hidden_link_clears_its_hidden_entry() {
    let key = link_key(NEW_LINK);
    let mut s = setup(&format!(
        "[calendar]\nlinks = [\"{NEW_LINK}\"]\nhidden = [\"{key}\", \"other\"]\n"
    ));
    chosen(&mut s.cal, "calendar/calendars", &key, "remove");
    let calendar = Settings::load(&s.config_file).unwrap().calendar;
    assert!(calendar.links.is_empty());
    assert_eq!(calendar.hidden, ["other"]);
    let text = std::fs::read_to_string(&s.config_file).unwrap();
    assert!(!text.contains("links"), "{text}");
}

#[test]
fn removing_the_last_link_leaves_a_loadable_file() {
    let mut s = setup(&format!("# mine\n[calendar]\nlinks = [\"{NEW_LINK}\"]\n"));
    chosen(
        &mut s.cal,
        "calendar/calendars",
        &link_key(NEW_LINK),
        "remove",
    );
    assert!(links_in(&s.config_file).is_empty());
    let text = std::fs::read_to_string(&s.config_file).unwrap();
    assert!(
        !text.contains("links") && !text.contains(NEW_LINK),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn a_file_with_links_is_made_private() {
    use std::os::unix::fs::PermissionsExt;
    let s = setup("theme = \"dark\"\n");
    std::fs::set_permissions(&s.config_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    tomakast_module_calendar::links_config::add_link(&s.config_file, NEW_LINK).unwrap();
    let mode = std::fs::metadata(&s.config_file)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn escape_covers_line_starts_underscores_and_backslashes() {
    use tomakast_module_calendar::views::escape;
    assert_eq!(escape("- a\n+ b\n= c"), "\\- a\\\n\\+ b\\\n\\= c");
    assert_eq!(escape("snake_case \\ done"), "snake\\_case \\\\ done");
    assert_eq!(escape("2026-12-07 a+b"), "2026-12-07 a+b");
}

// System calendars (EventKit on macOS): the views over `State.access`, `system_calendars` and
// `system`, filled by hand here; no test reaches EventKit.

thread_local! {
    static OPENED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn record_open(url: &str) -> anyhow::Result<()> {
    OPENED.with(|o| o.borrow_mut().push(url.to_owned()));
    Ok(())
}

fn system_calendar(id: &str, title: &str, account: &str) -> SystemCalendar {
    SystemCalendar {
        id: id.into(),
        title: title.into(),
        account: account.into(),
        color: "#ff8000".into(),
    }
}

fn system_event(calendar: &str, title: &str, start: DateTime<Utc>) -> Occurrence {
    let mut o = occ(title, title, start, 30);
    o.id = format!("{calendar}:{title}:0");
    o.uid = o.id.clone();
    o.calendar = CalendarRef {
        key: calendar.into(),
        name: "Home".into(),
        color: Some("#ff8000".into()),
    };
    o
}

#[test]
fn schedule_with_calendar_access_denied_opens_privacy_settings() {
    let mut s = setup("");
    with_state(&s.cal, |st| {
        st.access = Access::Denied;
        st.env.open = record_open;
    });
    let view = schedule(&s.cal);
    assert_eq!(view.rows.len(), 1);
    assert_eq!(view.rows[0].title, "Allow Calendar Access");
    let effects = chosen(&mut s.cal, "calendar/schedule", &view.rows[0].id, "open");
    assert_eq!(effects, [Effect::CloseWindow]);
    OPENED.with(|o| {
        assert_eq!(
            *o.borrow(),
            ["x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"]
        )
    });
}

#[test]
fn schedule_with_calendar_access_not_asked_offers_connect() {
    let s = setup("");
    with_state(&s.cal, |st| st.access = Access::NotDetermined);
    assert_eq!(schedule(&s.cal).rows[0].title, "Connect a Calendar");
}

#[test]
fn calendar_access_is_a_source() {
    let s = setup("");
    with_state(&s.cal, |st| st.access = Access::Granted);
    assert_eq!(schedule(&s.cal).rows[0].title, "Nothing scheduled");
    let start = Utc.with_ymd_and_hms(2026, 12, 7, 12, 0, 0).unwrap();
    with_state(&s.cal, |st| {
        st.system = vec![system_event("CAL-1", "Dentist", start)]
    });
    let view = schedule(&s.cal);
    assert_eq!(view.rows.len(), 1);
    assert_eq!(view.rows[0].title, "Dentist");
    assert_eq!(view.rows[0].section.as_deref(), Some("Today"));
}

#[test]
fn calendars_lists_system_calendars_by_account() {
    let s = setup("");
    inject(&s.cal);
    with_state(&s.cal, |st| {
        st.access = Access::Granted;
        st.system_calendars = vec![
            system_calendar("CAL-1", "Home", "iCloud"),
            system_calendar("CAL-2", "Holidays", "Other"),
        ];
        st.settings.hidden.push("CAL-2".into());
    });
    let view = with_state(&s.cal, |st| calendars_view(st));
    let system: Vec<_> = view.rows.iter().skip(2).collect();
    assert_eq!(system.len(), 2);
    assert_eq!(system[0].id, "system:CAL-1");
    assert_eq!(system[0].title, "Home");
    assert_eq!(system[0].section.as_deref(), Some("iCloud"));
    assert_eq!(system[0].subtitle, None);
    assert_eq!(system[0].icon, Some(Icon::Color("#ff8000".into())));
    assert_eq!(action_ids(&system[0].actions), ["hide"]);
    assert_eq!(system[1].section.as_deref(), Some("Other"));
    assert_eq!(system[1].subtitle.as_deref(), Some("Hidden"));
    assert_eq!(action_ids(&system[1].actions), ["show"]);
}

#[test]
fn hiding_a_system_calendar_hides_its_events() {
    let mut s = setup("");
    let start = Utc.with_ymd_and_hms(2026, 12, 7, 12, 0, 0).unwrap();
    with_state(&s.cal, |st| {
        st.access = Access::Granted;
        st.system_calendars = vec![system_calendar("CAL-1", "Home", "iCloud")];
        st.system = vec![system_event("CAL-1", "Dentist", start)];
    });
    let effects = chosen(&mut s.cal, "calendar/calendars", "system:CAL-1", "hide");
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::Toast(t) if t.kind == ToastKind::Error)),
        "{effects:?}"
    );
    assert_eq!(
        Settings::load(&s.config_file).unwrap().calendar.hidden,
        ["CAL-1"]
    );
    with_state(&s.cal, |st| assert!(st.occurrences().is_empty()));
    chosen(&mut s.cal, "calendar/calendars", "system:CAL-1", "show");
    assert!(
        Settings::load(&s.config_file)
            .unwrap()
            .calendar
            .hidden
            .is_empty()
    );
    with_state(&s.cal, |st| assert_eq!(st.occurrences().len(), 1));
}

fn toasts(effects: &[Effect]) -> Vec<(ToastKind, &str)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Toast(t) => Some((t.kind, t.title.as_str())),
            _ => None,
        })
        .collect()
}

/// The refresh thread starting the `n`th of the `total` links of pass `id`, and the wake that
/// follows.
fn link_starts(cal: &mut CalendarModule, id: u64, n: usize, total: usize) -> Vec<Effect> {
    with_state(cal, |st| {
        st.pass.started = id;
        st.pass.link = (n, total);
    });
    cal.on_wake(tomakast_module_calendar::PROGRESS).unwrap()
}

/// Pass `id` ending, and the wake that follows.
fn pass_ends(cal: &mut CalendarModule, id: u64) -> Vec<Effect> {
    with_state(cal, |st| st.pass.ended = id);
    cal.on_wake(tomakast_module_calendar::REFRESHED).unwrap()
}

#[test]
fn refresh_shows_progress_until_the_pass_ends() {
    let mut s = setup(&format!("[calendar]\nlinks = [\"{LINK}\"]\n"));
    let effects = chosen(&mut s.cal, "calendar/calendars", "", "refresh");
    assert_eq!(
        toasts(&effects),
        [(ToastKind::Progress, "Refreshing calendars")]
    );
    // Each link the pass starts renews the progress toast (it stays up to 60 s), with its
    // place among them; wakes that piled up for one link renew it once.
    assert_eq!(
        toasts(&link_starts(&mut s.cal, 1, 1, 3)),
        [(ToastKind::Progress, "Refreshing calendars (1 of 3)")]
    );
    assert!(toasts(&link_starts(&mut s.cal, 1, 1, 3)).is_empty());
    assert_eq!(
        toasts(&link_starts(&mut s.cal, 1, 2, 3)),
        [(ToastKind::Progress, "Refreshing calendars (2 of 3)")]
    );
    // The pass's end replaces the progress toast, once.
    assert_eq!(
        toasts(&pass_ends(&mut s.cal, 1)),
        [(ToastKind::Success, "Calendars refreshed")]
    );
    assert!(toasts(&pass_ends(&mut s.cal, 1)).is_empty());
    // A background pass, which nobody asked for, shows nothing.
    assert!(toasts(&link_starts(&mut s.cal, 2, 1, 3)).is_empty());
    assert!(toasts(&pass_ends(&mut s.cal, 2)).is_empty());

    // A link that failed: the toast says so.
    let effects = chosen(&mut s.cal, "calendar/schedule", "", "refresh");
    assert_eq!(toasts(&effects)[0].0, ToastKind::Progress);
    with_state(&s.cal, |st| {
        st.links[0].error = Some("Could not reach the calendar".into())
    });
    assert_eq!(
        toasts(&pass_ends(&mut s.cal, 3)),
        [(ToastKind::Error, "Some calendars did not refresh")]
    );
}

/// "Refresh" chosen while a pass runs is answered by the next pass, which starts after it:
/// the running one renews the plain toast and ends it not; the next one counts and ends it.
#[test]
fn a_refresh_chosen_mid_pass_is_answered_by_the_next_pass() {
    let mut s = setup(&format!("[calendar]\nlinks = [\"{LINK}\"]\n"));
    assert!(toasts(&link_starts(&mut s.cal, 1, 1, 3)).is_empty());
    let effects = chosen(&mut s.cal, "calendar/calendars", "", "refresh");
    assert_eq!(
        toasts(&effects),
        [(ToastKind::Progress, "Refreshing calendars")]
    );
    assert_eq!(
        toasts(&link_starts(&mut s.cal, 1, 2, 3)),
        [(ToastKind::Progress, "Refreshing calendars")]
    );
    assert!(toasts(&pass_ends(&mut s.cal, 1)).is_empty());
    assert_eq!(
        toasts(&link_starts(&mut s.cal, 2, 1, 3)),
        [(ToastKind::Progress, "Refreshing calendars (1 of 3)")]
    );
    assert_eq!(
        toasts(&pass_ends(&mut s.cal, 2)),
        [(ToastKind::Success, "Calendars refreshed")]
    );
}

/// A reply's own toast during a refresh is followed by the progress toast as well.
#[test]
fn a_reply_toast_during_a_refresh_is_followed_by_the_progress() {
    let mut s = setup("");
    chosen(&mut s.cal, "calendar/calendars", "", "refresh");
    let effects = chosen(&mut s.cal, "calendar/schedule", "missing", "open");
    assert_eq!(
        toasts(&effects),
        [
            (ToastKind::Error, "This event is gone"),
            (ToastKind::Progress, "Refreshing calendars")
        ]
    );
}

/// A link added while a refresh runs: "Added …" ends the module's progress toast in the
/// launcher (same source), so the progress toast follows it and shows again when it expires.
#[test]
fn a_toast_during_a_refresh_is_followed_by_the_progress() {
    let mut s = setup("");
    chosen(&mut s.cal, "calendar/calendars", "", "refresh");
    assert!(submit(&mut s.cal, NEW_LINK).contains(&Effect::PopView));
    assert_eq!(
        toasts(&s.cal.take_unsent()),
        [
            (ToastKind::Success, "Added Work"),
            (ToastKind::Progress, "Refreshing calendars")
        ]
    );
    // With no refresh running, nothing follows.
    pass_ends(&mut s.cal, 1);
    chosen(&mut s.cal, "calendar/calendars", "", "add");
    submit(&mut s.cal, "https://example.com/other.ics");
    assert_eq!(
        toasts(&s.cal.take_unsent()),
        [(ToastKind::Error, "This link is not a calendar")]
    );
}

#[test]
fn the_refresh_command_refreshes() {
    let mut s = setup("");
    let effects = s.cal.run_action(&item("refresh"), "open").unwrap();
    assert_eq!(
        toasts(&effects),
        [(ToastKind::Progress, "Refreshing calendars")]
    );
}
