//! Ids, titles and URIs of files: whatever bytes a path holds, the id is valid and the text
//! is printable.

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use tomakast_core::{ItemId, is_hidden_char};

use crate::icloud::CloudRoot;

/// The provider id of the module.
pub const PROVIDER: &str = "files";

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
pub fn item_id(path: &Path) -> ItemId {
    let digest = Md5::digest(path_bytes(path));
    ItemId::new(PROVIDER, &format!("{digest:x}"))
}

/// A name as text: invalid UTF-8 and control or format characters (newline, bidi overrides)
/// become U+FFFD.
pub fn display_name(name: &OsStr) -> String {
    name.to_string_lossy()
        .chars()
        .map(|c| if is_hidden_char(c) { '\u{fffd}' } else { c })
        .collect()
}

/// A text in composed form (NFC), so a name written as `e` + U+0301 reads as `\u{e9}`. Text that
/// is ASCII or already composed is borrowed.
pub(crate) fn composed(text: &str) -> Cow<'_, str> {
    use unicode_normalization::{IsNormalized, UnicodeNormalization, is_nfc_quick};
    if text.is_ascii() || is_nfc_quick(text.chars()) == IsNormalized::Yes {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(text.nfc().collect())
    }
}

/// The folder a path lies in, as text: `~/x/y` under `home`, the absolute path elsewhere.
pub fn display_parent(path: &Path, home: &Path) -> String {
    let Some(parent) = path.parent() else {
        return display_name(path.as_os_str());
    };
    match parent.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", display_name(rest.as_os_str())),
        Err(_) => display_name(parent.as_os_str()),
    }
}

/// A full path as text: `~/docs/fire.txt` under `home`, the absolute path elsewhere.
pub fn display_path(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Ok(rest) => format!("~/{}", display_name(rest.as_os_str())),
        Err(_) => display_name(path.as_os_str()),
    }
}

/// What a shown iCloud path puts between its folders, as Finder does.
const SEP: &str = " › ";

/// Where iCloud Drive itself lies, as Finder's Get Info shows it.
const ICLOUD: &str = "iCloud";

/// What paths are shown from: `~`, and the iCloud folders as Finder names them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    pub home: PathBuf,
    pub cloud: Vec<CloudRoot>,
}

impl Places {
    /// The folder a path lies in, as text: `iCloud Drive › Work` in iCloud (see
    /// [`shown_path`](Self::shown_path)), else as [`display_parent`]. An app's iCloud folder
    /// lies in iCloud Drive; iCloud Drive itself in `iCloud`, never in the hidden folder it
    /// really is in.
    pub fn shown_parent(&self, path: &Path) -> String {
        if let Some(root) = self.cloud.iter().find(|r| r.path == path) {
            return match root.shown.rsplit_once(SEP) {
                Some((up, _)) => up.to_string(),
                None => ICLOUD.to_string(),
            };
        }
        match path.parent() {
            Some(parent) if self.cloud_root(parent).is_some() => self.shown_path(parent),
            _ => display_parent(path, &self.home),
        }
    }

    /// A full path as text: under an iCloud root (the innermost one), its shown name and the
    /// names below it, `iCloud Drive › Obsidian › Notes`; elsewhere as [`display_path`].
    pub fn shown_path(&self, path: &Path) -> String {
        let Some(root) = self.cloud_root(path) else {
            return display_path(path, &self.home);
        };
        let rest = path.strip_prefix(&root.path).unwrap_or(Path::new(""));
        let mut shown = root.shown.clone();
        for name in rest.iter() {
            shown.push_str(SEP);
            shown.push_str(&display_name(name));
        }
        shown
    }

    /// The innermost iCloud root `path` lies in (or is).
    fn cloud_root(&self, path: &Path) -> Option<&CloudRoot> {
        self.cloud
            .iter()
            .filter(|r| path.starts_with(&r.path))
            .max_by_key(|r| r.path.components().count())
    }
}

