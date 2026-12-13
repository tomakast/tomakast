//! Writing single keys, lists of strings and the `[hotkeys]` table back into `config.toml`,
//! keeping the user's comments, order and layout.

use std::io::Write as _;
use std::path::Path;

use anyhow::Context as _;
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, Value, value};

use crate::index::ItemId;
use crate::settings::{Hotkey, Settings};

/// `text` with every `[hotkeys]` entry of `item` removed (keys compared as parsed hotkeys,
/// values as item ids), then `"<hotkey>" = "<item>"` appended for `Some`. Errors when `text`
/// is not valid settings: a broken file is never rewritten.
pub fn set_item_hotkey(
    text: &str,
    item: &ItemId,
    hotkey: Option<&Hotkey>,
) -> anyhow::Result<String> {
    Settings::parse(text)?;
    let mut doc: DocumentMut = text.parse().context("invalid TOML")?;
    if !doc.contains_key("hotkeys") {
        let mut table = Table::new();
        table.set_implicit(false);
        doc.insert("hotkeys", Item::Table(table));
    }
    let table = doc["hotkeys"]
        .as_table_like_mut()
        .context("[hotkeys] is not a table")?;
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    let stale: Vec<String> = table
        .iter()
        .filter(|(_, v)| v.as_str().and_then(ItemId::parse).as_ref() == Some(item))
        .map(|(k, _)| k.to_string())
        .collect();
    // The comment lines above a key belong to the key: moved to the next entry kept, so
    // removing the entry does not take the user's comments with it.
    let mut carried = String::new();
    for key in &keys {
        let prefix = table
            .key(key)
            .and_then(|k| k.leaf_decor().prefix())
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .to_string();
        if stale.contains(key) {
            carried.push_str(&prefix);
            table.remove(key);
        } else if !carried.is_empty() {
            if let Some(mut k) = table.key_mut(key) {
                k.leaf_decor_mut().set_prefix(format!("{carried}{prefix}"));
            }
            carried.clear();
        }
    }
    if let Some(hotkey) = hotkey {
        let key = hotkey.to_string();
        table.insert(&key, value(item.as_str()));
        if !carried.is_empty()
            && let Some(mut k) = table.key_mut(&key)
        {
            k.leaf_decor_mut().set_prefix(std::mem::take(&mut carried));
        }
    }
    // Nothing left to carry the comments: they stay right under the table's header.
    let comments: String = carried
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('#'))
        .map(|line| format!("\n{line}"))
        .collect();
    if !comments.is_empty()
        && let Some(table) = doc["hotkeys"].as_table_mut()
    {
        let suffix = table
            .decor()
            .suffix()
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string();
        table.decor_mut().set_suffix(format!("{suffix}{comments}"));
    }
    Ok(doc.to_string())
}

/// `text` with the key at `path` (one or more segments: a built-in key, an unrecognized one)
/// set to `value`, or removed for `None`. Only that key changes: the file's comments, order
/// and layout stay, and a key is edited in the form the user wrote it (header, dotted or
/// inline). The comment lines above a removed key go to the next key. A table a removal
/// leaves with no keys and no comments is removed; a table the edit creates is a plain
/// `[a]` header. Errors when `text`, or the result, is not valid settings: a broken file is
/// never rewritten and a broken one is never produced.
pub fn set_key(text: &str, path: &[&str], value: Option<Value>) -> anyhow::Result<String> {
    anyhow::ensure!(!path.is_empty(), "no key to set");
    Settings::parse(text)?;
    let mut doc: DocumentMut = text.parse().context("invalid TOML")?;
    let (left_over, _) = edit_in(doc.as_table_mut(), path, value)?;
    if !left_over.is_empty() {
        let trailing = doc.trailing().as_str().unwrap_or_default().to_string();
        doc.set_trailing(format!("{trailing}{}", comment_lines(&left_over)));
    }
    let out = doc.to_string();
    Settings::parse(&out).context("the edit would make config.toml invalid")?;
    Ok(out)
}

