//! Files: what the file search looks through, the `[files]` keys. The switches (the built-in
//! preview on macOS only), then two lists, each change written at once: Folders, the folders
//! indexed (`~` and, on macOS, iCloud Drive by default), shown as the launcher shows paths,
//! whose picker writes a folder under the home folder with `~`; and Excluded, the folders and
//! name patterns left out, as written, with a picker and a field that takes a name pattern
//! (one that does not parse is refused under the field). A list is a titled box of lines, as
//! on the Widgets page: each entry with its icon and a remove icon button; the list's add and
//! reset buttons are under the box.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::label::Label;
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::{
    App, IntoElement as _, ParentElement as _, Styled as _, WeakEntity, Window, div, px,
};
use tomakast_core::FilesSettings;
use tomakast_core::settings::ICLOUD_DRIVE_ROOT;
use tomakast_core::settings_edit::ListEdit;
use tomakast_core::settings_schema::KeyValue;

use super::general::{key_state, switch_row};
use super::{Reset, error_line, key_control, note, with_unrecognized};
use crate::settings::SettingsPage;
use crate::settings::layout::{
    Group, Page, PageIcon, Row, RowOptions, Section, control_button, page_icon,
};
use crate::settings::window::{SettingsWindow, key};
use crate::theme::{self, Palette};

const IN_ROOT: &[&str] = &["files", "in_root"];
const BUILTIN_PREVIEW: &[&str] = &["files", "builtin_preview"];
const HIDDEN: &[&str] = &["files", "hidden"];
const GITIGNORE: &[&str] = &["files", "gitignore"];
pub(crate) const ROOTS: &[&str] = &["files", "roots"];
pub(crate) const EXCLUDE: &[&str] = &["files", "exclude"];
/// Where a refused name pattern's reason shows in the window's errors.
pub(crate) const PATTERN_ERROR: &str = "files.exclude.pattern";
/// The name pattern field's title and accessible name.
pub(crate) const PATTERN_LABEL: &str = "Name pattern";
/// What the launcher shows iCloud Drive as.
const ICLOUD_DRIVE_SHOWN: &str = "iCloud Drive";
/// The size of a list entry's icon.
const ENTRY_ICON_SIZE: f32 = 16.;

pub(super) fn page(
    view: &SettingsWindow,
    this: &WeakEntity<SettingsWindow>,
    palette: &Palette,
) -> Page {
    let mut switches = Group::new()
        .row(switch_row(view, this, IN_ROOT))
        .row(switch_row(view, this, HIDDEN))
        .row(switch_row(view, this, GITIGNORE));
    if cfg!(target_os = "macos") {
        switches = switches.row(switch_row(view, this, BUILTIN_PREVIEW));
    }
    let home = std::env::home_dir();
    let roots = list(view, ROOTS);
    let mut folders = list_group(ROOTS).rows(roots.iter().enumerate().map(|(ix, entry)| {
        let shown = shown_folder(entry, home.as_deref());
        let icon = folder_icon(entry, home.as_deref());
        entry_row(view, this, ROOTS, ix, entry, shown, icon)
    }));
    if roots.is_empty() {
        folders = folders.row(note("files-empty", "Nothing is indexed".into(), palette));
    }
    let folders = folders.footer(list_row(view, this, ROOTS));
    let excluded = list_group(EXCLUDE)
        .rows(list(view, EXCLUDE).iter().enumerate().map(|(ix, entry)| {
            let icon = if FilesSettings::is_path_entry(entry) {
                folder_icon(entry, home.as_deref())
            } else {
                "asterisk"
            };
            entry_row(view, this, EXCLUDE, ix, entry, entry.clone(), icon)
        }))
        .row(pattern_row(view, this))
        .footer(list_row(view, this, EXCLUDE));
    let page = Page::new(
        SettingsPage::Files,
        Section::Launcher,
        "Files",
        PageIcon::Named("file-search"),
    )
    .group(switches)
    .group(folders)
    .group(excluded);
    with_unrecognized(page, view, this, |path| path[0] == "files")
}

/// The box of the list at `path`, under the key's title and description.
fn list_group(path: &'static [&'static str]) -> Group {
    let key = key(path);
    let group = Group::new().title(key.title);
    match key.description {
        Some(description) => group.description(description),
        None => group,
    }
}

/// The icon of a folder entry: a house for the home folder, a cloud in iCloud Drive (macOS),
/// a folder elsewhere.
fn folder_icon(entry: &str, home: Option<&Path>) -> &'static str {
    let Some(home) = home else {
        return if entry == "~" { "house" } else { "folder" };
    };
    let path = expanded(entry, home);
    if path == home {
        "house"
    } else if in_icloud_drive(&path, home).is_some() {
        "cloud"
    } else {
        "folder"
    }
}

/// The part of `path` under iCloud Drive, on macOS when it is in it: compared resolved (a
/// link, another case), as the files module compares it.
fn in_icloud_drive(path: &Path, home: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let resolved = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
    let drive = resolved(expanded(ICLOUD_DRIVE_ROOT, home));
    let rest = resolved(path.to_path_buf())
        .strip_prefix(&drive)
        .ok()?
        .to_path_buf();
    Some(rest)
}

