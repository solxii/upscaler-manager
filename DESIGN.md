# DESIGN.md — Upscaler Manager

Upscaler Manager is a [SOLXII](https://solxii.github.io/) project and uses its visual
language: warm paper and ink, one rust accent, cobalt for links, Inter for text and
IBM Plex Mono for small labels. The approved mockups are in [`docs/design/`](docs/design/).

This file is the contract. If a screen disagrees with it, the screen is wrong.

## Principles

1. **Controller first, never limiting.** Every action is reachable with a D-pad and
   A/B, and nothing is hover-only. A mouse and keyboard can do everything a controller
   can, and more where it helps (tables, multi-select, typing).
2. **The obvious screen needs no paragraph.** If a control needs explaining, the control
   is wrong. Explanation is a tooltip of one sentence, or nothing.
3. **One primary action per screen**, in the accent colour, at the lower right.
4. **The accent is never decorative.** The primary button and a live state. Focus has its
   own colour, never the accent.
5. **Show state, not instructions.** "DLSS" and its version beats "this game has DLSS
   installed".
6. **For everyone.** Follows the system text size and colour scheme, works with a screen
   reader, and stays readable on a 7-inch screen at arm's length.

## Views

One app, three views of the same library, switched from the top bar or the View button:

- **Gallery** — large cover art, one game at a time, for the couch and the Deck.
- **Grid** — covers with a side panel, for a desktop window.
- **List** — a table with multi-select, for bulk updates with a mouse.

The game page has the install choices on the left, Health and "Files written to the game" on the
right, and the split button at the lower right: Install / Update to X / Apply changes /
Repair / Play, with Install and play, Check health, Play and Remove OptiScaler in
its menu. Advanced options are a collapsed section on the same page. FSR 4 rows only
appear when the upscaler is FSR or Auto.

## Colours

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `bg` | `#F4F1EA` | `#0E0F13` | Window background |
| `surface` | `#FFFFFF` | `#1A1C22` | Cards, rows, panels |
| `text` | `#0E0F13` | `#F4F1EA` | Primary text |
| `muted` | `#5A5E6B` | `#A3A7B3` | Secondary text, labels |
| `border` | `#DDD8CC` | `#2A2D35` | Every border, 1px |
| `accent` (rust) | `#C1440E` | `#E2622F` | Primary button, live state |
| `cobalt` | `#0047AB` | `#5B8DEF` | Text links and link-like buttons |
| `focus` | `#1B1D23` | `#ECE8DC` | The focus line |
| `focus-glow` | `#0E0F13`, 27% | `#F4F1EA`, 22% | Soft halo round a focused cover or button |
| `control-border` | `#857F70` | `#6B6F7D` | Outline of inputs and secondary buttons |

[`theme.slint`](crates/upscaler-manager/ui/theme.slint) has every token.

Vendor colours (DLSS green, FSR red, XeSS blue) tag a technology only. They are never
backgrounds, buttons or borders. Success, warning and error colours carry state and are
separate from the accent.

## Typography

Inter for everything; IBM Plex Mono for small uppercase labels and file names only. Both
are bundled (SIL OFL). Sizes derive from the system's default font size, so the
system text-size setting and the app's own text-size setting both apply.

No italics. Uppercase only in mono labels.

## Geometry

Radius 4px, 8px on a focused cover or button, full round for pills. Spacing
`4 · 8 · 12 · 16 · 24 · 32 · 48`. The focus line is 2px (1.5px on small buttons) and
always visible on the focused control: on a handheld it is the only cursor.

## Where this app differs from the shared design

| Here | Shared design | Why |
| --- | --- | --- |
| The primary button is rust (orange) | Cobalt | The approved mockups; the maintainer's decision. |
| The focus line is cream in the dark theme and near-black in the light one, with a soft glow | A cobalt ring | It stands out on cover art from across a room, and never reads as a link or a selection. |
| Secondary buttons have a neutral outline and text | Cobalt outline and text | Blue stays for links, so the primary button stands out. |
| Body text is 14px by default, with a larger setting | 17px | Small handheld screens. |
| A focused cover or button has an 8px radius | 4px everywhere | The focused control stands apart by shape too. |
| A soft glow lifts a focused cover or button, and a shadow sits under the notice that floats over the page | No shadows | What is raised reads as raised over cover art and busy pages. |
| One gradient: a fade at the bottom of the grid's side panel while more is below | No gradients | It shows that the panel scrolls. |

## Writing

- Plain language, sentence case. Write from the user's side: "Remove OptiScaler", not
  "Revert install manifest".
- A row label is a noun phrase: "Upscaler", not "Which upscaler to use".
- No "simply", "just", "please", "Note that", no hype, no fake urgency.
- A tooltip is one sentence. If it needs two, the label is wrong.
- Numbers before words: the new version and "available" beats "a newer version is
  available".
- Errors say what happened and what to do, in that order, in one sentence each.

## Code comments

- One sentence per public item, saying what it is.
- A comment on *why* only where a non-obvious decision would otherwise be "corrected"
  later. Two sentences at most; longer reasoning belongs in a commit message or `docs/`.
