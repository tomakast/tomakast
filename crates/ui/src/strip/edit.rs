//! The Home edit mode's logic as pure functions: what a key means, where the
//! selection and the tiles go, the undo stack, the drop position of a drag and
//! the tiles' jiggle. The launcher view wires them to the screen.
//!
//! Indices in [`EditOp`] are Home indices (positions in `core.home()`), not
//! strip positions: a strip shows only the Home entries that show, so `indices`
//! maps a strip position to its Home index, ascending.

use std::time::Duration;

use tomakast_core::{HomeEdit, Removed};

use super::layout::TileSlot;
use crate::theme::{EDIT_WOBBLE_PERIOD, EDIT_WOBBLE_PX};

/// A key the edit mode acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKey {
    Prev,
    Next,
    MoveLeft,
    MoveRight,
    Remove,
    Undo,
    Menu,
    Done,
}

/// What a key does. Indices are Home indices (`core.home()`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EditOp {
    Select(usize),
    Edit(HomeEdit),
    Undo,
    OpenMenu(usize),
    Leave,
    Nothing,
}

/// The key named `key` (GPUI's keystroke key, e.g. "left", "z") with these modifiers; `None`
/// for a key the mode swallows. `command` is Ctrl, or Cmd on macOS. `held` repeats are `None`
/// but for the arrows and Tab: a held Delete removes one tile and a held Ctrl/Cmd+Z restores
/// one, and Enter, Esc or Ctrl/Cmd+K still held from the press that entered the mode neither
/// leave it nor open the menu.
pub(crate) fn edit_key_of(key: &str, shift: bool, command: bool, held: bool) -> Option<EditKey> {
    let key = match (key, shift, command) {
        ("left", false, false) | ("tab", true, false) => EditKey::Prev,
        ("right", false, false) | ("tab", false, false) => EditKey::Next,
        ("left", true, false) => EditKey::MoveLeft,
        ("right", true, false) => EditKey::MoveRight,
        ("delete" | "backspace", false, false) => EditKey::Remove,
        ("z", false, true) => EditKey::Undo,
        ("k", false, true) => EditKey::Menu,
        ("escape" | "enter", false, false) => EditKey::Done,
        _ => return None,
    };
    let repeats = matches!(
        key,
        EditKey::Prev | EditKey::Next | EditKey::MoveLeft | EditKey::MoveRight
    );
    (!held || repeats).then_some(key)
}

/// `selected` (a Home index) after `key`, over the strip's tiles, whose Home indices are
/// `indices` in strip order.
pub(crate) fn edit_step(selected: Option<usize>, key: EditKey, indices: &[usize]) -> EditOp {
    match key {
        EditKey::Done => return EditOp::Leave,
        EditKey::Undo => return EditOp::Undo,
        _ => {}
    }
    let Some(&first) = indices.first() else {
        return EditOp::Nothing;
    };
    let Some(pos) = selected.and_then(|s| selected_position(s, indices)) else {
        // Nothing is selected: a key that moves picks the first tile.
        return match key {
            EditKey::Prev | EditKey::Next | EditKey::MoveLeft | EditKey::MoveRight => {
                EditOp::Select(first)
            }
            _ => EditOp::Nothing,
        };
    };
    let here = indices[pos];
    match key {
        EditKey::Prev => EditOp::Select(indices[pos.saturating_sub(1)]),
        EditKey::Next => EditOp::Select(indices[(pos + 1).min(indices.len() - 1)]),
        EditKey::MoveLeft => match pos.checked_sub(1) {
            Some(before) => EditOp::Edit(HomeEdit::Move {
                from: here,
                to: indices[before],
            }),
            None => EditOp::Nothing,
        },
        EditKey::MoveRight => match indices.get(pos + 1) {
            Some(&after) => EditOp::Edit(HomeEdit::Move {
                from: here,
                to: after,
            }),
            None => EditOp::Nothing,
        },
        EditKey::Remove => EditOp::Edit(HomeEdit::Remove(here)),
        EditKey::Menu => EditOp::OpenMenu(here),
        EditKey::Done | EditKey::Undo => unreachable!("taken above"),
    }
}

/// The strip position of `selected`: the first tile whose Home index is ≥ `selected`, else
/// the last tile; `None` for an empty strip.
pub(crate) fn selected_position(selected: usize, indices: &[usize]) -> Option<usize> {
    let last = indices.len().checked_sub(1)?;
    Some(
        indices
            .iter()
            .position(|&ix| ix >= selected)
            .unwrap_or(last),
    )
}

