---
name: release
description: Release Keel, the plugin protocol (with the SDK) or the .NET plugin - set the version, test, commit, tag and publish. Use when the user asks to release, publish or tag a new version.
---

# Release

Arguments: one or more pairs of kind and version, such as `keel 0.1.1` or `protocol 0.2.0 keel 0.2.0`. Kinds: `keel`, `protocol`, `dotnet`.

1. If the kind or the version is missing, show the commits since the last tag of that kind (`git log <tag>..HEAD --oneline`), propose a version and ask.
2. Run `scripts/release.sh <kind> <version> [...]`. It sets the versions, commits, tags, checks and tests, all locally, and undoes it if something fails. It needs the network and `~/.cargo`, so run it outside a sandbox if one blocks it. If it says that the protocol has to be released first, ask which version the protocol gets, then run it again with both.
3. Without a terminal the script does not push; it prints the command that does. Show the user what will be published, with the changelog the script printed, and run that command only after they agree: the tags start the pipelines, which publish to everyone.
4. Find the runs (`gh run list`), wait for them in the background, and report the releases. If a job "was not acquired by Runner", GitHub had no free machine: `gh run rerun <id> --failed`. The tag stays as it is.
5. Never move or delete a pushed tag. If a pipeline fails because of the code, tell the user; the fix gets the next version.