/// A change to a list of strings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListEdit<'a> {
    /// Appends the entry, unless the list has it.
    Add(&'a str),
    /// Removes every entry of this text.
    Remove(&'a str),
    /// Moves the first `entry` to just before the first `anchor`.
    MoveBefore { entry: &'a str, anchor: &'a str },
    /// Moves the first `entry` to just after the first `anchor`.
    MoveAfter { entry: &'a str, anchor: &'a str },
}

/// `text` with `edit` applied to the list of strings at `path`. A list the file holds is
/// changed in place, in the form the user wrote it: the other entries and the comments
/// between them stay. In a list of several lines an added entry gets a line of its own at
/// the end; a removed one takes its line (and the comment on it) away, and the comment lines
/// above it stay. When the file holds no list of strings there (none, or another kind of
/// value), `default` is the list in effect: the edit applies to it and the result is
/// written, so removing the last entry writes an empty list rather than the default again.
/// A moved entry takes along the comment on its line and the comment lines directly above it.
/// An edit that changes nothing (adding an entry the list has, removing one it lacks, moving
/// a missing entry or one already there) leaves `text` as it is. Errors as [`set_key`] does.
pub fn edit_list(
    text: &str,
    path: &[&str],
    edit: ListEdit<'_>,
    default: &[String],
) -> anyhow::Result<String> {
    anyhow::ensure!(!path.is_empty(), "no key to set");
    Settings::parse(text)?;
    let mut doc: DocumentMut = text.parse().context("invalid TOML")?;
    let array = list_at(doc.as_table_mut(), path);
    let Some(array) = array else {
        let mut list: Vec<&str> = default.iter().map(String::as_str).collect();
        if !edit_strings(&mut list, edit) {
            return Ok(text.to_string());
        }
        return set_key(text, path, Some(Value::Array(list.into_iter().collect())));
    };
    if !edit_array(array, edit) {
        return Ok(text.to_string());
    }
    let out = doc.to_string();
    Settings::parse(&out).context("the edit would make config.toml invalid")?;
    Ok(out)
}

/// The list of strings at `path` below `table`, if there is one.
fn list_at<'a>(table: &'a mut dyn TableLike, path: &[&str]) -> Option<&'a mut Array> {
    let (first, rest) = path.split_first()?;
    let item = table.get_mut(first)?;
    if rest.is_empty() {
        item.as_array_mut()
            .filter(|array| array.iter().all(Value::is_str))
    } else {
        list_at(item.as_table_like_mut()?, rest)
    }
}

/// Applies `edit` to `list`; `false` when it changes nothing.
fn edit_strings<'a>(list: &mut Vec<&'a str>, edit: ListEdit<'a>) -> bool {
    match edit {
        ListEdit::Add(entry) if list.contains(&entry) => false,
        ListEdit::Add(entry) => {
            list.push(entry);
            true
        }
        ListEdit::Remove(entry) => {
            let before = list.len();
            list.retain(|e| *e != entry);
            list.len() != before
        }
        ListEdit::MoveBefore { .. } | ListEdit::MoveAfter { .. } => {
            let Some(order) = moved_order(list.len(), |e| list.iter().position(|x| *x == e), edit)
            else {
                return false;
            };
            *list = order.into_iter().map(|i| list[i]).collect();
            true
        }
    }
}

