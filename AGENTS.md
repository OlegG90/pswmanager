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
| `tools/sic2kdbx` | separate SafeInCloud → KDBX converter |

## Rules

- **The repository is public.** Before every commit and push, check each changed file for private data:
  no real databases, exports, passwords, key files, tokens, personal paths or e-mail addresses. Tests and
  examples use made-up data only. Secrets never go into issues, PRs, logs or chat.
- **English** for everything in the repository: code, comments, docs, commit messages, PRs, issues.
- **Specs change with the code.** A change in behaviour updates `docs/spec.md` and / or
  `docs/spec-android.md` in the same branch, with the issue number (`#123`) where it helps.
- Write like the surrounding code: its naming, comment density and style (comments say why, in full
  sentences). Keep each file's line endings (some files are CRLF).
- Delete or overwrite files, branches or data only when the maintainer has confirmed it.

## SyncKit

[SyncKit](https://github.com/OlegG90/synckit) is the sync library shared with Book Reader. PswManager
moves onto it in parts (SyncKit's spec §10: WebDAV and a folder in step 3, the clouds in step 4, with the
KeePass merge as the app's class A hook). `crates/core` takes it by tag, like Book Reader does. A database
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
  SyncKit with the *Request from an app* form. Describe the capability, not this app: no databases,
  entries, KDBX or KeePass in it. Name another app that could use it, or say there is none.
- Don't design SyncKit's API in this repository's PRs. Once SyncKit has a tag with the change, a PR here
  bumps the tag, removes the workaround and updates this app's row in SyncKit's `docs/consumers.md`.
- **Keeping up with SyncKit is this app's work.** SyncKit's CI does not build PswManager, and a new minor
  version (0.x) may break its API. The app stays on its tag until a PR here moves it; that PR makes the
  changes listed in the *Apps* section of SyncKit's PRs since the old tag. Layouts and credential keys
  already in stores never change without a migration on SyncKit's side.

## Workflow

Every change goes through a branch and a pull request; nothing is committed to `main` directly.

1. **Sync:** `git fetch`, switch to `main`, `git pull --ff-only`. Uncommitted changes in the checkout:
   stop and ask; never stash or discard them silently.
2. **Branch** from the updated `main`: `feat/…`, `fix/…`, `docs/…`, `chore/…`. When another agent may be
   working in the same checkout, use a separate `git worktree` instead of switching its branch.
3. **Implement** on that branch, with tests where the core changes, and the specs updated.
4. **Review** the branch diff for bugs and fix what the review confirms.
5. **Simplify:** a quality pass over the diff, with no change in behaviour.
6. **Pull request** against `main`: what changed and why, how it was verified (tests, and what was
   checked by hand on which device), and any breaking change (renamed commands, settings migrations).
   Reference the issue (`Closes #123`).
7. **Merging is the maintainer's call.** After the merge: sync `main` and delete the branch, locally and
   on GitHub.

## Building and testing

```
npm install
npm test                      # vitest, then cargo test
npx tsc --noEmit              # Windows UI types
npx tsc --noEmit -p apps/android/ui   # Android UI types
cargo clippy --all-targets
npm run build                 # Windows: target/release/pswm.exe
npm run cleanup               # removes builds and generated files (target, dist, …)
```

- `npm run build` fails while `pswm.exe` runs (the tray icon included): close it first.
- Building for Windows on ARM64 (this PC's own target, or `build:arm64`) needs LLVM (`winget install
  LLVM.LLVM`): SyncKit brings ring, which compiles C with clang; `.cargo/config.toml` points at it.
- CI (`.github/workflows/ci.yml`) runs `tsc` (the Windows UI only), `npm test` and `clippy` on every pull
  request and every push to `main`; `audit.yml` runs `cargo audit` and `npm audit` there and weekly. Type-check
  the Android UI yourself.
- **The Android APK is built only in GitHub Actions** (workflow *Android*): its native dependencies need
  the NDK's clang, so `cargo check` for the Android target does not run on a Windows PC. A push to any
  branch that touches the Android app, the core or the root manifests and lockfiles starts the build by
  itself; starting it by hand as well cancels one of the two runs. The artifact `pswmanager-apk` holds
  `universal/release/app-universal-release.apk` (a debug APK where the signing secrets are missing, as
  on forks); install it with `adb install -r <apk>`.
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
2. After it is merged: `git tag vX.Y.Z` on `main` and `git push origin vX.Y.Z`.
3. The *Release* workflow checks the tag matches the version and publishes `pswm-x64.exe`,
   `pswm-arm64.exe` and `pswmanager-android.apk`. Make sure all three are on the release.
4. The same run keeps `pswmanager-play.aab` (the Google Play build) as its artifact `pswmanager-play`, not on
   the release; it is uploaded to the Play Console by hand.
