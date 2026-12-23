#!/bin/bash
# Creates the GitHub release of a tag. Its notes start at the last tag of the
# same kind, and only Keel itself becomes the latest release.
# Usage: scripts/create-release.sh <tag> <file with the text> [file to attach...]
set -euo pipefail

tag=$1
text=$2
shift 2
kind=${tag%v*}
options=(--verify-tag --title "$tag" --notes-file "$text" --generate-notes)
if [ -n "$kind" ]; then
  options+=(--latest=false)
fi
if before=$(git describe --tags --abbrev=0 --match "${kind}v*" "$tag^" 2>/dev/null); then
  options+=(--notes-start-tag "$before")
fi
gh release create "$tag" "$@" "${options[@]}"
