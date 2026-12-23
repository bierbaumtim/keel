#!/bin/bash
# Releases one or more of Keel, the protocol (with the SDK) and the .NET plugin:
# sets the versions, tests, commits and tags, and pushes after a question. The
# pushed tags start the release pipelines. Until then everything is only local,
# and whatever fails is undone.
# Usage: scripts/release.sh <keel|protocol|dotnet> <X.Y.Z> [<kind> <X.Y.Z>...]
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "$*" >&2; exit 1; }
[ $# -ge 2 ] && [ $(($# % 2)) -eq 0 ] || fail "usage: scripts/release.sh <keel|protocol|dotnet> <X.Y.Z> [...]"

[ "$(git branch --show-current)" = master ] || fail "not on master"
git diff --quiet HEAD || fail "there are uncommitted changes"
git fetch -q --tags origin
start=$(git rev-parse HEAD)
[ "$start" = "$(git rev-parse origin/master)" ] || fail "master differs from origin/master: push or pull first"

tags=() made=() files=() finished=
undo() {
  [ -z "$finished" ] || return 0
  echo "Not released; undoing the local changes." >&2
  [ ${#made[@]} -eq 0 ] || git tag -d "${made[@]}" >/dev/null
  git reset -q --keep "$start"
  [ ${#files[@]} -eq 0 ] || git checkout -q "$start" -- "${files[@]}"
}
trap undo EXIT

while [ $# -gt 0 ]; do
  kind=$1 version=$2
  shift 2
  [[ $version =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || fail "not a version like 1.2.3: $version"
  case $kind in
    keel) tag=v$version; manifests=(Cargo.toml) ;;
    protocol) tag=protocol/v$version; manifests=(crates/keel-plugin-protocol/Cargo.toml crates/keel-plugin-sdk/Cargo.toml) ;;
    dotnet) tag=plugin/dotnet/v$version; manifests=(crates/keel-dotnet/Cargo.toml) ;;
    *) fail "unknown kind: $kind" ;;
  esac
  ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null || fail "$tag exists already"
  old=$(sed -n 's/^version = "\(.*\)"/\1/p' "${manifests[0]}")
  [ "$(printf '%s\n' "$old" "$version" | sort -V | tail -1)" = "$version" ] || fail "$kind is already at $old"

  echo "$kind: $old -> $version"
  tags+=("$tag")
  files+=("${manifests[@]}")
  VERSION=$version perl -pi -e 's/^version = ".*"/version = "$ENV{VERSION}"/' "${manifests[@]}"
  if [ "$kind" = protocol ]; then
    # What Keel and a plugin tell each other, and the example for plugin authors.
    files+=(crates/keel-plugin-protocol/src/lib.rs README.md)
    VERSION=${version%.*} perl -pi -e 's/^(pub const VERSION: &str = )".*"/$1"$ENV{VERSION}"/' crates/keel-plugin-protocol/src/lib.rs
    VERSION=$version perl -pi -e 's|(tag = "protocol/v)[0-9.]+"|$1$ENV{VERSION}"|' README.md
  fi
done

# Nothing to commit if the versions were set before.
if ! git diff --quiet; then
  git commit -q -m "chore(release): ${tags[*]}" -- "${files[@]}"
fi
for tag in "${tags[@]}"; do
  git tag -a "$tag" -m "$tag"
  made+=("$tag")
done
for tag in "${tags[@]}"; do
  bash scripts/check-release.sh "$tag"
done

cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

git --no-pager show --stat --format='%n%h %s' HEAD
for tag in "${tags[@]}"; do
  printf '\n== Changelog of %s ==\n\n' "$tag"
  bash scripts/changelog.sh "$tag"
done
finished=yes
push="git push --atomic origin master ${tags[*]}"
answer=
if [ -t 0 ]; then
  read -r -p "Push and publish ${tags[*]}? [y/N] " answer
fi
if [ "$answer" = y ]; then
  $push
else
  echo "Ready, but not pushed. Publish with:"
  echo "  $push"
  echo "Or undo with:"
  echo "  git tag -d ${tags[*]} && git reset --keep $start"
fi
