# Phone viewport

The size of the terminal in Rex on an iPhone. Design and test the board against it.

| On-screen keyboard | Columns | Rows |
| --- | --- | --- |
| Closed | 57 | 53 |
| Open | 57 | 30 |

The keyboard takes 23 rows and no columns.

Measured on 2026-12-23 with Rex for iOS 1.0.3 in portrait, on a 1206 × 2622 px
screen, at the operator's chosen font size. A cell is 20 × 36 px. Rex reported
both sizes for the board's pane while the keyboard opened and closed, and
screenshots of each state show the same grid. Landscape and other font sizes
are unmeasured.

## What this means for the board

- **The phone layout covers it.** `crates/cli/src/board/phone.rs` draws the board below 80 columns.
- **Test at 57 × 53 and 57 × 30.** The layout tests use both sizes.
- **The size changes while the board runs.** Keep the selection visible when
  the keyboard opens and takes almost half of the rows.

## Light and dark

The phone switches between light and dark by itself, so the TUI must look good and
stay readable in both. Check every change to it in both themes.

- **Use the terminal's own colors** for text, background and accents. Never assume a
  white or black background.
- **Label chips always have black text**, whatever the theme.
- **Set the background of a cell whose text has a fixed color.** Rex on the phone changes text
  that contrasts poorly with its cell. White text on an image, without a cell background,
  turned gray.

## Touch and links

Confirmed on the phone with a prototype on the `claude/board-phone-prototype` branch:

- **Taps arrive as left clicks** once the program turns on mouse reporting.
  The board does so in its phone layout.
- **A vertical swipe sends scroll events**, up to 27 in one flick. Moving one step
  per event felt better than slowing it down.
- **Horizontal swipes switch Rex panes** and never reach the program.
- **The arrow knob sends arrow keys**, also with the keyboard closed. Holding it
  repeats them, so an arrow key should never start an agent.
- **A native link (OSC 8) opens a GitHub issue in the GitHub app.** `rex open` fails
  unless Remote Control is on in the phone's Rex settings. Ratatui skips cells that did not
  change, so clear the screen when a link goes away or its area stays a link.
- **Rex on the phone does not follow `rex focus`.** The board also asks the app that owns its pane to
  show the window, with `session.select`. This needs Remote Control too.

## Measure again

Repeat this after changing the font size, the phone or Rex. Show the pane on the
phone, then run this with the keyboard closed and again with it open:

```sh
rex do com.superlogical.terminal.size -s SESSION -b BLOCK --json
```

Use the `desired` entry whose `client_id` is the phone's in `rex client ls --json`.
`columns` and `rows` at the top level are the size in effect, which follows the
client that owns the pane.
