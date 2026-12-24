## Agent skills

### Issue tracker

Issues and specs live as GitHub issues in hrzlgnm/tca (gh CLI). See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context: `GLOSSARY.md` at the repo root + `docs/adr/`. See `docs/agents/domain.md`.

### Where things live

`src/` is the Svelte 5 UI, `src-tauri/` the Tauri app, `core/` the Rust core (ADR 0001) with the Radicale rig and fixtures in `core/tests/radicale/`. `research/` holds the research behind the decisions (crates, server capabilities, Tauri on Linux). Calendar and Time tracking are separate domains that never import each other (ADR 0024): `src/calendar/` (with `src/accounts/` and `src/preferences/`) and `src/time-tracking/` in the UI, `core/src/tracking.rs` with `core/src/tracking/` against the rest of the core. Only `src/week/`, the app shell (`src/App.svelte`, `src/Settings.svelte`, `src/Accounts.svelte`) and the test fakes put the two together; `src/update/` is the in-app update of `.deb` installs, part of neither; what both use lives in `src/shared/` and in the core's `api`, `http`, `logging`, `mutex` and `store`. `src/domain-boundary.test.ts` and `core/tests/domain_boundary.rs` enforce it. The throwaway week-view UI prototype stays on the `prototype/week-view` branch and is never merged; the variants it chose are recorded in ADR 0008.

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
* Claim an issue before working on it, and leave issues that already have an
  assignee, so parallel agents never take the same one (see **Claim** in
  `docs/agents/issue-tracker.md`).
* When implementing an issue, ensure it is closed by adding `Closes #<issue>`
  to the PR body, so GitHub auto-closes the linked issue on merge.

## Stacked PRs

When a change builds on another open PR, stack it with
[`gh stack`](https://cli.github.com/manual/gh_stack) as a native GitHub stack
instead of basing a PR on another branch by hand.

* **One worktree per stack, not per branch.** `gh stack` checks out every
  branch of the stack while it rebases, and git refuses a branch that is
  checked out in another worktree. So a stack lives in a single worktree, and
  none of its branches may be checked out anywhere else. Create that worktree
  as above for the bottom branch, then run `gh stack init <branch>` in it.
  Adopt branches that already exist with `gh stack init <bottom> … <top>`.
  Take over a stack that exists only on GitHub with
  `gh stack checkout <pr-url>`.
* **Add a layer** with `gh stack add <branch>` from the stack's worktree.
* **Open or update the PRs** with `gh stack submit --open`. Without `--open`
  they come out as drafts, which this repo doesn't want (see above).
* **After changing a lower branch** (review fixes, say), commit there, then
  run `gh stack sync` in the stack's worktree. It cascade-rebases the branches
  above and pushes them all with `--force-with-lease`. Never rebase and
  force-push the layers one by one. A warning that local `main` could not be
  updated is expected, because `main` is checked out in the primary
  checkout; sync rebases onto `origin/main` instead.
* **Make sure the push landed.** `gh stack sync` can report success without
  pushing a branch's newest commit, leaving the remote head behind the local
  one. `gh stack push` pushes every branch of the stack; after either, compare
  `git ls-remote origin refs/heads/<branch>` with `git rev-parse <branch>` for
  each branch, and push the stack again if any head is behind.

## UI controls

Every form control wears the app's field style, never the platform's bare
widget (ADR 0013, `docs/adr/0013-form-controls-wear-the-app-field-style.md`):
the tokens in `src/tokens.css` and the app's own rows; the accent-tinted
hover and focus ring belong to the app-drawn controls. A choice that opens a
menu uses the app's own listbox, never a native menu (`<select>`,
`<datalist>`): `ListPicker` for a picker, an inline chip listbox for a field
that also takes free text. Text, date and time fields stay native, dressed.
Reuse the existing field language before inventing one, and put a style both
components need in one shared module, never in two copies.

## Formatting and linting

When a change touches frontend code (`src/**`, including `.svelte` and
test files), format it before validation and committing — once, after
all edits for the change are in, never between rounds of edits (mid-way
formatting rewraps code and makes later exact-match edits miss). Run
`pnpm format` (or `pnpm exec prettier --write` on the touched files),
then confirm `pnpm format:check` passes. CI's Prettier job rejects
unformatted code, so a change is not ready to push until the check is
clean. Also run `pnpm check` (svelte-check): a type error in frontend
code fails CI's Frontend job the same way, and a plain `pnpm test`
does not typecheck.