/// `entry` with a leading `~` made the home folder.
fn expanded(entry: &str, home: &Path) -> PathBuf {
    match entry.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') => home.join(&rest[1..]),
        _ => PathBuf::from(entry),
    }
}

/// The list at `path` in effect: the file's, or the default when the file has none (or not a
/// list of strings).
pub(crate) fn list(view: &SettingsWindow, path: &[&str]) -> Vec<String> {
    match view.file.value(key(path)) {
        KeyValue::Valid(toml::Value::Array(list)) => list
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        _ => default_list(path),
    }
}

/// The default of the list at `path`, as the launcher reads it.
pub(crate) fn default_list(path: &[&str]) -> Vec<String> {
    let files = FilesSettings::default();
    match path {
        ["files", "roots"] => files.roots,
        ["files", "exclude"] => files.exclude,
        _ => unreachable!("{path:?} is a list of [files]"),
    }
}

/// The list's last line: "Add Folder…", which opens the system's folder picker, and the reset
/// button while the file holds the list; search finds the list by the key's words.
fn list_row(
    view: &SettingsWindow,
    this: &WeakEntity<SettingsWindow>,
    path: &'static [&'static str],
) -> Row {
    let key = key(path);
    let state = key_state(view, key);
    let reset: Reset = {
        let this = this.clone();
        Rc::new(move |window, cx| {
            let _ = this.update(cx, |view, cx| view.set_key(path, None, window, cx));
        })
    };
    let this = this.clone();
    Row::custom(move |options: RowOptions, _: &mut Window, cx: &mut App| {
        let palette = theme::palette(cx);
        let this = this.clone();
        let add = control_button("add-folder", &palette, cx)
            .icon(Lucide::Plus)
            .label("Add Folder…")
            .accessibility_label(format!("Add folder to {}", key.title))
            .disabled(options.disabled)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |view, cx| view.pick_folder(path, window, cx));
            })
            .into_any_element();
        div().w_full().flex().justify_end().child(key_control(
            &state,
            key.title,
            add,
            options.disabled,
            reset.clone(),
            cx,
        ))
    })
    .keywords(key.keywords.iter().copied())
    .keywords([key.path.join(".")])
    .disabled(view.file.error().is_some())
}

/// Entry `ix` of the list at `path`, titled `shown`, with `icon` (a bundled Lucide name) at
/// the left and its remove icon button at the right.
fn entry_row(
    view: &SettingsWindow,
    this: &WeakEntity<SettingsWindow>,
    path: &'static [&'static str],
    ix: usize,
    entry: &str,
    shown: String,
    icon: &'static str,
) -> Row {
    let label = format!("Remove {shown} from {}", key(path).title);
    let id = match path {
        ["files", "roots"] => "files-root-remove",
        _ => "files-exclude-remove",
    };
    let keywords = [shown.clone(), entry.to_string()];
    let entry = entry.to_string();
    let this = this.clone();
    Row::custom(move |options, _, cx| {
        let palette = theme::palette(cx);
        let this = this.clone();
        let entry = entry.clone();
        let remove = Button::new((id, ix))
            .icon(Lucide::Trash)
            .ghost()
            .xsmall()
            .accessibility_label(label.clone())
            .tooltip("Remove")
            .disabled(options.disabled)
            .on_click(move |_, window, cx| {
                let edit = ListEdit::Remove(&entry);
                let _ = this.update(cx, |view, cx| view.edit_list(path, edit, window, cx));
            });
        let name = div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(theme::SETTINGS_ENTRY_ICON_GAP))
            .child(div().flex_none().child(page_icon(
                &PageIcon::Named(icon),
                ENTRY_ICON_SIZE,
                &palette,
            )))
            .child(
                Label::new(shown.clone())
                    .text_size(theme::text(theme::ROW_TEXT_SIZE))
                    .text_color(palette.text)
                    .truncate(),
            );
        div()
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(name)
            .child(remove)
    })
    .keywords(keywords)
    .disabled(view.file.error().is_some())
}

/// The field that adds a name pattern to Excluded, with its Add button (Enter adds too), and
/// why the last pattern was refused under them.
fn pattern_row(view: &SettingsWindow, this: &WeakEntity<SettingsWindow>) -> Row {
    let field = view.exclude_pattern.clone();
    let error = view.errors.get(PATTERN_ERROR).cloned();
    let this = this.clone();
    Row::new(PATTERN_LABEL, move |options, _, cx| {
        let palette = theme::palette(cx);
        let this = this.clone();
        let add = control_button("add-pattern", &palette, cx)
            .label("Add")
            .accessibility_label("Add pattern to Excluded")
            .disabled(options.disabled)
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |view, cx| view.add_pattern(window, cx));
            });
        div()
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div().w(px(theme::settings_control_width())).child(
                            Input::new(&field)
                                .aria_label(PATTERN_LABEL)
                                .disabled(options.disabled)
                                .bg(palette.field)
                                .border_color(palette.border),
                        ),
                    )
                    .child(add),
            )
            .children(
                error
                    .clone()
                    .map(|error| error_line("pattern-error".into(), error, &palette)),
            )
    })
    .description("A name left out wherever it is, such as *.iso or node_modules.")
    .keywords(["pattern", "glob", "exclude", "ignore"])
    .disabled(view.file.error().is_some())
}