/// The removals of this mode, last first.
#[derive(Default)]
pub(crate) struct UndoStack(Vec<Removed>);

impl UndoStack {
    pub(crate) fn push(&mut self, removed: Removed) {
        self.0.push(removed);
    }

    pub(crate) fn pop(&mut self) -> Option<Removed> {
        self.0.pop()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The strip position a dragged tile lands on with its centre at content x `x`: the number of
/// the other tiles whose centre it reached. `others` are the slots of the strip's other tiles,
/// at their places, so a tile past them all lands at the end of the strip.
pub(crate) fn drop_position(others: &[TileSlot], x: f32) -> usize {
    others
        .iter()
        .take_while(|slot| slot.x + slot.width / 2. <= x)
        .count()
}

/// Tile `ix`'s jiggle offset in px at `t` since the mode began.
pub(crate) fn wobble(ix: usize, t: Duration) -> (f32, f32) {
    let turns = t.as_secs_f32() / EDIT_WOBBLE_PERIOD.as_secs_f32();
    let phase = ix as f32 * 0.37;
    let at = |shift: f32| EDIT_WOBBLE_PX * (std::f32::consts::TAU * (turns + phase + shift)).sin();
    (at(0.), at(0.25))
}

#[cfg(test)]
mod tests {
    use super::*;
    use EditKey::*;

    /// With no tile selected any move key selects the first tile; an empty strip takes
    /// only Done and Undo.
    #[test]
    fn edit_step_without_a_selection_or_without_tiles() {
        // (selected, key, tiles, step)
        let mut cases = Vec::new();
        for key in [Prev, Next, MoveLeft, MoveRight] {
            cases.push((None, key, &[3, 5][..], EditOp::Select(3)));
        }
        cases.push((None, Remove, &[3, 5], EditOp::Nothing));
        cases.push((None, Menu, &[3, 5], EditOp::Nothing));
        for key in [Prev, Next, MoveLeft, MoveRight, Remove, Menu] {
            cases.push((Some(0), key, &[], EditOp::Nothing));
            cases.push((None, key, &[], EditOp::Nothing));
        }
        cases.push((None, Done, &[], EditOp::Leave));
        cases.push((None, Undo, &[], EditOp::Undo));
        for (selected, key, tiles, want) in cases {
            assert_eq!(
                edit_step(selected, key, tiles),
                want,
                "{selected:?} {key:?} {tiles:?}"
            );
        }
    }

    #[test]
    fn selection_after_removal_is_the_next_tile_else_the_last() {
        assert_eq!(selected_position(1, &[0, 2]), Some(1));
        assert_eq!(selected_position(3, &[0, 2]), Some(1));
        assert_eq!(selected_position(0, &[]), None);
        assert_eq!(selected_position(0, &[0, 2]), Some(0));
    }

    /// Keys map with their modifiers; a key held since before the mode began repeats into
    /// it, so a held Backspace, Ctrl/Cmd+Z, Enter or Esc (held from the "Edit Home" that
    /// entered it) and Ctrl/Cmd+K do nothing, while a held arrow still moves.
    #[test]
    fn keys_map_with_modifiers_and_held_repeats() {
        // (key, shift, ctrl/cmd, held, edit key)
        let cases = [
            ("backspace", false, false, true, None),
            ("backspace", false, false, false, Some(Remove)),
            ("delete", false, false, false, Some(Remove)),
            ("right", false, false, true, Some(Next)),
            ("z", false, true, false, Some(Undo)),
            ("z", false, true, true, None),
            ("k", false, true, false, Some(Menu)),
            ("a", false, false, false, None),
            ("z", false, false, false, None),
            ("left", false, false, false, Some(Prev)),
            ("left", true, false, false, Some(MoveLeft)),
            ("right", true, false, false, Some(MoveRight)),
            ("tab", false, false, false, Some(Next)),
            ("tab", true, false, false, Some(Prev)),
            ("escape", false, false, false, Some(Done)),
            ("enter", false, false, false, Some(Done)),
            ("enter", false, false, true, None),
            ("escape", false, false, true, None),
            ("k", false, true, true, None),
        ];
        for (key, shift, command, held, want) in cases {
            assert_eq!(
                edit_key_of(key, shift, command, held),
                want,
                "{key} shift {shift} command {command} held {held}"
            );
        }
    }
}
