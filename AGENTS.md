# Working on PswManager

Instructions for coding agents (and people) changing this repository. `CLAUDE.md` adds what is specific
to Claude Code.

## The project

A password manager on top of a KeePass (KDBX 4) file that also opens in KeePassXC and Keepass2Android:
a tray app for Windows and an app for Android. The specifications are the source of truth:
[docs/spec.md](docs/spec.md) (Windows and what both share) and [docs/spec-android.md](docs/spec-android.md).

| Path | What |
|---|---|
| `crates/core` | Rust core shared by both apps: the database, editing, sync, import (CXF), WebAuthn |
| `src-tauri` | Windows app (Tauri 2), the `pswm` binary |
| `src` | Windows UI (TypeScript, no framework); the parts both UIs share live here too |
| `apps/android/src` | Android app's Rust side (Tauri 2 commands, JNI) |
| `apps/android/ui/src` | Android UI; imports the shared parts from `src/` |
| `apps/android/gen/android` | Gradle project and Kotlin plugins (made by `tauri android init`, kept and edited by hand) |
| `docs` | specs, research notes, design mockups |
| `tools/git-guard.mjs` | what git's hooks (`.githooks`) check before a commit and a push |
| `tools/sic2kdbx` | separate SafeInCloud → KDBX converter |

## Rules

- **The repository is public.** Before every commit and push, check each changed file for private data:
  no real databases, exports, passwords, key files, tokens, personal paths or e-mail addresses. Tests and
  examples use made-up data only. Secrets never go into issues, PRs, logs or chat. Git's hooks
  (`.githooks`, `tools/git-guard.mjs`) stop the plain cases, and commits and pushes to `main`; they don't
  replace the check. Never go around them with `--no-verify`.
- **English** for everything in the repository: code, comments, docs, commit messages, PRs, issues.
- **Specs change with the code.** A change in behaviour updates `docs/spec.md` and / or
  `docs/spec-android.md` in the same branch, with the issue number (`#123`) where it helps.
- Write like the surrounding code: its naming, comment density and style (comments say why, in full
  sentences). Keep each file's line endings (some files are CRLF).
- Delete or overwrite files, branches or data only when the maintainer has confirmed it.

## SyncKit