/// Why `entry` cannot be an Excluded entry, if it cannot: a name pattern that does not parse,
/// in the parser's words (the files module builds it with the same default options). A path
/// is taken as written, by the files module's rule ([`FilesSettings::is_path_entry`]).
pub(crate) fn pattern_error(entry: &str) -> Option<String> {
    if FilesSettings::is_path_entry(entry) {
        return None;
    }
    globset::Glob::new(entry)
        .err()
        .map(|e| format!("Not a valid pattern: {}", e.kind()))
}

/// A picked folder as a list entry: `~` and the path below it under `home`, the absolute path
/// elsewhere; `None` when the path is not text TOML can hold.
pub(crate) fn written_folder(path: &Path, home: Option<&Path>) -> Option<String> {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => Some("~".to_string()),
        Some(rest) => rest.to_str().map(|rest| format!("~/{rest}")),
        None => path.to_str().map(str::to_string),
    }
}

/// A Folders entry as the launcher shows paths: `~/…` under `home`, `iCloud Drive › …` in
/// iCloud Drive on macOS, else as written.
fn shown_folder(entry: &str, home: Option<&Path>) -> String {
    let Some(home) = home else {
        return entry.to_string();
    };
    let path = expanded(entry, home);
    if let Some(rest) = in_icloud_drive(&path, home) {
        return std::iter::once(ICLOUD_DRIVE_SHOWN.to_string())
            .chain(rest.iter().map(|name| name.to_string_lossy().into_owned()))
            .collect::<Vec<_>>()
            .join(" › ");
    }
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => entry.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{folder_icon, pattern_error, shown_folder, written_folder};

    const HOME: &str = "/Users/u";

    #[test]
    fn a_folder_under_home_is_written_with_a_tilde() {
        let home = Some(Path::new(HOME));
        assert_eq!(written_folder(Path::new(HOME), home).as_deref(), Some("~"));
        assert_eq!(
            written_folder(Path::new("/Users/u/Projects/a"), home).as_deref(),
            Some("~/Projects/a")
        );
        assert_eq!(
            written_folder(Path::new("/Users/uu/x"), home).as_deref(),
            Some("/Users/uu/x")
        );
        assert_eq!(
            written_folder(Path::new("/srv/data"), None).as_deref(),
            Some("/srv/data")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_text_is_not_written() {
        use std::os::unix::ffi::OsStrExt as _;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/srv/\xff"));
        assert_eq!(written_folder(path, Some(Path::new(HOME))), None);
    }

    #[test]
    fn folders_are_shown_as_the_launcher_shows_paths() {
        let home = Some(Path::new(HOME));
        assert_eq!(shown_folder("~", home), "~");
        assert_eq!(shown_folder("~/Projects", home), "~/Projects");
        assert_eq!(shown_folder("/Users/u/Projects", home), "~/Projects");
        assert_eq!(shown_folder("/srv/data", home), "/srv/data");
        assert_eq!(shown_folder("~/Projects", None), "~/Projects");
        let drive = "~/Library/Mobile Documents/com~apple~CloudDocs/Work/Notes";
        let expected = if cfg!(target_os = "macos") {
            "iCloud Drive › Work › Notes"
        } else {
            "~/Library/Mobile Documents/com~apple~CloudDocs/Work/Notes"
        };
        assert_eq!(shown_folder(drive, home), expected);
    }

    #[test]
    fn a_pattern_is_checked_as_a_glob_and_a_path_is_not() {
        assert_eq!(pattern_error("*.iso"), None);
        assert_eq!(pattern_error("node_modules"), None);
        assert_eq!(pattern_error("~/[old"), None);
        assert_eq!(pattern_error("/srv/[old"), None);
        let refused = pattern_error("[a").expect("an unclosed class does not parse");
        assert!(refused.starts_with("Not a valid pattern: "), "{refused}");
    }

    #[test]
    fn folders_have_a_house_a_cloud_or_a_folder() {
        let home = Some(Path::new(HOME));
        assert_eq!(folder_icon("~", home), "house");
        assert_eq!(folder_icon("/Users/u", home), "house");
        assert_eq!(folder_icon("~/Projects", home), "folder");
        assert_eq!(folder_icon("/srv", home), "folder");
        assert_eq!(folder_icon("~", None), "house");
        let cloud = if cfg!(target_os = "macos") {
            "cloud"
        } else {
            "folder"
        };
        let drive = "~/Library/Mobile Documents/com~apple~CloudDocs";
        assert_eq!(folder_icon(drive, home), cloud);
        assert_eq!(folder_icon(&format!("{drive}/Work"), home), cloud);
    }
}
