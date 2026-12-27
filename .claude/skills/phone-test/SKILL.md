---
name: phone-test
description: Try a change on the maintainer's Android phone — take the APK that GitHub Actions built for the commit, install it over the app with adb, and give the steps to check by hand. Use before a pull request that changes the Android UI, its Rust side or its Kotlin plugins, or when asked to put a build on the phone.
argument-hint: "[branch or commit]"
---

# Test on the phone

The APK is built only in GitHub Actions (`AGENTS.md`, *Building and testing*). It goes over the maintainer's own
app, with their real databases on the phone.

1. **The run of this very commit.** The commit is pushed; `git rev-parse HEAD` is what the run was built from:
   `gh run list --workflow android.yml --commit <sha> --json databaseId,status,conclusion,event`.
   - More than one (a tag starts its own): the newest that succeeded.
   - No run: the push touched nothing the *Android* workflow watches (`paths` in `android.yml`), so there is nothing
     new for the phone. Start one by hand only if it is needed all the same, and never beside a running one.
   - Running: `gh run watch <id> --exit-status` in the background.
   - Failed: read `gh run view <id> --log-failed`. The Kotlin tests run after the upload, so an APK can be there
     all the same: say so.
2. **Download** into a new empty folder outside the checkout (the session's scratchpad):
   `gh run download <id> --name pswmanager-apk --dir <folder>`. Take
   `universal/release/app-universal-release.apk`. A debug APK there instead means that the signing secrets were
   missing: it does not install over the app, so stop.
3. **The phone:** `adb devices` lists one, as `device`. For `unauthorized` or none, ask for the cable, USB debugging or
   the prompt on the phone.
4. **Install:** `adb install -r <apk>`. **Never uninstall the app and never clear its data**, whatever adb proposes:
   that deletes its databases' working copies, with changes that are not synced yet, and its sign-ins. On
   `INSTALL_FAILED_UPDATE_INCOMPATIBLE` (another key) or `INSTALL_FAILED_VERSION_DOWNGRADE` stop and report.
   Then `adb shell dumpsys package io.github.olegg90.pswmanager` shows `versionName` and `lastUpdateTime`.
5. **The steps to check:** short, numbered, in Ukrainian, from the diff and the ticket's criteria: what to open, what to
   press, what should be seen. First the change, then what it could have broken nearby (unlock, sync,
   autofill). Ask for a made-up database wherever something is written or deleted.
6. **Look only where the maintainer looks:** adb screenshots may be black (`FLAG_SECURE`), and what they show is private.
   `adb logcat` only for a crash, by the app's process (`--pid`); quote the lines that matter, never the whole log.

What the maintainer confirms goes into the pull request and the ticket, with the phone and the commit; what they
did not try is named there as not checked.