Likewise, when a change touches Rust code (`core/**`, `src-tauri/**`),
run `cargo fmt --all` once after all edits are in (never between
rounds, for the same reason) before validation and committing, and
confirm `cargo fmt --all -- --check` passes. Also run CI's exact
clippy command, `cargo clippy --workspace --all-targets --locked --
-D warnings`: `--all-targets` is load-bearing (a plain `cargo clippy`
skips test code, so lint in tests slips through locally and only
fails in CI).

## Building and development

Needs Rust, [cargo-nextest](https://nexte.st/), pnpm, Docker and the WebKitGTK 4.1 dev libraries.

Development runs — `pnpm tauri dev` (including `--release`) and binaries built by hand with Cargo, debug or release profile — use the development identifier `com.github.hrzlgnm.tca.dev` instead of the release identifier, so they open a separate, empty Store under the development data directory (on Linux: `~/.local/share/com.github.hrzlgnm.tca.dev/`) and never touch the release Store. On Linux they can run side by side with the release app, and their window title reads “tca (dev)”. Deleting the development data directory resets development state; secrets are filed in the keyring under the effective app identifier, so development passwords and API keys never land where the release app reads them (credentials are entered separately in each). The webview's own cache still follows the configured identifier's directory; that is browser storage, not the Store or any secret. Only a `pnpm tauri build` bundle carries the release identifier; bundling without the updater's signing key needs `--no-sign`. Building by hand with the `custom-protocol` feature enabled (`cargo build --features tauri/custom-protocol`) deliberately re-targets the release Store — do not do that against real data.

## Testing

`pnpm test` needs nothing else. `cargo nextest run --workspace` needs the hermetic
Radicale rig for the server-backed suites (`account_setup`, `sync`, `replay`,
`radicale_rig`): start it with
`docker compose up -d --wait radicale` (seeded fixtures, on
`127.0.0.1:5233`), and rebuild it with `docker compose up -d --build --wait
radicale` after changing anything under `core/tests/radicale/`. Set
`TCA_TEST_RADICALE_URL` to use another instance; that instance must serve
the seeds from `core/tests/radicale/seed/` and the users from
`core/tests/radicale/users` (`tca` and `sync`). Without the rig those
suites fail with connection errors: that is the missing rig, not a code
regression. CI runs Radicale natively instead, on port 5232.

CI's `Rust test` leg runs the same command with `--locked --profile ci`
(`.config/nextest.toml`), which keeps going after a failure and kills hung
tests. Nextest runs each test in its own process; narrow a run with `-p
<package>`, `--test <binary>` or `-E 'test(<name>)'`. It exits 100 when a test
fails, 101 when the build fails and 4 when no test matched, where `cargo test`
exits 101 for any failure. Never add retries for a flaky test: fix it, or, if
the rig-backed suites flake when run concurrently, bound them with a
`[test-groups]` entry.

Nextest does not run doctests or the `reminder_projection` benchmark: use
`cargo test --workspace --doc` and
`cargo bench -p tca-core --bench reminder_projection`. Never pass
`--all-targets` or `--benches` to nextest: it would run the benchmark as a test.

## Spelling

CI spell-checks the repo with [typos](https://github.com/crate-ci/typos); run `typos` at the repo root to check locally. Fix real typos; add true false positives to `typos.toml` with a comment saying why.

## Commits and releases

PRs are squash-merged, and the PR title becomes the commit on `main`, so every PR title must be a [Conventional Commit](https://www.conventionalcommits.org/): `<type>(<optional scope>): <summary>`, with `!` before the colon for a breaking change. CI (`.github/workflows/ci.yml`) rejects other titles. Use branch commit messages of the same form too.

Types: `feat`, `fix`, `perf`, `revert`, `deps`, `docs`, `style`, `chore`, `refactor`, `test`, `build`, `ci`. Scopes are lowercase, e.g. `feat(sync): …`.

release-please keeps a release PR open that collects the changelog and bumps the version (`package.json`, `src-tauri/tauri.conf.json`, the workspace `Cargo.toml`, `Cargo.lock`). Merging it tags `v<version>` and creates a draft GitHub Release. `release.yml` then builds the `.deb` and the plain binary, signs what the AUR packages download and the updates `.deb` installs fetch (`latest.json`, with the updater key in `TAURI_PRIVATE_KEY`), publishes the release once all of that has succeeded, and publishes `tca-calendar` and `tca-calendar-bin` to the AUR. The setup is adapted from `hrzlgnm/zux`. Never bump versions or push tags by hand. On the release PR, CI's `Lockfile fresh` job fails while `cargo update` would still change `Cargo.lock`: merge a Renovate lock file maintenance PR first.
