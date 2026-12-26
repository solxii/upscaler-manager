# Accessibility notes: Upscaler Manager

Working notes on how Upscaler Manager meets the
[SOLXII accessibility guidelines](https://solxii.github.io/principles.html) and what has
not been checked. Problems to fix are tracked as
[issues](https://github.com/solxii/upscaler-manager/issues).

## What is in place

- **Keyboard:** arrows move, Enter or Space activates, Escape or Backspace goes back, Tab
  and Shift+Tab step through controls, Page Up and Page Down (or `[` and `]`) change
  section; `x` install, `y` play, `v` view, `s` Settings, `,` and `.` filters. Letter
  shortcuts are ignored while a text field is being typed in. TODO-A11Y (Home and End).
- **Controller** (Linux): the same actions, on one focus model with the keyboard. The
  focused control is marked by a 2 px line (1.5 px on small buttons) and, on covers and the
  main button, a soft glow ([DESIGN.md](../DESIGN.md)).
- **Screen readers and voice control:** controls in the interface files declare a role and
  a label. TODO-A11Y (whether the platform accessibility API is on, which systems, names
  and states, announcements).
- **High contrast and colours:** light and dark follow the system or a setting. The app
  draws with its own colours and does not follow the system's high contrast mode. Status
  is shown with words or an icon beside the colour.
- **Text size and scaling:** Settings offers Small, Default and Large, multiplied by the
  system's default font size where the toolkit reports it. The body size is 14 px at
  Default. TODO-A11Y (range up to 200%, and how layouts behave).
- **Motion and time limits:** `AnimationsEnabled` set to `false` in `config.json` stops
  movement and leaves short colour and opacity fades. Short notices close after 5 seconds;
  batch results stay until viewed or closed. TODO-A11Y (Animations switch in Settings,
  and whether the system's reduce-motion setting is followed).
- **Language:** English only, including accessible names.

## How it has been checked

- Automated tests of the focus layout (`nav.rs`) and window tests that drive the interface
  by focus id (`app_tests.rs`), run in CI.
- Contrast ratios computed from the colours in `ui/theme.slint` on 2026-12-26: text, muted
  and quiet text are 4.5:1 or more on their usual backgrounds, the focus line 13:1 or more
  on the window and card colours, and input outlines 3:1 or more. Not every pairing of
  colours was computed, and nothing was measured on a screen.
- TODO-A11Y (checks made with the accessibility work, with method and date).

## Not checked

- Screen readers: NVDA, Narrator, Orca, VoiceOver.
- Voice control.
- High contrast themes.
- The whole app by keyboard alone, task by task, on a real machine.
- Large system text and 200% display scaling on each system.
- Whether every notice that closes by itself has its information elsewhere.
- TODO-A11Y (adjust this list to what was done).

## Known limitations

- Controllers are read on Linux only.
- The system's high contrast mode is not followed.
- TODO-A11Y (others found by the accessibility work).
