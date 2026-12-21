# Updating gpui-kit

`gpui-kit` is pinned to an exact version in `crates/keel-app/Cargo.toml` (once under `[dependencies]`, once under `[dev-dependencies]`) and brings its own GPUI and `gpui-component`. `scripts/update-gpui-kit.sh [VERSION]` does steps 1 to 5 and prints what step 6 needs; the `/update-gpui-kit` Claude skill runs it and does 6 to 8. This is the same by hand.

## 1. Pick the version

```bash
cargo info gpui-kit        # "version: X (latest Y)"
```

Never take a version from memory.

## 2. Bump both pins

Always with `cargo add`, never by editing `Cargo.toml`:

```bash
cargo add -p keel-app "gpui-kit@=Y" --features tree-sitter-languages
cargo add -p keel-app --dev "gpui-kit@=Y" --features test-support
```

If the features of the two entries in `Cargo.toml` differ from the above, keep the ones that are there.

## 3. Regenerate the plugin component list

```bash
cargo run -p keel-ui-codegen
```

It reads `gpui-component` and rewrites `crates/keel-plugin-protocol/src/components.rs`, `crates/keel-ui-codegen/protocol.txt` and `report.txt`. It aborts if a property of a stable component is gone: then map the old property to the new method by hand, or raise the protocol's major version (`docs/PLUGINS.md`). Added properties are optional fields; they need no version change (`VERSION` in `keel-plugin-protocol/src/lib.rs` is raised only if the user wants plugin authors to see them).

## 4. Build, lint, test

```bash
cargo build --all-targets
cargo clippy --all-targets
cargo test
```

## 5. Read what changed upstream

The sources of the old and the new version are both in `~/.cargo/registry/src/*/`:

```bash
diff -rq gpui-component-OLD/src gpui-component-NEW/src
diff -ru gpui-component-OLD/src/dialog gpui-component-NEW/src/dialog
```

Start with dialog, input, list, tab, and anything about keys or focus. The tests the new version added state the intended behaviour. Failing tests usually come from here, not from a mistake in Keel.

Known cases from 1.0.0 to 1.1.0:

- A focused control acts on key-up. Tests must press with `window.press(key, cx)` (down and up), not `simulate_keystrokes` (down only).
- A closing dialog gives focus back to the button that had it, which then takes the key-up of space or enter. `apply_modals` in `view/modal.rs` focuses the root again after the palette closes.

## 6. Look for what needs manual work

Nothing fails when a library gains something Keel could use or a plugin could be offered. Check these, in this order:

1. **New public functions** on components Keel draws:
   ```bash
   git diff --no-index -U0 gpui-component-OLD/src gpui-component-NEW/src | grep -E '^(\+\+\+ |\+ *pub (const )?fn )'
   ```
   Keep the ones on components Keel uses (`grep -rn "Component::new" crates/keel-app/src`). For each, decide: wire it into the app (example: `TabBar::on_reorder` on the main tab bar, `move_tab` in `view/shell.rs`), or leave it and say so.
2. **`git diff crates/keel-ui-codegen/report.txt`**: a new line under "Methods of the listed components" is something a plugin cannot use, usually a handler shape the codegen cannot pass over the protocol. Decide: teach `keel-ui-codegen` and the protocol the new event shape (a minor protocol version), or leave it out.
3. **`git diff crates/keel-ui-codegen/protocol.txt`**: new lines are new properties plugins can now use. Nothing to do unless a property needs a mapping in `keel-app`'s translation of plugin nodes.

Write the decisions in the commit message, so the next update does not look at them again.

## 7. Check the app

`cargo run -p keel-app` and try the dialogs (enter and escape), the palette, the tab bar and the lists by keyboard and mouse. The tests cannot see everything.

## 8. Commit

Stage files by name. Never commit `Cargo.lock`, though it is tracked. Include `components.rs`, `protocol.txt` and `report.txt` with the pin bump.
