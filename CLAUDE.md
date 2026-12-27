@AGENTS.md

## Claude Code

- Step 5 of the workflow is `/code-review` against `main` for bugs and, where the maintainer's
  `/spec-review` skill is installed, that for the specs and these rules; step 6 is `/simplify`; the
  security review is `/security-review`. Their sub-agents run on the `sonnet` model.
- Sub-agents and parallel sessions never check out or switch branches in a shared checkout; work that
  needs its own branch gets its own worktree.
- SyncKit is edited only in its own repository, in a session started there. When a task here runs into
  SyncKit, keep the workaround here and draft the issue with the `synckit-steward` agent; give it the
  need as a capability, with the app's context only as an example. `.claude/settings.json` denies edits
  to SyncKit's checkout and Cargo's copy of it; from a worktree the hook `.claude/hooks/synckit-guard.mjs`
  does. SyncKit's folder is not added to sessions here.
- `.claude/skills` holds the sequences done again and again: `/phone-test` before a pull request that changes
  the Android app, `/after-merge` for step 8, `/release` (started by the maintainer only). The rules stay in
  `AGENTS.md`; a skill only puts them in order.
- Talk to the maintainer in Ukrainian; everything written into the repository stays in English.
- When an APK is waiting to be built, watch the run the push started (`gh run watch`) rather than
  dispatching another one.
