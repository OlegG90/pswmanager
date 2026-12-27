---
name: release
description: Cut a release of PswManager — the version pull request, then after its merge the tag and the check of what was published.
argument-hint: "[X.Y.Z]"
disable-model-invocation: true
---

# Release

The rules are in `AGENTS.md` (*Releases*, *Workflow*); this is their order. A release has two halves with the
maintainer's merge between them. Look at where things stand and start from there:

```
git fetch --tags
git show origin/main:Cargo.toml        # `version` in [workspace.package]
git tag --list 'v*' --sort=-v:refname  # the newest is first
gh pr list --state open
```

- `main` has the version of the newest tag: do **the version pull request**.
- `main` has a newer version than the newest tag: do **the tag**.
- A version pull request is open: say that it waits for the merge, and stop.

## The version pull request

1. Name what is merged since the last tag (`git log --first-parent --oneline vA.B.C..origin/main`), and any pull
   request still open that might belong in the release.
2. The version: the one given, else propose one with the reason (new functions raise the minor number, fixes
   and dependencies the patch number) and ask.
3. A ticket on the board, then the branch `chore/version-X.Y.Z` from the updated `main`. Raise `version` in the root
   `Cargo.toml`; `cargo check --workspace` brings `Cargo.lock` along. The diff is these two files, and in the
   lockfile only this workspace's packages.
4. Run `npm test`, `npm run typecheck` and `cargo audit`.
5. The pull request *Version X.Y.Z*: what the release brings, by what the user notices, with the pull
   requests' numbers; first anything that needs an action, such as updating every device; what was checked by
   hand and what was not. Then stop: merging is the maintainer's call.

## The tag

Pushing the tag publishes the release, and a published version is not taken back. Before it, all of these hold:

- `gh pr view <n> --json state` says `MERGED`, and `main` is synced;
- the checks of that commit on `main` are green (`gh run list --branch main --commit <sha>`);
- the tag does not exist yet, here or on GitHub.

Then name the version and the commit, and ask for a go-ahead unless the maintainer has just given one for this
version. After it:

```
git tag vX.Y.Z <sha>
git push origin vX.Y.Z
```

Watch the *Release* run the tag started (`gh run watch <id> --exit-status`, in the background). It builds for a while.

## What must be there at the end

- `gh release view vX.Y.Z --json isDraft,assets`: `pswm-x64.exe`, `pswm-arm64.exe` and
  `pswmanager-android.apk`, none of them empty.
- `gh api repos/{owner}/{repo}/actions/runs/<id>/artifacts`: `pswmanager-play`. The maintainer uploads it to the
  Play Console by hand.

If the run failed, report the failed step and its log. Never move or delete a tag, or a release, without the
maintainer's word. When all is there, close the ticket, and say what was not tried: a published exe or APK
that nobody has started is not checked.
