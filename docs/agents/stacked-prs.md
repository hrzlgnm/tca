# Stacked PRs

When a change builds on another open PR, stack it with
[`gh stack`](https://cli.github.com/manual/gh_stack) as a native GitHub stack
instead of basing a PR on another branch by hand.

* **One worktree per stack, not per branch.** `gh stack` checks out every
  branch of the stack while it rebases, and git refuses a branch that is
  checked out in another worktree. So a stack lives in a single worktree, and
  none of its branches may be checked out anywhere else. Create that worktree
  as `AGENTS.md` describes for the bottom branch, then run `gh stack init <branch>` in it.
  Adopt branches that already exist with `gh stack init <bottom> … <top>`.
  Take over a stack that exists only on GitHub with
  `gh stack checkout <pr-url>`.
* **Add a layer** with `gh stack add <branch>` from the stack's worktree.
* **Open or update the PRs** with `gh stack submit --open`. Without `--open`
  they come out as drafts, which this repo doesn't want (see **Workflow** in
  `AGENTS.md`).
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
