#!/bin/bash
# Writes the licenses of everything in the Keel app to a file, for its packages.
# Usage: scripts/license-notices.sh <target triple> <file>   (needs cargo-about and jq)
set -euo pipefail
cd "$(dirname "$0")/.."

cargo about generate --fail --config about.toml --manifest-path crates/keel-app/Cargo.toml \
  --target "$1" --output-file "$2" about.hbs

# The icons have a license of their own, which the package's metadata leaves out.
icons=$(cargo metadata --format-version 1 |
  jq -er '.packages[] | select(.name == "gpui-kit-assets").manifest_path
    | sub("Cargo.toml$"; "LICENSE-LUCIDE")' | tr -d '\r')
{
  printf '\n%s\nLucide icons: https://lucide.dev\n\n' "$(printf '=%.0s' {1..80})"
  cat "$icons"
} >>"$2"