/// A shown path as a `/` query is matched against: `iCloud Drive/Obsidian/Notes`.
pub fn slashed(shown: &str) -> Cow<'_, str> {
    if shown.contains(SEP) {
        Cow::Owned(shown.replace(SEP, "/"))
    } else {
        Cow::Borrowed(shown)
    }
}

/// `file://` and the path escaped like glib's `g_filename_to_uri` (the form the thumbnail
/// cache hashes): letters, digits and `-_.!~*'()/:@&=+$,` stay, every other byte is `%XX`.
pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &byte in path_bytes(path).iter() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')'
            | b'/'
            | b':'
            | b'@'
            | b'&'
            | b'='
            | b'+'
            | b'$'
            | b',' => uri.push(byte as char),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn item_id_is_stable_and_valid() {
        let a = item_id(Path::new("/home/u/a.txt"));
        assert_eq!(a, item_id(Path::new("/home/u/a.txt")));
        assert_ne!(a, item_id(Path::new("/home/u/b.txt")));
        assert!(a.is_valid());
        assert_eq!(a.as_str().len(), 38);
        assert!(a.as_str().starts_with("files/"));
    }

    #[test]
    fn id_and_title_of_hostile_names() {
        let long = PathBuf::from(format!("/home/u/{}", "x".repeat(300)));
        assert!(item_id(&long).is_valid());
        assert_eq!(item_id(&long).as_str().len(), 38);

        let nasty = ["a\nb", "a\u{202e}txt.exe"];
        for n in nasty {
            let p = Path::new("/home/u").join(n);
            assert!(item_id(&p).is_valid());
            let shown = display_name(OsStr::new(n));
            assert!(!shown.chars().any(is_hidden_char), "{shown:?}");
            assert!(shown.contains('\u{fffd}'));
        }

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let raw = OsStr::from_bytes(b"caf\xe9\xff.txt");
            let p = Path::new("/home/u").join(raw);
            assert!(item_id(&p).is_valid());
            let shown = display_name(raw);
            assert!(shown.starts_with("caf"));
            assert!(!shown.chars().any(is_hidden_char));
            assert!(shown.contains('\u{fffd}'));
            // The id follows the real bytes, not the lossy text.
            let other = Path::new("/home/u").join(OsStr::from_bytes(b"caf\xe8\xff.txt"));
            assert_ne!(item_id(&p), item_id(&other));
        }
    }

    const DRIVE: &str = "/U/Library/Mobile Documents/com~apple~CloudDocs";
    const OBSIDIAN: &str = "/U/Library/Mobile Documents/iCloud~md~obsidian/Documents";

    fn places() -> Places {
        Places {
            home: PathBuf::from("/U"),
            cloud: vec![
                CloudRoot {
                    path: PathBuf::from(DRIVE),
                    shown: "iCloud Drive".into(),
                },
                CloudRoot {
                    path: PathBuf::from(OBSIDIAN),
                    shown: "iCloud Drive › Obsidian".into(),
                },
            ],
        }
    }

    /// How a path is shown: `~` under home, Finder's `iCloud Drive › …` in a cloud root (the
    /// longest root wins), and as without the roots anywhere else.
    #[test]
    fn shown_paths() {
        let home = Path::new("/home/u");
        let p = places();
        let mut nested = places();
        nested.cloud.push(CloudRoot {
            path: Path::new(DRIVE).join("Work"),
            shown: "iCloud Drive › Work Folder".into(),
        });
        let drive = |rel: &str| Path::new(DRIVE).join(rel);
        let obsidian = |rel: &str| Path::new(OBSIDIAN).join(rel);
        // (case, shown, expected)
        let cases = [
            (
                "parent under home",
                display_parent(Path::new("/home/u/x/y/f.txt"), home),
                "~/x/y",
            ),
            (
                "parent is home",
                display_parent(Path::new("/home/u/f.txt"), home),
                "~",
            ),
            (
                "parent outside home",
                display_parent(Path::new("/data/z/f.txt"), home),
                "/data/z",
            ),
            (
                "parent is /",
                display_parent(Path::new("/f.txt"), home),
                "/",
            ),
            (
                "path under home",
                display_path(Path::new("/home/u/x/f.txt"), home),
                "~/x/f.txt",
            ),
            (
                "path is home",
                display_path(Path::new("/home/u"), home),
                "~",
            ),
            (
                "path outside home",
                display_path(Path::new("/data/f.txt"), home),
                "/data/f.txt",
            ),
            (
                "path with a newline",
                display_path(Path::new("/home/u/a\nb"), home),
                "~/a\u{fffd}b",
            ),
            (
                "Drive file's parent",
                p.shown_parent(&drive("Work/a.pdf")),
                "iCloud Drive › Work",
            ),
            (
                "Drive file",
                p.shown_path(&drive("Work/a.pdf")),
                "iCloud Drive › Work › a.pdf",
            ),
            (
                "Drive top-level file's parent",
                p.shown_parent(&drive("b.txt")),
                "iCloud Drive",
            ),
            // The root itself reads as its shown name, and lies in iCloud (Finder's "Where"),
            // not in the folder it really is in.
            ("Drive root", p.shown_path(Path::new(DRIVE)), "iCloud Drive"),
            (
                "Drive root's parent",
                p.shown_parent(Path::new(DRIVE)),
                "iCloud",
            ),
            // Names are made printable, as everywhere.
            (
                "Drive parent with a newline",
                p.shown_parent(&drive("a\nb/c.txt")),
                "iCloud Drive › a\u{fffd}b",
            ),
            (
                "container file's parent",
                p.shown_parent(&obsidian("Notes/x.md")),
                "iCloud Drive › Obsidian › Notes",
            ),
            (
                "container file",
                p.shown_path(&obsidian("Notes/x.md")),
                "iCloud Drive › Obsidian › Notes › x.md",
            ),
            (
                "container root",
                p.shown_path(Path::new(OBSIDIAN)),
                "iCloud Drive › Obsidian",
            ),
            // A container's folder lies in iCloud Drive, as Finder shows it.
            (
                "container root's parent",
                p.shown_parent(Path::new(OBSIDIAN)),
                "iCloud Drive",
            ),
            (
                "the longest root wins",
                nested.shown_parent(&drive("Work/a.pdf")),
                "iCloud Drive › Work Folder",
            ),
        ];
        for (case, shown, want) in cases {
            assert_eq!(shown, want, "{case}");
        }
        // Outside the cloud roots a path reads as without them, a sibling whose name only
        // starts like a root's included.
        for path in [
            "/U/docs/fire.txt",
            "/U/fire.txt",
            "/U/Library/Mobile Documents/iCloud~other/Documents/c",
            "/data/z/f.txt",
            "/U",
            "/U/Library/Mobile Documents/com~apple~CloudDocsX/a.txt",
        ] {
            let path = Path::new(path);
            assert_eq!(
                p.shown_parent(path),
                display_parent(path, &p.home),
                "{path:?}"
            );
            assert_eq!(p.shown_path(path), display_path(path, &p.home), "{path:?}");
        }
    }

    #[test]
    fn file_uri_matches_glib() {
        for (path, uri) in [
            (
                "/home/u/Screenshot (1).png",
                "file:///home/u/Screenshot%20(1).png",
            ),
            ("/a/a+b,c.jpg", "file:///a/a+b,c.jpg"),
            ("/a/x;y#z?.txt", "file:///a/x%3By%23z%3F.txt"),
            ("/a/100%.txt", "file:///a/100%25.txt"),
            ("/a/é", "file:///a/%C3%A9"),
        ] {
            assert_eq!(file_uri(Path::new(path)), uri);
        }
    }
}
