## Agent skills

### Issue tracker

Issues and specs live as GitHub issues in hrzlgnm/tca (gh CLI). See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: `GLOSSARY.md` at the repo root + `docs/adr/`. See `docs/agents/domain.md`.

## Workflow

* Before making any change for a new task, run `git fetch origin`, then
  `git worktree add --no-track -b <branch> ../tca-wt-<topic> origin/main`: a
  worktree created for this task, never one left from an earlier task, on a
  new branch cut from `origin/main`. `--no-track` keeps the branch from
  tracking `main`; publish it with `git push -u origin <branch>`.
* Do all edits in the task's worktree, leaving the primary checkout as is.
  Continue an open pull request's branch where `git worktree list` shows it
  checked out; if nowhere, recreate a worktree with
  `git worktree add ../tca-wt-<topic> <branch>`.
* Changes land via pull requests against `main`; never push to `main` directly.
* Each branch/PR carries one logical change. Never mix unrelated edits
  (code, CI, docs, deps) in one branch — split them into separate PRs.
* Before opening a PR, proofread the title/body plus any new user-facing text.
* Open PRs ready for review, never as drafts (no `gh pr create --draft`),
  even when a tool or default suggests a draft. If a PR was opened as a
  draft, mark it ready with `gh pr ready <number>`.
* When implementing an issue, ensure it is closed by adding `Closes #<issue>`
  to the PR body, so GitHub auto-closes the linked issue on merge.

## Spelling

CI spell-checks the repo with [typos](https://github.com/crate-ci/typos); run `typos` at the repo root to check locally. Fix real typos; add true false positives to `typos.toml` with a comment saying why.

## Commits and releases

PRs are squash-merged, and the PR title becomes the commit on `main`, so every PR title must be a [Conventional Commit](https://www.conventionalcommits.org/): `<type>(<optional scope>): <summary>`, with `!` before the colon for a breaking change. CI (`.github/workflows/pr-title.yml`) rejects other titles. Use branch commit messages of the same form too.

Types: `feat`, `fix`, `perf`, `revert`, `deps`, `docs`, `style`, `chore`, `refactor`, `test`, `build`, `ci`. Scopes are lowercase, e.g. `feat(sync): …`.

release-please keeps a release PR open that collects the changelog and bumps the version (`package.json`, `src-tauri/tauri.conf.json`, the workspace `Cargo.toml`, `Cargo.lock`). Merging it tags `v<version>` and creates a draft GitHub Release. Never bump versions or push tags by hand.
