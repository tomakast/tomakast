//! Pins: what the `pins` list of `config.toml` holds, and the id a file has as an item.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};

use crate::index::{Action, ItemId, is_valid_id};
use crate::settings::Settings;
use crate::settings_edit::{ListEdit, edit_list, set_item_hotkey, write_config};

/// The `pins` key of `config.toml`.
pub const PINS_KEY: &[&str] = &["pins"];

/// The ids of the Pin, Unpin, Move Up and Move Down actions a module gives its own items (the
/// files module's files and folders). `\u{1}` keeps them apart from the ids modules choose.
pub const PIN_ACTION: &str = "\u{1}pin";
pub const UNPIN_ACTION: &str = "\u{1}unpin";
pub const PIN_UP_ACTION: &str = "\u{1}pin-up";
pub const PIN_DOWN_ACTION: &str = "\u{1}pin-down";

/// The prefix of a file entry: `file:/abs/path` or `file:~/path`.
const FILE_PREFIX: &str = "file:";

/// Whether `entry`, as written in the file, pins a file.
pub fn is_file_entry(entry: &str) -> bool {
    entry.starts_with(FILE_PREFIX)
}

/// Keeps of `actions` a Move Up or Move Down only where it moves the pin at `position` among
/// `count` (`None`: not pinned): none up from the first, none down from the last.
pub fn retain_possible_moves(actions: &mut Vec<Action>, position: Option<usize>, count: usize) {
    actions.retain(|a| match a.id.as_str() {
        PIN_UP_ACTION => position.is_some_and(|p| p > 0),
        PIN_DOWN_ACTION => position.is_some_and(|p| p + 1 < count),
        _ => true,
    });
}

/// One pin: an item by id, or a file by its path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinEntry {
    Item(ItemId),
    /// An absolute path, `~` expanded.
    File(PathBuf),
}

impl PinEntry {
    /// Reads an entry of `pins`, `~` being `home`; `None` when it is neither an item id nor
    /// `file:` plus an absolute or `~/` path.
    pub fn parse(text: &str, home: &Path) -> Option<PinEntry> {
        let Some(path) = text.strip_prefix(FILE_PREFIX) else {
            return (is_valid_id(text) && !text.is_empty())
                .then(|| ItemId::parse(text).map(PinEntry::Item))
                .flatten();
        };
        let path = match path.strip_prefix("~/") {
            Some(rest) if !rest.is_empty() => home.join(rest),
            _ => PathBuf::from(path),
        };
        (path.is_absolute() && path.as_os_str().len() > 1).then_some(PinEntry::File(path))
    }

    /// The entry as written in the file: a path under `home`, or under the folder `home`
    /// resolves to ([`resolve_path`]), as `file:~/…`.
    pub fn to_config(&self, home: &Path) -> String {
        match self {
            PinEntry::Item(id) => id.as_str().to_owned(),
            PinEntry::File(path) => {
                let under = |home: &Path| {
                    path.strip_prefix(home)
                        .ok()
                        .filter(|rest| !rest.as_os_str().is_empty())
                        .map(Path::to_path_buf)
                };
                match under(home).or_else(|| under(&resolve_path(home.to_path_buf()))) {
                    Some(rest) => format!("{FILE_PREFIX}~/{}", rest.display()),
                    None => format!("{FILE_PREFIX}{}", path.display()),
                }
            }
        }
    }

    /// The id of the pinned item; a file's is the one the files module gives it.
    pub fn item_id(&self) -> ItemId {
        match self {
            PinEntry::Item(id) => id.clone(),
            PinEntry::File(path) => file_item_id(&resolve_pin_path(path.clone())),
        }
    }
}

/// The path's raw bytes: exact on Unix, UTF-8 (lossy) elsewhere.
pub fn path_bytes(path: &Path) -> Cow<'_, [u8]> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Cow::Borrowed(path.as_os_str().as_bytes())
    }
    #[cfg(not(unix))]
    {
        match path.to_string_lossy() {
            Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
            Cow::Owned(s) => Cow::Owned(s.into_bytes()),
        }
    }
}

/// `files/<md5 hex of the path's bytes>`: 38 bytes whatever the path is.
pub fn file_item_id(path: &Path) -> ItemId {
    let digest = Md5::digest(path_bytes(path));
    ItemId::new("files", &format!("{digest:x}"))
}

/// On macOS, the path with its symbolic links followed, as given when that fails (it does not
/// exist). Elsewhere as given: on Linux a home reached through a link (`/home` →
/// `/var/home`) must keep the paths other programs use (recent files, shared thumbnails).
pub fn resolve_path(path: PathBuf) -> PathBuf {
    if !cfg!(target_os = "macos") {
        return path;
    }
    std::fs::canonicalize(&path).unwrap_or(path)
}

/// A pinned path as the files module's index holds it: its folder resolved as
/// [`resolve_path`] does, its own name kept. The index lists links as they are, so a pinned
/// link is the link, not its target. A path with no folder or no name is returned as given.
pub fn resolve_pin_path(path: PathBuf) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            resolve_path(parent.to_path_buf()).join(name)
        }
        _ => path,
    }
}

/// Which entries a [`PinEdit::Move`] steps over: all of them, or the file entries only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinScope {
    All,
    Files,
}

