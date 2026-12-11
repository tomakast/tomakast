//! Pins: what the `pins` list of `config.toml` holds, and the id a file has as an item.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};

use crate::index::{ItemId, is_valid_id};

/// The `pins` key of `config.toml`.
pub const PINS_KEY: &[&str] = &["pins"];

/// The prefix of a file entry: `file:/abs/path` or `file:~/path`.
const FILE_PREFIX: &str = "file:";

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

    /// The entry as written in the file: a path under `home` as `file:~/…`.
    pub fn to_config(&self, home: &Path) -> String {
        match self {
            PinEntry::Item(id) => id.as_str().to_owned(),
            PinEntry::File(path) => match path.strip_prefix(home) {
                Ok(rest) if !rest.as_os_str().is_empty() => {
                    format!("{FILE_PREFIX}~/{}", rest.display())
                }
                _ => format!("{FILE_PREFIX}{}", path.display()),
            },
        }
    }

    /// The id of the pinned item; a file's is the one the files module gives it.
    pub fn item_id(&self) -> ItemId {
        match self {
            PinEntry::Item(id) => id.clone(),
            PinEntry::File(path) => file_item_id(&resolve_path(path.clone())),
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
