//! Writes `[calendar] links` and `hidden` to the config file, the way the settings window
//! writes: only that key changes, the rest of the file stays as the user wrote it.

use std::path::Path;

use anyhow::Context;
use tomakast_core::Settings;
use tomakast_core::settings_edit::{set_key, write_config};
use toml_edit::{Array, Value};

use crate::fetch::normalize_link;

/// The file's text; a missing file is an empty one.
fn read(config_file: &Path) -> anyhow::Result<String> {
    match std::fs::read_to_string(config_file) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", config_file.display())),
    }
}

/// Rewrites `[calendar] <key>` as `edit` changes the list it holds; an empty list removes
/// the key. Nothing is written when the list does not change.
fn edit_list(
    config_file: &Path,
    key: &str,
    edit: impl FnOnce(&mut Vec<String>),
) -> anyhow::Result<()> {
    let text = read(config_file)?;
    let calendar = Settings::parse(&text)?.calendar;
    let old = if key == "links" {
        calendar.links
    } else {
        calendar.hidden
    };
    let mut list = old.clone();
    edit(&mut list);
    if list == old {
        return Ok(());
    }
    let value = (!list.is_empty()).then(|| Value::from(list.into_iter().collect::<Array>()));
    write_config(config_file, &set_key(&text, &["calendar", key], value)?)
}

/// Adds `link` (already normalized) to `[calendar] links`; one already listed stays alone.
pub fn add_link(config_file: &Path, link: &str) -> anyhow::Result<()> {
    edit_list(config_file, "links", |links| {
        if !links.iter().any(|l| same_link(l, link)) {
            links.push(link.to_owned());
        }
    })
}

/// Removes `link` from `[calendar] links`, with every duplicate of it a hand edit left.
pub fn remove_link(config_file: &Path, link: &str) -> anyhow::Result<()> {
    edit_list(config_file, "links", |links| {
        links.retain(|l| !same_link(l, link));
    })
}

/// Adds `key` to `[calendar] hidden` or takes it out.
pub fn set_hidden(config_file: &Path, key: &str, hidden: bool) -> anyhow::Result<()> {
    edit_list(config_file, "hidden", |keys| {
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
