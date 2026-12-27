# Conflict view with visible sides and syntax highlighting

## Why

In the current view it is not obvious what "Current" and "Incoming" are before clicking, and the code has no syntax highlighting. It should read like the conflict view in VS Code or Zed.

## Goals

- The whole file, highlighted, instead of shortened text around each block.
- Each side under its own heading, named after its branch or commit, with a color of its own.
- Accept Current / Incoming / Both at each conflict, and Undo after a choice.

## Non-goals

- Typing inside the conflict view. "Edit by hand" stays for that.
- Three panes, next/previous navigation, showing the base on request.
- The other agreed features (pull and switch with local changes, push rejected, "Needs attention"). Each gets its own design.

## Approaches

1. **Library conflict view** (chosen): `gpui-component`'s `Diff` with `DiffFile::parse_conflicts`. It already highlights, shows headings and draws the Accept and Undo buttons. Read-only.
2. Editor with colored lines: typing anywhere, but markers stay visible and the buttons would sit in a toolbar.
3. Extend the current list: full context and highlighting built by hand. More code for less.

## Design

- `conflict_view` in `view/repo/merge.rs` renders a `Diff` instead of the list of `Piece`s. `pieces`, `conflict_piece` and the list state go.
- The heading names come from the marker labels. In the displayed text only, replace them with `labels_of_sides()`, so a heading says `main` instead of `HEAD`, and rebase keeps its meaning.
- Choices live in the `DiffState`. "Save resolved" appears once every conflict has one, as now.
- **Writing stays as it is:** read the choices from the state and pass them to `keel_git::resolve` with the original bytes. Do not write `resolved_text`, so non-UTF-8 files stay byte-exact.
- **Secrets stay hidden:** redact the displayed lines of secret files as today, keeping markers and line count. The original bytes are what gets written.
- `keel_git::parse_conflicts` still decides whether a file has usable blocks. If not, the existing notes show.
- A file changed on disk resets the choices; an unchanged one keeps them, as now.
- Deleted and binary files: the two file buttons say what they do, for example "Keep deleted" and "Keep the version from feature/discounts".
- New strings go into `locales/app.yml` (`en`, `de`). Check that the library's own strings follow Keel's language.

## Tests

UI tests in `view/repo/tests.rs`: choosing sides and saving writes the expected bytes; a secret file shows no values; an ambiguous file shows the note. Try it by hand in `.playground/conflict-playground`.

## Left to the builder

Colors and spacing (the library's defaults), and the exact button wording.