/// The new order (indices into the old one) after a move edit, `None` when it changes
/// nothing: an entry or anchor missing, the same one, or the entry already in place.
fn moved_order(
    len: usize,
    find: impl Fn(&str) -> Option<usize>,
    edit: ListEdit<'_>,
) -> Option<Vec<usize>> {
    let (entry, anchor, after) = match edit {
        ListEdit::MoveBefore { entry, anchor } => (entry, anchor, false),
        ListEdit::MoveAfter { entry, anchor } => (entry, anchor, true),
        ListEdit::Add(_) | ListEdit::Remove(_) => return None,
    };
    let (from, to) = (find(entry)?, find(anchor)?);
    if from == to {
        return None;
    }
    let mut order: Vec<usize> = (0..len).filter(|&i| i != from).collect();
    let at = order.iter().position(|&i| i == to)? + usize::from(after);
    order.insert(at, from);
    (order.iter().copied().ne(0..len)).then_some(order)
}

/// Splits decor text at its first line break: what ends the previous entry's line (its
/// comment), and the rest (comment lines above the next entry, its indent).
fn split_line(text: &str) -> (String, String) {
    match text.split_once('\n') {
        Some((head, rest)) => (head.to_string(), format!("\n{rest}")),
        None => (String::new(), text.to_string()),
    }
}

/// Reorders the entries of a list of several lines. An entry takes along the comment on its
/// line and the own-line comments directly above it; the line breaks, indents and what
/// closes the list stay where they are. Needs the trailing comma [`with_trailing_comma`]
/// gives.
fn reorder_lines(array: &mut Array, order: &[usize]) {
    let n = array.len();
    let values: Vec<Value> = array.iter().cloned().collect();
    // Per entry: the comment lines above it (between its line break and its indent), and per
    // slot the indent; `heads[i]` is the comment after entry i on its line.
    let mut heads = Vec::with_capacity(n + 1);
    let mut aboves: Vec<Option<String>> = Vec::with_capacity(n);
    let mut indents = Vec::with_capacity(n);
    let mut breaks = Vec::with_capacity(n);
    let mut lead = String::new();
    for (i, value) in values.iter().enumerate() {
        let (head, rest) = split_line(&raw_text(value.decor().prefix()));
        if i == 0 {
            lead = head;
        } else {
            heads.push(head);
        }
        let (above, indent, broken) = match rest.strip_prefix('\n') {
            Some(inner) => match inner.rsplit_once('\n') {
                Some((above, indent)) => (Some(above.to_string()), indent.to_string(), true),
                None => (None, inner.to_string(), true),
            },
            None => (None, rest, false),
        };
        aboves.push(above);
        indents.push(indent);
        breaks.push(broken);
    }
    let (head, end) = split_line(&raw_text(Some(array.trailing())));
    heads.push(head);
    for (slot, &from) in order.iter().enumerate() {
        let mut prefix = if slot == 0 {
            lead.clone()
        } else {
            heads[order[slot - 1]].clone()
        };
        match &aboves[from] {
            Some(above) => prefix.push_str(&format!("\n{above}\n")),
            None if breaks[slot] => prefix.push('\n'),
            None => {}
        }
        prefix.push_str(&indents[slot]);
        let mut value = values[from].clone();
        value.decor_mut().set_prefix(prefix);
        if let Some(target) = array.get_mut(slot) {
            *target = value;
        }
    }
    array.set_trailing(format!("{}{end}", heads[order[n - 1]]));
}

