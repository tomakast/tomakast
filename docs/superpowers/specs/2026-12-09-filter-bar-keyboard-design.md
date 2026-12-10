# Filter bar from the keyboard — design (short)

Follow-up to `2026-12-08-filters-sorting-design.md`.

## Intent

Everything in the launcher works from the keyboard, but reaching the filter bar
(Where, Kind, Date, Size, Sort) takes the mouse: `mod+1…5` open its menus, yet
nothing shows those keys and the bar cannot take focus. The user asked for the bar
to be reachable from the keyboard like the rest.

## Goals

- Tab from a list's search field moves a focus onto the filter bar's first button;
  the focused button shows a focus ring (the widget strip's ring style).
- With a button focused:
  - Left/Right and Tab/Shift+Tab move between the buttons. Tab on the last button and
    Left on the first stay where they are.
  - Enter, Space or Down open the button's menu. The focus stays on that button
    after a choice and after Esc closes the menu.
  - Esc, Up, or Shift+Tab on the first button return to the field.
  - Typing returns the focus to the field, and the typed text lands in it.
  - `mod+N` opens button N's menu and moves the focus there.
- Discoverability: an open menu shows its button's shortcut as key chips on the right
  of its filter row, and each button announces its shortcut to assistive
  technology (`aria_keyshortcuts`).

## Non-goals

- The compose pad's toolbar: Tab there stays as it is.
- Plugins' views: there is no filter bar, so nothing changes.
- Making the focused button VoiceOver's focused node. Real keyboard focus stays in the
  search field, as with the widget strip. The kit's active-descendant claim needs a
  focused ancestor, and the bar has none.

## Approach

Only one approach fits. The bar uses a *virtual* focus, `ListState.bar_focus`, while
the text field keeps real focus. This is the same pattern as the widget strip
(`StripState.focus`). Giving the buttons real focus handles would need the field to
hand focus back and forth. Every launcher key path already runs through
`LauncherView` actions that read the field, and the strip proves the virtual focus
works.

A pure step function, `filter_bar::step(focus, key, len)`, decides each move and is
unit-tested. `LauncherView` applies it from its existing handlers: Tab and Shift+Tab
are bound in a new `LauncherBar` key context, present only while the top view is a
list with filters and no panel is open.

Any mouse press clears the bar focus. A change of the list's query clears it too. A
list update with fewer filters clamps it.
