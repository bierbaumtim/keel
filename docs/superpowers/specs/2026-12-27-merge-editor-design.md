# Three-column merge editor

## Why

The conflict view is read-only. Harder conflicts need both sides next to a result one can type in.

## Goals

- Three columns: current (left, read-only), result (middle, editable), incoming (right, read-only), highlighted, headed with the branch names.
- Matching lines level with each other, scrolling together.
- A toolbar with icon buttons for previous and next, and "n of m".
- Accept buttons at the top right of each conflict, in a row of their own: current in the left column, both in the result, incoming in the right one.

## Non-goals

- Word-level highlighting inside a conflict, undo across files, binary or deleted files.

## Approaches

1. **Three columns** (chosen): compare across.
2. Current and incoming above, result below: wider result, comparing is up and down.

## Design

- Opened by "Open merge editor" in the conflict view, as a dialog filling the window. The conflict view stays the default.
- **Content:** read the three index stages of the file and merge them with `git merge-file -p --diff3`. Text outside conflicts is the same in all three columns; each conflict shows current, base and incoming. So the columns align by padding the shorter blocks, with no diffing of our own.
- The result starts with the base text in each conflict (empty if both sides added the file).
- A conflict is resolved once it is accepted or its text is changed. Its range is tracked through edits. "Save and mark resolved" needs all resolved.
- Accept replaces the conflict's range in the result; accepting again replaces it again.
- **Saving:** line endings and encoding follow the file on disk; write with `save_file`, which refuses if the file changed meanwhile, then stage.
- **Hand edits:** the editor starts from the index, not from the file on disk. If the file has already been edited by hand, opening asks first, since saving replaces those edits.
- Not offered for binary or deleted files, files too large to edit, or secret files whose values are hidden.
- New strings in `locales/app.yml`, `en` and `de`.

## Tests

`keel-git`: the three-way parts of a conflicted file, with and without a base. `keel-app`: accept and typing mark a conflict resolved; saving writes the expected bytes (CRLF kept); a hand-edited file asks first.

## Delivery

Commits on `feat/overview-pull-stash`, pushed to PR 1.
