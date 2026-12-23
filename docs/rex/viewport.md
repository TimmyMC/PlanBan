# Phone viewport

The size of the terminal in Rex on an iPhone. Design and test the board against it.

| On-screen keyboard | Columns | Rows | Rows left for the list |
| --- | --- | --- | --- |
| Closed | 57 | 53 | 49 |
| Open | 57 | 30 | 26 |

The list loses two rows to the header and two to the key help. The keyboard
takes 23 rows and no columns.

Measured on 2026-12-23 with Rex for iOS 1.0.3 in portrait, on a 1206 × 2622 px
screen, at the operator's chosen font size. A cell is 20 × 36 px. Rex reported
both sizes for the board's pane while the keyboard opened and closed. A
screenshot with the keyboard closed shows the same grid. Landscape and other
font sizes are unmeasured.

## What this means for the board

- **57 columns miss the phone layout.** `crates/cli/src/board.rs` shows the single
  list only below `2 * COLUMN_WIDTH`, which is 56. At 57 the phone gets two
  columns, which cut titles to about 24 characters. The single list
  would leave 53.
- **Test at 57 × 53 and 57 × 30.** The current narrow test uses 48 × 16.
- **The size changes while the board runs.** Keep the selection visible when
  the keyboard opens and takes almost half of the rows.

## Measure again

Repeat this after changing the font size, the phone or Rex. Show the pane on the
phone, then run this with the keyboard closed and again with it open:

```sh
rex do com.superlogical.terminal.size -s SESSION -b BLOCK --json
```

Use the `desired` entry whose `client_id` is the phone's in `rex client ls --json`.
`columns` and `rows` at the top level are the size in effect, which follows the
client that owns the pane.
