#!/bin/bash
# Prints what a release tag changes, from the commits since the last tag of its
# kind: `<type>(<target>): <text>`, grouped by type, only those for its target.
# Commits without a target are in every release, those in another form under
# "Other". Several targets are separated by a comma; `!` marks a breaking change.
# Usage: scripts/changelog.sh <tag>   (needs all tags)
set -euo pipefail

tag=$1
case $tag in
  protocol/v*) target=sdk ;;
  plugin/dotnet/v*) target=plugin-dotnet ;;
  v*) target=keel ;;
  *) echo "unknown kind of tag: $tag" >&2; exit 1 ;;
esac
range=$tag
if before=$(git describe --tags --abbrev=0 --match "${tag%v*}v*" "$tag^" 2>/dev/null); then
  range=$before..$tag
fi

form='^([a-z]+)(\(([a-z, -]+)\))?(!)?: +(.+)$'
# A function: bash 3 of macOS cannot read a `case` inside `$(…)`.
sorted() {
  while read -r hash subject; do
    type=other text=$subject
    if [[ $subject =~ $form ]]; then
      type=${BASH_REMATCH[1]} targets=${BASH_REMATCH[3]// /} text=${BASH_REMATCH[5]}
      [ -z "${BASH_REMATCH[4]}" ] || type=breaking
      for name in ${targets//,/ }; do
        case $name in
          keel | sdk | plugin-dotnet | release) ;;
          *) echo "unknown target in $hash: $subject" >&2 ;;
        esac
      done
      [ -z "$targets" ] || [[ ,$targets, == *,$target,* ]] || continue
      case $type in
        breaking | feat | fix | perf | refactor | docs | test | build | ci | chore) ;;
        *) type=other text=$subject ;;
      esac
    fi
    echo "$type - $text ($hash)"
  done
}
commits=$(git log --no-merges --format='%h %s' "$range" | sorted)

while read -r type title; do
  if lines=$(grep "^$type - " <<<"$commits"); then
    printf '### %s\n\n%s\n\n' "$title" "$(sed "s/^$type //" <<<"$lines")"
  fi
done <<'TITLES'
breaking Breaking changes
feat Features
fix Fixes
perf Performance
refactor Refactoring
docs Documentation
test Tests
build Build
ci CI
chore Chores
other Other
TITLES
if [ -n "$before" ] && [ -n "${GITHUB_REPOSITORY:-}" ]; then
  echo "**Full changelog**: $GITHUB_SERVER_URL/$GITHUB_REPOSITORY/compare/$before...$tag"
fi
