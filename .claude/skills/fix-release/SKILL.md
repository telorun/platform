---
name: fix-release
description: Run only when the user types /fix-release. Finds what is red on the release path from main (the Publish run, the release PR and its checks), fixes it with one PR into main, and watches CI until green. Never merges or publishes.
argument-hint: nothing (the newest Publish run on main and the open release PR), or a failing run / PR URL
---

The invocation authorizes a branch, its one commit, pushes, the PR and re-runs of failed jobs that publish nothing. Never merge, never publish: re-running or dispatching a release merge's `Publish` run publishes, so give the user the command. Follow `RELEASING.md`; there are no release branches, candidates or cherry-picks. Work in `.claude/worktrees/fix-release` (`git worktree add --detach .claude/worktrees/fix-release origin/main` when missing; the directory is not git-ignored here, so never stage it from the main checkout).

1. Check the newest `Publish` runs on `main` (`gh run list --workflow publish.yml --branch main`), the open release PR (head `release-version/main`, `chore(release): version`) and its checks, `Release PR results` (`release-checks.yml`) first.
2. A flake gets one re-run; a repeat is a defect. A failed job's log is readable before its run ends: `gh api --allow-escape-sequences repos/telorun/platform/actions/jobs/<id>/logs`. A missing credential is a notice and a skip, never a failure (`RELEASING.md` § *Credentials*); a job that needs one held by hand is the user's.
3. Fix every defect in one PR into `main`, through `/pr`'s rules (one commit, its fragments). A cause in `telo/` is Telo's: report it for `telorun/telo`, never patch it here. Merging the fix is the user's; the `Publish` run of that merge rebuilds the release PR.
4. Watch the PR until green (at most three fix rounds). Then:
   - a red release PR or `release-pr` job: the user merges the fix, and the rebuilt release PR's checks are the proof;
   - a failed release merge run whose cause is not the released code (the runner, a registry, a workflow or script under `.github/` or `scripts/`): once the fix is on `main`, tell the user `gh workflow run publish.yml -f commit=<merge sha>` (a re-run from the Actions page heals only what needs no fix, since it runs the old workflow);
   - one whose cause is the released code is never published again: the fix ships in the next release, which takes the next version.
5. Report briefly: what was red, causes, the PR, what is left for the user.
