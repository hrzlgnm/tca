## Agent skills

### Issue tracker

Issues and specs live as GitHub issues in hrzlgnm/tca (gh CLI). See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: `GLOSSARY.md` at the repo root + `docs/adr/`. See `docs/agents/domain.md`.

## Commits and releases

PRs are squash-merged, and the PR title becomes the commit on `main`, so every PR title must be a [Conventional Commit](https://www.conventionalcommits.org/): `<type>(<optional scope>): <summary>`, with `!` before the colon for a breaking change. CI (`.github/workflows/pr-title.yml`) rejects other titles. Use branch commit messages of the same form too.

Types: `feat`, `fix`, `perf`, `revert`, `deps`, `docs`, `style`, `chore`, `refactor`, `test`, `build`, `ci`. Scopes are lowercase, e.g. `feat(sync): …`.

release-please keeps a release PR open that collects the changelog and bumps the version (`package.json`, `src-tauri/tauri.conf.json`, the workspace `Cargo.toml`, `Cargo.lock`). Merging it tags `v<version>` and creates a draft GitHub Release. Never bump versions or push tags by hand.
