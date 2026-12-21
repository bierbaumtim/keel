#!/bin/bash
set -euo pipefail

# Bumps the pinned gpui-kit to a version (default: the latest on the registry),
# builds, lints and tests, and prints what changed in gpui-component and
# gpui-kit between the two versions. Does not commit; Cargo.lock stays out of commits.
# Usage: scripts/update-gpui-kit.sh [VERSION]

cd "$(dirname "$0")/.."
crate=keel-app

old=$(grep -m1 '^gpui-kit = ' "crates/$crate/Cargo.toml" | sed -E 's/.*"=([^"]+)".*/\1/')
new=${1:-$(cargo info gpui-kit 2>/dev/null | sed -nE 's/^version: [^ ]+ \(latest ([^)]+)\).*/\1/p')}
[ -n "$new" ] || new=$old
echo "gpui-kit $old -> $new"
[ "$old" != "$new" ] || { echo "already up to date"; exit 0; }

# cargo add, never by hand: one call per dependency table, keeping the features.
cargo add -p "$crate" "gpui-kit@=$new" --features tree-sitter-languages
cargo add -p "$crate" --dev "gpui-kit@=$new" --features test-support

# The plugin component list follows gpui-component; this fails if a stable property is gone.
cargo run -p keel-ui-codegen

cargo build --all-targets
cargo clippy --all-targets
cargo test || echo "TESTS FAILED: see the diff below for what changed upstream"

# Upstream changes, from the sources cargo just downloaded.
src=$(ls -d ~/.cargo/registry/src/*/gpui-kit-"$new" | head -1)/..
for crate_name in gpui-component gpui-kit; do
  echo; echo "== $crate_name $old -> $new: changed files =="
  diff -rq "$src/$crate_name-$old/src" "$src/$crate_name-$new/src" | sed "s|$src/||g" || true
done
# Things that need a decision by hand: new public methods nobody calls yet, and
# what the plugin list could not take over (see docs/UPDATING-GPUI-KIT.md).
echo; echo "== new public functions in gpui-component $new =="
git diff --no-index -U0 "$src/gpui-component-$old/src" "$src/gpui-component-$new/src" \
  | grep -E '^(\+\+\+ |\+ *pub (const )?fn )' | sed -E "s|^\+\+\+ b?$src/gpui-component-$new/src/|## |" || true
echo; echo "== plugin list: new left-outs and properties (git diff of codegen output) =="
git diff -U0 -- crates/keel-ui-codegen/report.txt crates/keel-ui-codegen/protocol.txt | grep -E '^[+-][^+-]' || true
echo; echo "Read the diffs of dialog, input, list and key handling first:"
echo "  diff -ru <registry>/gpui-component-$old/src/dialog <registry>/gpui-component-$new/src/dialog"
