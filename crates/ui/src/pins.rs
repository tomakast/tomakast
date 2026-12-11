//! The launcher's own Pin, Unpin and Move Up/Down entries for indexed items. A module that
//! offers them itself (the files module does) keeps them; the launcher adds nothing then.

use tomakast_core::{
    Action, Hotkey, PIN_ACTION, PIN_DOWN_ACTION, PIN_UP_ACTION, UNPIN_ACTION, is_file_entry,
    retain_possible_moves,
};

const PIN_KEY: &str = "mod+shift+p";

fn action(id: &str, title: &str, shortcut: Option<&str>) -> Action {
    Action {
        id: id.into(),
        title: title.into(),
        shortcut: shortcut.map(Into::into),
    }
}

/// Whether `id` is one of the pin edit actions.
pub(crate) fn is_pin_action(id: &str) -> bool {
    matches!(
        id,
        PIN_ACTION | UNPIN_ACTION | PIN_UP_ACTION | PIN_DOWN_ACTION
    )
}

/// The entries the launcher adds to an item whose own actions are `own`. `entry` is the pin
/// entry of the item (`None`: it cannot be pinned), `position` its place among `count` pins
/// (`None`: not pinned), `hotkey` its item hotkey, which Unpin removes too for a file entry.
pub(crate) fn pin_actions(
    own: &[Action],
    entry: Option<&str>,
    position: Option<usize>,
    count: usize,
    hotkey: Option<&Hotkey>,
) -> Vec<Action> {
    if entry.is_none()
        || own
            .iter()
            .any(|a| a.id == PIN_ACTION || a.id == UNPIN_ACTION)
    {
        return Vec::new();
    }
    let Some(position) = position else {
        return vec![action(PIN_ACTION, "Pin", Some(PIN_KEY))];
    };
    let mut actions = vec![
        action(UNPIN_ACTION, "Unpin", Some(PIN_KEY)),
        action(PIN_UP_ACTION, "Move Up", None),
        action(PIN_DOWN_ACTION, "Move Down", None),
    ];
    retain_possible_moves(&mut actions, Some(position), count);
    retitle_unpin(
        &mut actions,
        hotkey.filter(|_| entry.is_some_and(is_file_entry)),
    );
    actions
}

/// A module's own pin entries on root item at pin `position` among `count`: a move only where
/// it moves the pin, Unpin naming `hotkey`, which it removes too.
pub(crate) fn fit_own(
    own: &mut Vec<Action>,
    position: Option<usize>,
    count: usize,
    hotkey: Option<&Hotkey>,
) {
    retain_possible_moves(own, position, count);
    retitle_unpin(own, hotkey);
}

/// Names the hotkey an Unpin removes along with the pin.
pub(crate) fn retitle_unpin(actions: &mut [Action], hotkey: Option<&Hotkey>) {
    if let Some(hotkey) = hotkey {
        for a in actions.iter_mut().filter(|a| a.id == UNPIN_ACTION) {
            a.title = format!("Unpin (removes {hotkey})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(id: &str) -> Vec<Action> {
        vec![action(id, "x", None)]
    }

    fn ids(actions: &[Action]) -> Vec<&str> {
        actions.iter().map(|a| a.id.as_str()).collect()
    }

    #[test]
    fn module_owned_wins() {
        for id in [PIN_ACTION, UNPIN_ACTION] {
            assert!(pin_actions(&own(id), Some("a/b"), Some(1), 3, None).is_empty());
        }
    }

    #[test]
    fn ends_have_no_move() {
        let first = pin_actions(&[], Some("a/b"), Some(0), 3, None);
        assert_eq!(ids(&first), [UNPIN_ACTION, PIN_DOWN_ACTION]);
        let last = pin_actions(&[], Some("a/b"), Some(2), 3, None);
        assert_eq!(ids(&last), [UNPIN_ACTION, PIN_UP_ACTION]);
    }

    #[test]
    fn no_entry_no_pin() {
        assert!(pin_actions(&[], None, None, 0, None).is_empty());
    }

    /// Core removes an item's hotkey with its pin only for a file entry.
    #[test]
    fn unpin_names_a_hotkey_only_a_file_entry_removes() {
        let hotkey = Hotkey::parse("ctrl+shift+r").unwrap();
        let names = |entry: &str| {
            let actions = pin_actions(&[], Some(entry), Some(0), 1, Some(&hotkey));
            actions[0].title.contains(&hotkey.to_string())
        };
        assert!(!names("apps/x"));
        assert!(names("file:~/a.pdf"));
    }

    /// A module's own moves are kept only where they move the pin.
    #[test]
    fn own_moves_only_where_they_move() {
        let module = || {
            let mut actions = own(UNPIN_ACTION);
            actions.extend([
                action(PIN_UP_ACTION, "x", None),
                action(PIN_DOWN_ACTION, "x", None),
            ]);
            actions
        };
        for (position, want) in [
            (0, &[UNPIN_ACTION, PIN_DOWN_ACTION][..]),
            (1, &[UNPIN_ACTION, PIN_UP_ACTION, PIN_DOWN_ACTION][..]),
            (2, &[UNPIN_ACTION, PIN_UP_ACTION][..]),
        ] {
            let mut actions = module();
            fit_own(&mut actions, Some(position), 3, None);
            assert_eq!(ids(&actions), want, "{position}");
        }
        let mut alone = module();
        fit_own(&mut alone, Some(0), 1, None);
        assert_eq!(ids(&alone), [UNPIN_ACTION]);
    }

    #[test]
    fn unpin_names_the_hotkey_it_removes() {
        let hotkey = Hotkey::parse("ctrl+shift+r").unwrap();
        let mut actions = own(UNPIN_ACTION);
        retitle_unpin(&mut actions, Some(&hotkey));
        assert!(actions[0].title.contains(&hotkey.to_string()));
    }
}