/// Applies `edit` to `array` (strings only) in place; `false` when it changes nothing. A list
/// on one line stays on one line, spaced as the editor spaces it.
fn edit_array(array: &mut Array, edit: ListEdit<'_>) -> bool {
    let has = |array: &Array, entry: &str| array.iter().any(|v| v.as_str() == Some(entry));
    let find = |array: &Array, entry: &str| array.iter().position(|v| v.as_str() == Some(entry));
    let (ListEdit::Add(entry) | ListEdit::Remove(entry)) = edit else {
        let Some(order) = moved_order(array.len(), |e| find(array, e), edit) else {
            return false;
        };
        if is_multiline(array) {
            with_trailing_comma(array);
            reorder_lines(array, &order);
        } else {
            let values: Vec<Value> = array.iter().cloned().collect();
            array.clear();
            array.extend(order.into_iter().map(|i| values[i].clone()));
            array.fmt();
        }
        return true;
    };
    if has(array, entry) == matches!(edit, ListEdit::Add(_)) {
        return false;
    }
    if !is_multiline(array) {
        match edit {
            ListEdit::Add(entry) => array.push(entry),
            ListEdit::Remove(entry) => array.retain(|v| v.as_str() != Some(entry)),
            ListEdit::MoveBefore { .. } | ListEdit::MoveAfter { .. } => unreachable!("moved above"),
        }
        array.fmt();
        return true;
    }
    with_trailing_comma(array);
    match edit {
        ListEdit::Add(entry) => add_line(array, entry),
        ListEdit::Remove(entry) => {
            let at = |array: &Array| array.iter().position(|v| v.as_str() == Some(entry));
            while let Some(ix) = at(array) {
                remove_line(array, ix);
            }
        }
        ListEdit::MoveBefore { .. } | ListEdit::MoveAfter { .. } => unreachable!("moved above"),
    }
    true
}

/// Whether the list spreads over several lines.
fn is_multiline(array: &Array) -> bool {
    array
        .iter()
        .flat_map(|v| [v.decor().prefix(), v.decor().suffix()])
        .chain([Some(array.trailing())])
        .flatten()
        .any(|raw| raw.as_str().is_some_and(|s| s.contains('\n')))
}

/// The decor text of `raw`, or none.
fn raw_text(raw: Option<&toml_edit::RawString>) -> String {
    raw.and_then(|r| r.as_str()).unwrap_or("").to_string()
}

/// Gives a list of several lines a comma after its last entry, so what follows that entry
/// on its line (a comment) is the list's trailing text, as after every other entry it is the
/// next entry's prefix.
fn with_trailing_comma(array: &mut Array) {
    if array.trailing_comma() || array.is_empty() {
        return;
    }
    let last = array.len() - 1;
    let Some(value) = array.get_mut(last) else {
        return;
    };
    let suffix = raw_text(value.decor().suffix());
    value.decor_mut().set_suffix("");
    let trailing = raw_text(Some(array.trailing()));
    array.set_trailing(format!("{suffix}{trailing}"));
    array.set_trailing_comma(true);
}

/// Appends `entry` on a line of its own, indented as the last entry, after any comment lines
/// at the end of the list.
fn add_line(array: &mut Array, entry: &str) {
    let indent = array
        .iter()
        .last()
        .map(|v| raw_text(v.decor().prefix()))
        .and_then(|prefix| {
            prefix
                .rsplit_once('\n')
                .map(|(_, indent)| indent.to_string())
        })
        .unwrap_or_else(|| "  ".to_string());
    let trailing = raw_text(Some(array.trailing()));
    let (before, closing) = match trailing.rsplit_once('\n') {
        Some((before, closing)) => (format!("{before}\n"), closing.to_string()),
        None => (format!("{trailing}\n"), String::new()),
    };
    let mut value = Value::from(entry);
    value.decor_mut().set_prefix(format!("{before}{indent}"));
    value.decor_mut().set_suffix("");
    array.push_formatted(value);
    array.set_trailing(format!("\n{closing}"));
    array.set_trailing_comma(true);
}

