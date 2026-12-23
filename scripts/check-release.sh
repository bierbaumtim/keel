#!/bin/bash
# Checks that the commit of a release tag may be released: its packages have the
# version of the tag, and the protocol they contain is a released one.
# Usage: scripts/check-release.sh <tag>   (needs all tags, cargo and jq)
set -euo pipefail
cd "$(dirname "$0")/.."

tag=$1
case $tag in
  protocol/v*) packages="keel-plugin-protocol keel-plugin-sdk"; contains="" ;;
  plugin/dotnet/v*) packages="keel-dotnet"; contains="keel-plugin-protocol keel-plugin-sdk" ;;
  v*) packages="keel-app"; contains="keel-plugin-protocol" ;;
  *) echo "unknown kind of tag: $tag" >&2; exit 1 ;;
esac

metadata=$(cargo metadata --no-deps --format-version 1)
for package in $packages; do
  version=$(jq -er --arg name "$package" '.packages[] | select(.name == $name).version' <<<"$metadata")
  if [ "$version" != "${tag##*v}" ]; then
    echo "$package has version $version, but the tag is $tag" >&2
    exit 1
  fi
done

[ -n "$contains" ] || exit 0
if ! released=$(git describe --tags --abbrev=0 --match 'protocol/v*' "$tag"); then
  echo "release the protocol first: there is no protocol/v… tag" >&2
  exit 1
fi
for package in $contains; do
  if ! git diff --exit-code --stat "$released" "$tag" -- "crates/$package/src" "crates/$package/Cargo.toml"; then
    echo "release the protocol first: $package has changed since $released" >&2
    exit 1
  fi
done
