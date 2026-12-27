# Three-Column Merge Editor Implementation Plan

**Goal:** Current, editable result and incoming side by side.

**Spec:** `docs/superpowers/specs/2026-12-27-merge-editor-design.md`

## Constraints

- Never lose typed work silently: closing with changes asks; saving refuses a file changed on disk.
- Secret values that are hidden are never shown: no merge editor then.
- Strings in `locales/app.yml`, `en` and `de`. Never stage `Cargo.lock`.

## Task 1: Three-way parts (`keel-git`)

- `Part::Conflict` gains `base: Vec<u8>` (conflict.rs).
- `Git::three_way(repo, path) -> Result<ThreeWay>`: stages `:1 :2 :3` into temporary files in the git dir, `git merge-file -p` with and without `--diff3`. `ThreeWay { parts, .. }`, `ThreeWay::untouched(disk) -> bool` (disk equals either output, marker labels aside).
- Tests: base/current/incoming of a conflict; no base when both added; `untouched` true after a merge, false after a hand edit; a deleted side is an error.

## Task 2: Columns model (`keel-app/src/view/repo/columns.rs`, no UI)

- `Columns::new(parts)`, `text(Column) -> String`, `blocks`, `edited(new_result)`, `accept(block, Choice)`, `resolved()`, `block_at(line)`, `padding(Column) -> Vec<(line, rows)>`.
- Blocks are line ranges in each column; `edited` shifts them by the changed lines and marks touched ones resolved.
- Tests: initial texts; accept each choice; typing inside resolves; typing above shifts; padding levels the columns.

## Task 3: Dialog (`view/repo/three.rs`)

- Button in `conflict_view`; `RepoModal::ThreeWay` filling the window; three `Editor`s with spacers, line backgrounds and vertical scroll sync; toolbar.
- Test: open, type and accept, save writes CRLF bytes and stages; a hand-edited file asks first.

## Review Focus

- Closing or saving with unresolved or typed content.
- CRLF, a missing final newline, an empty side, adjacent conflicts.
- The file changing on disk while the editor is open.
