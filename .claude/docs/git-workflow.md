# Git workflow

## Commit messages

- Conventional commits: `<type>(<optional scope>): <subject>`.
  Types: `feat`, `fix`, `refactor`, `perf`, `test`, `docs`, `style`, `build`, `ci`, `chore`, `revert`.
- Subject ≤ 50 characters, imperative, no trailing period.
- Body (optional, after a blank line): what changed and why. Nothing else.
- No `Co-Authored-By:` trailer and no tool or assistant attribution, in commits or PR bodies.
- Enforced by `.githooks/commit-msg`. Enable once per clone: `git config core.hooksPath .githooks`.

## Branches

- Main branch: `main`.
- Commit on the current branch. New feature work only: `feature/<topic>` from `main`, no ticket number.
- A feature lands in 4–5 commits max, grouped by deliverable, not one per task. Squash before handing over.
- A branch lands in `main` with `git merge --no-ff` (subject `Merge branch '<name>'`), never a fast-forward, so
  the graph shows what each branch brought. Delete the branch after the merge.

## What is never committed

- `docs/` (work in flight, git-ignored), `.superpowers/` (flow scratch space), `target*/`,
  simulator runtime state (`config/reprise.txt`, `config/historique.csv`).

## Conflicts

On a merge or rebase conflict: fix the files, `git add`, run the validate command, then STOP and hand back.
No `git rebase --continue` / `git merge --continue`, no manual commit, no `--quit`, no `git branch -f`.
