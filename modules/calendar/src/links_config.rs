//! Writes `[calendar] links` and `hidden` to the config file, the way the settings window
//! writes: only that key changes, the rest of the file stays as the user wrote it.

use std::path::Path;

use anyhow::Context;
use tomakast_core::Settings;
use tomakast_core::settings_edit::{set_key, write_config};
use toml_edit::{Array, Value};

use crate::fetch::{link_key, normalize_link};

/// The file's text; a missing file is an empty one.
fn read(config_file: &Path) -> anyhow::Result<String> {
    match std::fs::read_to_string(config_file) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", config_file.display())),
    }
}

/// Rewrites `[calendar] links` and `hidden` as `edit` changes them; an empty list removes its
/// key. One write for both, and none when nothing changes. A file that holds links is made
/// private (0600 on Unix): the links are secrets.
fn edit(
    config_file: &Path,
    edit: impl FnOnce(&mut Vec<String>, &mut Vec<String>),
) -> anyhow::Result<()> {
    let mut text = read(config_file)?;
    let calendar = Settings::parse(&text)?.calendar;
    let (mut links, mut hidden) = (calendar.links.clone(), calendar.hidden.clone());
    edit(&mut links, &mut hidden);
    let to_value = |list: &Vec<String>| {
        (!list.is_empty()).then(|| Value::from(list.iter().map(String::as_str).collect::<Array>()))
    };
    let mut changed = false;
    for (key, old, new) in [
        ("links", &calendar.links, &links),
        ("hidden", &calendar.hidden, &hidden),
    ] {
        if old != new {
            text = set_key(&text, &["calendar", key], to_value(new))?;
            changed = true;
        }
    }
    if !changed {
        return Ok(());
    }
    write_config(config_file, &text)?;
    // Only the module's own writes make the file private: a link added by hand keeps the
    // file's mode until the module next writes it.
    #[cfg(unix)]
    if !links.is_empty() {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(config_file, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

/// Adds `link` (already normalized) to `[calendar] links`; one already listed stays alone.
pub fn add_link(config_file: &Path, link: &str) -> anyhow::Result<()> {
    edit(config_file, |links, _| {
        if !links.iter().any(|l| same_link(l, link)) {
            links.push(link.to_owned());
        }
    })
}

/// Removes `link` from `[calendar] links` (with every duplicate of it a hand edit left) and
/// its entry from `hidden`, in one write.
pub fn remove_link(config_file: &Path, link: &str) -> anyhow::Result<()> {
    let key = link_key(link);
    edit(config_file, |links, hidden| {
        links.retain(|l| !same_link(l, link));
        hidden.retain(|k| *k != key);
    })
}

/// Adds `key` to `[calendar] hidden` or takes it out.
pub fn set_hidden(config_file: &Path, key: &str, hidden: bool) -> anyhow::Result<()> {
    edit(config_file, |_, keys| {
        keys.retain(|k| k != key);
        if hidden {
            keys.push(key.to_owned());
        }
    })
}

/// Two entries are one link when they normalize alike (`webcal://` and `https://`).
fn same_link(a: &str, b: &str) -> bool {
    a == b || matches!((normalize_link(a), normalize_link(b)), (Ok(a), Ok(b)) if a == b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_keep_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "# mine\ntheme = \"dark\"\n").unwrap();
        add_link(&file, "https://a.example/x.ics").unwrap();
        add_link(&file, "https://a.example/x.ics").unwrap();
        set_hidden(&file, "abc", true).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# mine\ntheme = \"dark\"\n"), "{text}");
        let calendar = Settings::parse(&text).unwrap().calendar;
        assert_eq!(calendar.links, ["https://a.example/x.ics"]);
        assert_eq!(calendar.hidden, ["abc"]);
        remove_link(&file, "https://a.example/x.ics").unwrap();
        set_hidden(&file, "abc", false).unwrap();
        let calendar = Settings::load(&file).unwrap().calendar;
        assert!(calendar.links.is_empty() && calendar.hidden.is_empty());
    }
}
