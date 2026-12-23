#!/bin/bash
# Warns about commit messages that scripts/changelog.sh cannot sort: types and
# targets are the ones it knows. Never fails because of a message.
# Usage: scripts/check-commits.sh <old commit> <new commit>
set -euo pipefail

target='(keel|sdk|plugin-dotnet|release)'
form="^(feat|fix|perf|refactor|docs|test|build|ci|chore)(\($target(, *$target)*\))?!?: +.+$"

range=("$1..$2")
# A new branch or a forced push: the old commit is not there.
git rev-parse -q --verify "$1^{commit}" >/dev/null || range=(-1 "$2")
bad=0
while read -r hash subject; do
  if [ -n "$hash" ] && ! [[ $subject =~ $form ]]; then
    bad=$((bad + 1))
    # GitHub reads % as the start of an escape.
    echo "::warning title=Commit message::$hash \"${subject//%/%25}\" is not <type>(<target>): <text>, see Releases in README.md"
  fi
done <<<"$(git log --no-merges --format='%h %s' "${range[@]}")"
echo "$bad commit message(s) in another form"
