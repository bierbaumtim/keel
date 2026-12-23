#!/bin/bash
# Creates the GitHub release of a tag: its changelog (scripts/changelog.sh), then
# the given text. Only Keel itself becomes the latest release.
# Usage: scripts/create-release.sh <tag> <file with the text> [file to attach...]
set -euo pipefail

tag=$1
text=$2
shift 2
options=(--verify-tag --title "$tag" --notes-file -)
if [ -n "${tag%v*}" ]; then
  options+=(--latest=false)
fi
changelog=$(bash "$(dirname "$0")/changelog.sh" "$tag")
printf '%s\n\n%s\n' "$changelog" "$(cat "$text")" | gh release create "$tag" "$@" "${options[@]}"
