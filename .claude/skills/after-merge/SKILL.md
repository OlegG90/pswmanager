---
name: after-merge
description: What follows a merged pull request of PswManager — check the merge, sync main, remove the branch and its worktree, close the ticket and compare the board with GitHub. Use when the maintainer says that a pull request is merged ("змержив", "merged").
argument-hint: "[pull request number]"
---

# After a merge

The rules are in `AGENTS.md` (*Workflow*, step 8, and *Board*). Without a number, take the pull request this
session worked on; if that leaves more than one, ask.

1. **Is it merged?** `gh pr view <n> --json state,mergeCommit,headRefName,headRefOid`. Go on only at `MERGED`.
2. **Is everything in it?** `git fetch --prune`, then `git merge-base --is-ancestor <branch> origin/main`. If the
   branch has commits that `main` lacks, they were pushed late or never: stop, name them, delete nothing.
3. **Sync `main`** in the main checkout: `git status -sb`, then `git pull --ff-only`. With uncommitted changes there,
   or another branch checked out, stop and ask.
4. **The worktree** made for this task, if there is one: `git -C <path> status --short --ignored`.
   - Changed or untracked files, or ignored ones that are not generated (`.dev-data`, a database,
     `docs/security-audit`): stop and ask.
   - Only generated ones (`node_modules`, `target`, `dist`): `rm -rf <path> && git worktree remove <path>`; on Windows
     git alone follows links and deletes what they point to.
   - Leave alone a worktree of another session, and one the Claude app made for its session.
5. **The branch:** `git branch -d <branch>`, never `-D`. On GitHub `git push origin --delete <branch>`, unless the
   fetch showed that it is gone.
6. **Other open pull requests** of this session that waited for this one: merge `origin/main` into their branches,
   check, push.
7. **The board:** by the `AGENTS.md` beside it. The ticket to `done` with its end date and the pull request's link,
   the criteria that are met ticked; a check by hand that is still open keeps the ticket open. Then the
   milestone and the stages table, compared with `gh pr list` and `gh issue list`.
8. **`main` after the merge:** `gh run list --branch main --limit 5`. Report a red run; don't wait for a running one.

Report in a few lines: what is in `main`, what was removed, what is still open.