[SyncKit](https://github.com/OlegG90/synckit) is the sync library shared with Book Reader. `crates/core`
takes it by tag, like Book Reader does. A database
in a folder, on a WebDAV server, in a cloud or in an Android document syncs through SyncKit's class A
(`crates/core/src/file_sync.rs`), with the KeePass merge as the app's hooks; the clouds' stores are
SyncKit's (`crates/core/src/clouds.rs`), their sign-in still the app's (`oauth.rs`). Android's documents
go through SyncKit's document store (`crates/core/src/documents.rs`).

- **New stores are written in SyncKit, not here.** A store PswManager needs is the trigger to move that
  part onto SyncKit.
- **Change SyncKit there, never here:** not in Cargo's git cache, not through a path dependency, not by
  copying its code into the app.
- When the app needs something SyncKit doesn't give: solve it in the app first, behind SyncKit's
  existing interfaces, with a comment `SYNCKIT-CANDIDATE: <what is missing>`; then file an issue in
  SyncKit with the *Feature request* form. Describe the capability, not this app: no databases,
  entries, KDBX or KeePass in it. Say why the present API does not do it and what the smallest form would be.
- Don't design SyncKit's API in this repository's PRs. Once SyncKit has a tag with the change, a PR here
  bumps the tag and removes the workaround. SyncKit does not track which apps use it, or on which tag.
- **Keeping up with SyncKit is this app's work.** SyncKit's CI does not build PswManager, and a new minor
  version (0.x) may break its API. The app stays on its tag until a PR here moves it; that PR makes the
  changes listed in the *Compatibility* section of SyncKit's PRs since the old tag. Layouts and credential keys
  already in stores never change without a migration on SyncKit's side.

## Workflow

Every change goes through a branch and a pull request; nothing is committed to `main` directly.

0. **Record first, then do.** The task has a ticket on the board (below) before the first edit: `todo`, with
   a description and acceptance criteria. Set it to `progress`, with the start date, before starting. No
   ticket, no work; a small fix needs one line. Work found on the way gets a ticket of its own. Whoever has
   no access to the board describes the task in an issue or in the pull request instead.
1. **Requirements.** Work out what changes for the user, what is unclear, and whether it contradicts the
   specs. Ask before writing code. New screens and changed layouts are shown as a mockup first.
2. **Sync:** `git fetch`, switch to `main`, `git pull --ff-only`. Uncommitted changes in the checkout:
   stop and ask; never stash or discard them silently.
3. **Branch** from the updated `main`: `feat/…`, `fix/…`, `docs/…`, `chore/…`; `spike/…` for throwaway
   probes. When another agent may be working in the same checkout, use a separate `git worktree` instead of
   switching its branch.
4. **Implement** on that branch, with tests where the core changes, and the specs updated.
   Check the result in the running app.
5. **Review** the branch diff for bugs and against the specs, and fix what the review confirms.
   A change to data, keys or access gets a security review as well.
6. **Simplify:** a quality pass over the diff, with no change in behaviour.
7. **Pull request** against `main`, never against another branch: what changed and why, how it was verified
   (tests, and what was checked by hand on which device), what was not, and any breaking change (renamed
   commands, settings migrations). Reference the issue if there is one (`Closes #123`). The checks must be
   green; a red one is fixed, not bypassed.
8. **Merging is the maintainer's call.** After the merge: check that the commit is in `main`, sync it, delete
   the branch, locally and on GitHub, and set the ticket to `done`, with the end date.

Pull requests of Dependabot need no ticket. They are merged by the maintainer once the checks are green; one
that needs changes in the code gets a ticket first.

A milestone closes when the maintainer has walked its scenario in a real build, not when the tests pass.

## Board

The tickets are in the maintainer's Obsidian vault `myVault`, in Ukrainian, in the folder
`40 Проєкти/PswManager/Board`; its rules are in the `AGENTS.md` beside it. The board holds the plan and the
status, GitHub issues describe the larger tasks.

## Building and testing

```
npm install
git config core.hooksPath .githooks   # once per clone: git's checks before a commit and a push
npm test                      # vitest, then cargo test
npm run typecheck             # types of the Windows UI, then of the Android UI
cargo clippy --all-targets
npm run build                 # Windows: target/release/pswm.exe
npm run build:fast            # without LTO, to try a change: target/fast/pswm.exe
npm run clean                 # removes builds and generated files (target, dist, …)
```

- `npm run build` fails while `pswm.exe` runs (the tray icon included): close it first.
- `npm run build:fast` rebuilds in seconds after an edit, `npm run build` in minutes. Try changes in the fast
  build; releases come from the full one. An app started from `target` keeps settings of its own for each build.
- Building for Windows on ARM64 (this PC's own target, or `build:arm64`) needs LLVM (`winget install
  LLVM.LLVM`): SyncKit brings ring, which compiles C with clang; `.cargo/config.toml` points at it.
- `npm run clean` (also `cleanup`) removes the list in `tools/cleanup.mjs`. It keeps `node_modules`, the
  Python venv of `sic2kdbx` and local data in the checkout, `.dev-data` included: there an app started from
  `target` keeps its settings.
- CI (`.github/workflows/ci.yml`) runs `npm run typecheck`, `npm test` and `clippy` on every pull request and
  every push to `main`, and shows that both UIs build again after `npm run clean`; `audit.yml` runs
  `cargo audit` and `npm audit` there and weekly.
- **The Android APK is built only in GitHub Actions** (workflow *Android*): its native dependencies need
  the NDK's clang, so `cargo check` for the Android target does not run on a Windows PC. A push to any
  branch that touches the Android app, the core or the root manifests and lockfiles starts the build by
  itself; starting it by hand as well cancels one of the two runs. The artifact `pswmanager-apk` holds
  `universal/release/app-universal-release.apk` (a debug APK where the signing secrets are missing, as
  on forks); install it with `adb install -r <apk>`. The app's id is `io.github.olegg90.pswmanager`. Never
  uninstall it from the maintainer's phone or clear its data to get a build on: its databases' working
  copies go with it, and changes that are not synced yet.
- The **Google Play build** (#394) is the same code without All files access (`PSWM_PLAY_BUILD=true`). To
  try it, start the *Android* workflow by hand with *play* on: its APK replaces the usual one in the
  artifact, beside `pswmanager-play-aab`. It needs the release key's secrets (no Play build on a fork).
- The Kotlin unit tests (`apps/android/gen/android/app/src/test`, plain JVM, no Android classes) run in
  the same workflow, after the APK.
- Check changes to the Android UI or its Kotlin plugins on a real phone before the pull request.

## Releases

Version tags and releases are cut from `main` after the merge, never from a branch.

1. A pull request from `chore/version-X.Y.Z` raises `version` in the root `Cargo.toml`
   (`[workspace.package]`); `Cargo.lock` follows.
2. After it is merged and the checks on `main` are green: `git tag vX.Y.Z` on `main` and
   `git push origin vX.Y.Z`.
3. The *Release* workflow checks the tag matches the version, runs the tests and the builds at the same time and,
   once all of them passed, publishes `pswm-x64.exe`, `pswm-arm64.exe` and `pswmanager-android.apk`. Make sure all
   three are on the release. If a job failed, nothing is published: *Re-run failed jobs* goes on from there.
4. The same run keeps `pswmanager-play.aab` (the Google Play build) as its artifact `pswmanager-play`, not on
   the release; it is uploaded to the Play Console by hand.
