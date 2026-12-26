# Accessibility notes: Upscaler Manager

Working notes on how Upscaler Manager meets the
[SOLXII accessibility guidelines](https://solxii.github.io/principles.html) and what has
not been checked. Problems to fix are tracked as
[issues](https://github.com/solxii/upscaler-manager/issues).

## What is in place

- **Keyboard:** arrows move, Enter or Space activates, Escape or Backspace goes back, Tab
  and Shift+Tab step through controls, Page Up and Page Down (or `[` and `]`) change
  section; `x` install, `y` play, `v` view, `s` Settings, `,` and `.` filters. Letter
  shortcuts are ignored while a text field is being typed in. Home and End go to
  the first and last game, or the first and last control of a page, dialog or menu. In
  the results dialog the arrows scroll the list of games; Page Up and Page Down (L1
  and R1) do so there
  and in the batch dialog.
- **Controller** (Linux): the same actions, on one focus model with the keyboard. The
  focused control is marked by a 2 px line (1.5 px on small buttons) and, on covers and the
  main button, a soft glow ([DESIGN.md](../DESIGN.md)).
- **Screen readers and voice control:** the app gives the system an accessibility tree
  (AT-SPI on Linux, UI Automation on Windows). Controls have a name that starts with their
  visible words, a role and a state; decoration is left out. The keyboard focus and the
  screen reader's focus follow each other, and the default action is a press. Notices,
  results and update checks are announced politely; percentages are not.
- **High contrast and colours:** light and dark follow the system or a setting. The app
  draws with its own colours and does not follow the system's high contrast mode. Status
  is shown with words or an icon beside the colour.
- **Text size and scaling:** Settings offers Small, Default and Large, multiplied by the
  system's default font size where the toolkit reports it. The body size is 14 px at
  Default. Together they go up to 200%: text wraps, rows get taller, and the gallery
  scrolls when it no longer fits.
- **Motion and time limits:** the Animations switch in Settings, General stops
  movement and leaves short colour and opacity fades. On Windows the system's own setting
  is followed as well. Short notices close after 5 seconds;
  batch results stay until viewed or closed.
- **Language:** English only, including accessible names.

## How it has been checked

- Automated tests of the focus layout (`nav.rs`) and window tests that drive the interface
  by focus id (`app_tests.rs`), run in CI.
- Contrast ratios of the colour pairs in use, computed by a test from `ui/theme.slint`:
  4.5:1 or more for text, 3:1 or more for control outlines and status icons. Placeholders
  and disabled text are left out. Nothing was measured on a screen.
- Automated tests of the accessibility tree (names, roles, states, default action) in the
  three library views, a game's page and the four Settings sections (`a11y_tests.rs`).
  Narrower tests at 200% text: the confirm dialog's name and buttons, the batch dialog's
  buttons staying on screen, every result reachable with the arrows, and a long recipe list
  following the focus.
- The real AT-SPI tree on Linux, read with a script on a virtual display on 2026-12-26: the
  gallery, the first welcome page, and General, Network and About in Settings. Names, roles,
  states, moving the focus, pressing and announcement events.
- Screenshots at 200% text on 1280×720, 1280×800 and 1920×1080, with the size forced and
  not set in a real system: the main screens, the confirm, batch and results dialogs, the
  filter menu, the action menus and the recipe list, the last with seven recipes.

## Not checked

- Screen readers: NVDA, Narrator, Orca. Nothing has been heard spoken.
- The accessibility tree on Windows; it has only been compiled.
- The accessibility tree of the Recipes page, menus, pop-ups and the other dialogs.
- Voice control.
- High contrast themes.
- The whole app by keyboard alone, task by task, on a real machine.
- Large system text and 200% display scaling on each system.
- Whether every notice that closes by itself has its information elsewhere.

## Known limitations

- Controllers are read on Linux only.
- The system's high contrast mode is not followed.
- The system's reduced motion setting is not followed on Linux; use the Animations switch. On
  Windows a change to it may need the app restarted.
- Items scrolled out of view are not in the accessibility tree.
- The page behind an open dialog can still be read by a screen reader. Pressing something
  there does nothing.
- At 200% text on a small window, menus show only a few items at a time and scroll, and may
  cover the control that opened them. The batch dialog shows little more than one game at a
  time.
- Single-letter shortcuts cannot be turned off.