/// Removes entry `ix`. An entry that starts its line takes the line away, with the comment
/// on it; the comment lines above it stay, above the entry that follows. An entry that shares
/// its line with others leaves the line, and its comment, to them. A list left with nothing
/// but spaces in it is written `[]`.
fn remove_line(array: &mut Array, ix: usize) {
    let prefix = raw_text(array.get(ix).and_then(|v| v.decor().prefix()));
    let followed = array.get(ix + 1).is_some();
    let next = match array.get(ix + 1) {
        Some(v) => raw_text(v.decor().prefix()),
        None => raw_text(Some(array.trailing())),
    };
    let rest = next.trim_start_matches([' ', '\t']);
    let joined = match (prefix.rsplit_once('\n'), next.split_once('\n')) {
        // The entry starts its line and ends it: up to that line, then from the next one.
        (Some((kept, _)), Some((_, after))) => format!("{kept}\n{after}"),
        // It starts its line, and an entry (or the list's end) follows on it.
        (Some(_), None) => format!("{prefix}{rest}"),
        // It follows another entry (or the list's start) on its line: what is left of the
        // line goes on after that one.
        (None, _) if rest.starts_with('#') => format!(" {rest}"),
        (None, _) if rest.starts_with('\n') || !followed => rest.to_string(),
        (None, _) => format!("{prefix}{rest}"),
    };
    array.remove(ix);
    if let Some(v) = array.get_mut(ix) {
        v.decor_mut().set_prefix(joined);
    } else if array.is_empty() && joined.trim().is_empty() {
        array.set_trailing("");
        array.set_trailing_comma(false);
    } else {
        array.set_trailing(joined);
    }
}

/// `text` with the keys that moved in the schema at their new place, or `None` when it has
/// none (or does not parse, which is left for the user to fix). Today: the calculator's
/// `[plugins.calc] timezone` is `[location] timezone`; kept when that is not set yet, dropped
/// when it is.
pub fn migrate(text: &str) -> Option<String> {
    let file: toml::Table = text.parse().ok()?;
    let old = file
        .get("plugins")
        .and_then(|p| p.get("calc"))
        .and_then(|c| c.get("timezone"))?;
    let set = file
        .get("location")
        .and_then(|l| l.get("timezone"))
        .is_some();
    let mut out = text.to_string();
    if let (false, toml::Value::String(zone)) = (set, old)
        && !zone.trim().is_empty()
    {
        out = set_key(
            &out,
            &["location", "timezone"],
            Some(Value::from(zone.trim())),
        )
        .ok()?;
    }
    set_key(&out, &["plugins", "calc", "timezone"], None).ok()
}

/// `text` with `key` of `[plugins.<plugin>]` set to `value`, or removed for `None`. A new
/// table is written as a `[plugins.<plugin>]` header.
pub fn set_plugin_preference(
    text: &str,
    plugin: &str,
    key: &str,
    value: Option<Value>,
) -> anyhow::Result<String> {
    set_key(text, &["plugins", plugin, key], value)
}

/// `text` with `plugin` turned on or off in `[enabled_plugins]`: off writes `<plugin> = false`,
/// on removes the entry (and the table once it is empty), since a plugin is on unless the
/// table turns it off.
pub fn set_plugin_enabled(text: &str, plugin: &str, on: bool) -> anyhow::Result<String> {
    let value = (!on).then(|| Value::from(false));
    set_key(
        text,
        &[crate::settings_schema::ENABLED_PLUGINS, plugin],
        value,
    )
}

/// `text` without the `[plugins.<plugin>]` table (and the comment lines above its header).
pub fn remove_plugin_table(text: &str, plugin: &str) -> anyhow::Result<String> {
    set_key(text, &["plugins", plugin], None)
}

