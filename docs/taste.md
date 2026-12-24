# The operator's taste

Read this before you design, build or judge anything a person sees or types, or choose between
two ways to write code. It guides judgment: it never adds a requirement to an issue. Every line comes from the operator.
Never add one they did not say and approve. Keep it under one page, and merge rather than append.

The example to follow is **Ghostty**: it works well straight away, it is fast, and its small
details are right. Give up a feature before any of these.

## Matters most

- **It must hold up in use.** Looking finished but breaking or feeling odd is the worst failure. Use it before you call it done.
- **Say it briefly.** No filler, explanations nobody asked for, or cheerful messages.
- **Do fewer things, well.** Every extra feature splits the focus, needs upkeep and ends up less tested.

## Using the program

- **The best error is one nobody sees.** Fix it automatically when nothing can be lost, and say so in one quiet line. Ask only when something could be lost.
- **When an error must be shown,** say what happened and what to do, in two short lines.
- **Distance follows use.** What is useful or needs action shows without a key press. What is used sometimes is one step away. What is rarely needed can be further, but can still be found.
- **Lists show enough to act on:** the full title, what is being asked, and for how long.
- **Keys do what you would guess** from other programs.
- **Feel native on macOS** where that applies. Windows must work, but needs no special polish.
- **One good default, no setting,** until someone really needs another.

## Code

- Used in one place: keep it plain. Used in several: share it.
- Add a library only for a truly hard problem, such as dates or parsing.
- Keep a performance change only when it is measured to be faster and worth its complexity.

## Weaker preferences

- Use the terminal's own colors, and what Rex already offers, instead of our own version.
