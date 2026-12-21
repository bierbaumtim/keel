---
name: update-gpui-kit
description: Update the pinned gpui-kit crate in Keel to a new version and fix what breaks. Use when the user asks to update, bump or upgrade gpui-kit.
---

# Update gpui-kit

1. The manual version of all of this is `docs/UPDATING-GPUI-KIT.md`. Run `scripts/update-gpui-kit.sh [VERSION]` (no argument: the latest). It bumps both pins with `cargo add`, regenerates the plugin component list with `keel-ui-codegen` (`components.rs`, `protocol.txt`, `report.txt`; if it aborts on a removed property, see `docs/PLUGINS.md`: map it or raise the protocol's major version), builds, runs clippy and the tests, and lists the files that changed in `gpui-component` and `gpui-kit`. Cargo needs the network and `~/.cargo`, so run it outside a sandbox if one blocks it.
2. If something fails, diff the sources of the two versions in `~/.cargo/registry/src/*/` (`gpui-component-OLD/src` against `-NEW/src`), starting with `dialog`, `input`, `list`, and anything about keys or focus. Read the upstream tests added in the new version; they state the intended behaviour.
3. Fix the app or the tests, not the pin. Known pitfalls from 1.0.0 -> 1.1.0:
   - A focused control acts on key-up, so tests need `window.press(key, cx)` (down and up), not `simulate_keystrokes` (down only).
   - A closing dialog hands focus back to the button that had it, which then takes the key-up of space/enter. `apply_modals` in `view/modal.rs` refocuses the root after the palette closes.
4. Look for what needs manual work (`docs/UPDATING-GPUI-KIT.md`, step 6): the script prints new public functions of `gpui-component` and the diff of the codegen's `report.txt` and `protocol.txt`. For each new function on a component Keel draws (`TabBar::on_reorder` was one), and each new left-out in `report.txt`, tell the user what it would give and what it would cost, and wait for a decision: wire it in, teach the codegen and protocol, or leave it. Do not wire in anything unasked.
5. Finish with `cargo clippy --all-targets` and `cargo test`. Tell the user about failures that are not from the update (check `git status` for the crate) rather than fixing them.
6. Do not commit `Cargo.lock`; stage files by name. Commit only if asked.