/// Sets or removes the key at `path` below `table`. Returns the comment lines of a removed
/// key that no key below `table` could take, and whether a key was actually removed (only
/// then are emptied tables pruned: a no-op leaves the user's empty tables alone).
fn edit_in(
    table: &mut dyn TableLike,
    path: &[&str],
    value: Option<Value>,
) -> anyhow::Result<(String, bool)> {
    let Some((&key, rest)) = path.split_first() else {
        return Ok((String::new(), false));
    };
    if rest.is_empty() {
        return Ok(match value {
            Some(value) => {
                set_leaf(table, key, value);
                (String::new(), false)
            }
            None => {
                let existed = table.contains_key(key);
                (remove_leaf(table, key), existed)
            }
        });
    }
    if !table.contains_key(key) {
        if value.is_none() {
            return Ok((String::new(), false));
        }
        let mut created = Table::new();
        // `[a.b]` is one header: `a` itself prints none.
        created.set_implicit(rest.len() > 1);
        table.insert(key, Item::Table(created));
    }
    let child = table.get_mut(key).context("the key vanished")?;
    let inner = child
        .as_table_like_mut()
        .with_context(|| format!("`{key}` is not a table"))?;
    let (mut left_over, removed) = edit_in(inner, rest, value)?;
    if let Item::Table(t) = child
        && !left_over.is_empty()
    {
        let suffix = t.decor().suffix().and_then(|s| s.as_str()).unwrap_or("");
        let suffix = format!("{suffix}{}", comment_lines(&left_over));
        t.decor_mut().set_suffix(suffix);
        left_over.clear();
    }
    if removed && is_empty_without_comments(child) {
        table.remove(key);
    }
    Ok((left_over, removed))
}

fn set_leaf(table: &mut dyn TableLike, key: &str, value: Value) {
    match table.get_mut(key) {
        Some(Item::Value(old)) => {
            // The value changes; its spacing and the comment after it stay.
            let decor = old.decor().clone();
            *old = value;
            *old.decor_mut() = decor;
        }
        _ => {
            table.insert(key, Item::Value(value));
        }
    }
}

/// Removes `key`. The comment lines above it move to the key after it; returned when there
/// is none.
fn remove_leaf(table: &mut dyn TableLike, key: &str) -> String {
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    let Some(at) = keys.iter().position(|k| k == key) else {
        return String::new();
    };
    let prefix = table
        .key(key)
        .and_then(|k| k.leaf_decor().prefix())
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    table.remove(key);
    if let Some(next) = keys.get(at + 1)
        && let Some(mut k) = table.key_mut(next)
    {
        let own = k
            .leaf_decor()
            .prefix()
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .to_string();
        k.leaf_decor_mut().set_prefix(format!("{prefix}{own}"));
        return String::new();
    }
    prefix
}

/// The comment lines of `text`, each after a line break (to follow a table header).
fn comment_lines(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| line.starts_with('#'))
        .map(|line| format!("\n{line}"))
        .collect()
}

/// Whether `item` is a table with no keys and no comment in its header's lines.
fn is_empty_without_comments(item: &Item) -> bool {
    let has_comment = |decor: &toml_edit::Decor| {
        [decor.prefix(), decor.suffix()]
            .into_iter()
            .flatten()
            .any(|part| part.as_str().is_some_and(|s| s.contains('#')))
    };
    match item {
        Item::Table(t) => t.is_empty() && !has_comment(t.decor()),
        Item::Value(Value::InlineTable(t)) => t.is_empty() && !has_comment(t.decor()),
        _ => false,
    }
}

/// Writes `text` to `path` atomically: a temp file in the target's directory, then a rename.
/// A symlinked `path` is resolved first, so the link survives. A missing file is created,
/// readable by the owner only.
pub fn write_config(path: &Path, text: &str) -> anyhow::Result<()> {
    let target = match std::fs::canonicalize(path) {
        Ok(target) => target,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => path.to_path_buf(),
        Err(e) => return Err(e).with_context(|| format!("resolving {}", path.display())),
    };
    let dir = target
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let tmp = dir.join(format!(".config.toml.tmp-{}", std::process::id()));
    // Private from its creation (it may hold calendar links) until it takes the target's
    // mode; a leftover one is removed first, as the mode applies only to a new file.
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(&tmp)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .with_context(|| format!("writing {}", tmp.display()))?;
    if let Ok(meta) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, &target)
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
        .with_context(|| format!("replacing {}", target.display()))
}

/// Makes sure the config file exists, creating its folders and an empty file when it is
/// missing. `Ok(true)` when it was created, `Ok(false)` when it was already there; an existing
/// file is never touched.
pub fn ensure_config_file(path: &Path) -> std::io::Result<bool> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}