/// One change of the `pins` list. The strings are entries as written in the file
/// ([`PinEntry::to_config`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinEdit {
    /// Adds the entry at the end, unless an entry for the same item is there.
    Pin(String),
    /// Removes every entry for the same item (a file's `[hotkeys]` binding goes too).
    Unpin(String),
    /// Moves the entry past its nearest neighbour in `scope`, up (towards the start) or down;
    /// at the end of the list it does nothing. In `Files` scope the two file entries swap
    /// places and the entries between them stay where they are.
    Move {
        entry: String,
        up: bool,
        scope: PinScope,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum PinWriteError {
    /// The launcher was given no `config.toml` to write.
    #[error("there is no config.toml to write the pins to")]
    NoConfigFile,
    /// The file is not valid settings, the entry is not a pin, or the write failed; the file
    /// is left as it is.
    #[error("{0}")]
    Broken(String),
}

impl PinWriteError {
    /// An error that already says what it is about.
    fn broken(e: impl std::fmt::Display) -> PinWriteError {
        PinWriteError::Broken(format!("{e:#}"))
    }

    /// A read or parse error, which does not name the file.
    fn in_config(e: impl std::fmt::Display) -> PinWriteError {
        PinWriteError::Broken(format!("config.toml: {e:#}"))
    }
}

/// Applies `edit` to the `pins` of `config_file` (`~` is `home`) and returns the file's pins
/// as it reads after the write. Nothing is written when the edit changes nothing or the file
/// is not valid.
pub fn edit_pins(
    config_file: &Path,
    home: &Path,
    edit: PinEdit,
) -> Result<Vec<String>, PinWriteError> {
    let text = match std::fs::read_to_string(config_file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(PinWriteError::in_config(e)),
    };
    let current = Settings::parse(&text)
        .map_err(PinWriteError::in_config)?
        .pins;
    let edited = edited_text(&text, &current, home, edit)?;
    if edited == text {
        return Ok(current);
    }
    write_config(config_file, &edited).map_err(PinWriteError::broken)?;
    Ok(Settings::parse(&edited)
        .map_err(PinWriteError::in_config)?
        .pins)
}

fn edited_text(
    text: &str,
    current: &[String],
    home: &Path,
    edit: PinEdit,
) -> Result<String, PinWriteError> {
    let parse = |raw: &str| {
        PinEntry::parse(raw, home)
            .ok_or_else(|| PinWriteError::Broken(format!("{raw:?} is not a pin")))
    };
    let on_list = |list: &[String], id: &ItemId| -> Vec<String> {
        list.iter()
            .filter(|raw| PinEntry::parse(raw, home).is_some_and(|e| e.item_id() == *id))
            .cloned()
            .collect()
    };
    let list = |text: &str, edit: ListEdit<'_>| {
        edit_list(text, PINS_KEY, edit, current).map_err(PinWriteError::broken)
    };
    match edit {
        PinEdit::Pin(raw) => {
            let entry = parse(&raw)?;
            if !on_list(current, &entry.item_id()).is_empty() {
                return Ok(text.to_owned());
            }
            list(text, ListEdit::Add(&entry.to_config(home)))
        }
        PinEdit::Unpin(raw) => {
            let entry = parse(&raw)?;
            let id = entry.item_id();
            let mut out = text.to_owned();
            for same in on_list(current, &id) {
                out = list(&out, ListEdit::Remove(&same))?;
            }
            if matches!(entry, PinEntry::File(_)) {
                out = set_item_hotkey(&out, &id, None).map_err(PinWriteError::broken)?;
            }
            Ok(out)
        }
        PinEdit::Move { entry, up, scope } => {
            let id = parse(&entry)?.item_id();
            let counted = |raw: &str| {
                PinEntry::parse(raw, home).is_some_and(|e| match scope {
                    PinScope::All => true,
                    PinScope::Files => matches!(e, PinEntry::File(_)),
                })
            };
            let ids: Vec<Option<ItemId>> = current
                .iter()
                .map(|raw| PinEntry::parse(raw, home).map(|e| e.item_id()))
                .collect();
            let is_moved = |k: usize| ids[k].as_ref() == Some(&id);
            let Some(i) = (0..current.len()).find(|&k| is_moved(k)) else {
                return Ok(text.to_owned());
            };
            // An item's place is that of its first entry: another spelling of an item, the
            // moved one's too, is no neighbour.
            let first = |k: usize| !ids[..k].contains(&ids[k]);
            let neighbour = |k: &usize| counted(&current[*k]) && first(*k);
            let neighbour = if up {
                (0..i).rev().find(neighbour)
            } else {
                (i + 1..current.len()).find(neighbour)
            };
            let Some(j) = neighbour else {
                return Ok(text.to_owned());
            };
            let other = current[j].as_str();
            // Past the neighbour: before it going up, after it going down. Going down, the
            // item's other spellings before the neighbour go too (the last first, so they keep
            // their order), or the item would stay where it is.
            let mut out = if up {
                list(
                    text,
                    ListEdit::MoveBefore {
                        entry: &current[i],
                        anchor: other,
                    },
                )?
            } else {
                let mut out = text.to_owned();
                for k in (i..j).rev().filter(|&k| is_moved(k)) {
                    let past = ListEdit::MoveAfter {
                        entry: &current[k],
                        anchor: other,
                    };
                    out = list(&out, past)?;
                }
                out
            };
            // A swap: the neighbour takes the place the entry left, unless they were adjacent.
            let behind = if up {
                i.checked_sub(1)
            } else {
                (i + 1..j).find(|&k| !is_moved(k)).or(Some(j))
            };
            if scope == PinScope::Files
                && let Some(k) = behind.filter(|&k| k != j)
            {
                let anchor = current[k].as_str();
                let back = if up {
                    ListEdit::MoveAfter {
                        entry: other,
                        anchor,
                    }
                } else {
                    ListEdit::MoveBefore {
                        entry: other,
                        anchor,
                    }
                };
                out = list(&out, back)?;
            }
            Ok(out)
        }
    }
}
