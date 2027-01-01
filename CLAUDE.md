# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Build & Development Commands

```bash
cargo build                          # Debug build
cargo build --release                # Release build (binary at target/release/foundry)
cargo test                           # Run all tests
cargo test --test git_test           # Run a specific test file
cargo test test_archive_branch       # Run a specific test by name
cargo clippy --all-targets -- -D warnings  # Lint, tests included (CI enforces zero warnings)
cargo fmt                            # Format all code
cargo fmt -- --check                 # Check formatting without modifying
cargo llvm-cov --summary-only        # Line coverage (CI fails below the floor in ci.yml)
cargo machete                        # Declared crates nothing uses (CI gates on it)
```

CI runs: fmt check, clippy, test, release build (all `--locked`) on Ubuntu x86_64 and arm64, macOS (plus an x86_64 macOS cross-build) and Windows — every platform release ships to — plus a coverage floor, `cargo audit`, `cargo machete`, a gitleaks secret scan and a workflow lint.

The workflow lint is actionlint (workflow mistakes, including shellcheck over `run:` blocks) and zizmor (workflow security). Run them locally, with the versions the shared actions in [`xiphux/workflows`](https://github.com/xiphux/workflows) pin:

```bash
actionlint
zizmor .
```

Both are clean, and each exception is recorded with its reasoning in `.github/actionlint.yaml` or `.github/zizmor.yml` — nearly all of them dist-generated `release.yml` content, ignored line by line so the hand-maintained Scoop jobs in that file are still covered. Every action is pinned to a commit SHA with the version in a trailing comment, which is what Renovate updates.

`rust-toolchain.toml` pins the compiler that CI and the release builds use, and Renovate proposes the next one, so new clippy lints fail that pull request instead of an unrelated one. Only rustup reads the file: a cargo from a distribution's packages ignores it. `.cargo/config.toml` holds back crate versions younger than three days, from cargo 1.100 on. To take one sooner, such as a security fix, set `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` for that `cargo update`.

`cargo audit` runs through `scripts/audit-new-advisories.sh`, which audits Cargo.lock at the commit and at a baseline — the last commit of the target branch (main, for a release tag) whose audit passed, which `audit-baseline` in [`xiphux/workflows`](https://github.com/xiphux/workflows) finds — and fails only on a vulnerability or warning the commit adds. One already on the base is a warning, because failing on those blocked every PR, related or not, and deadlocked two that each fixed one (hence `fetch-depth: 0` and `actions: read` on that job). In ci.yml the audit, the secret scan and the workflow lint are one job, `checks`, since each takes seconds and GitHub bills every job as at least a minute; the audit's steps come first and run unconditionally, and the rest run under `!cancelled()` so a red audit hides nothing. ci-gate.yml runs the same audit for every release, in its own `audit` job, and neither job defers to `gate`; a canary lock with a yanked crate checks that cargo audit's yank check is working. `cargo machete` runs beside `cargo audit` in the same job: both read the manifest rather than the build. It parses sources rather than compiling them, so a crate reached only through a macro or a `cfg` this platform skips can read as unused — that goes in `[package.metadata.cargo-machete]` in Cargo.toml with its reason, not behind `--skip-analysis`. Nothing needs it today.

Renovate proposes GitHub Actions and Cargo updates and merges patches (0.0.x included) and minors (except 0.x) once CI is green, so CI is the only gate those updates pass. Its configuration is the shared preset [`xiphux/renovate-config`](https://github.com/xiphux/renovate-config) (`default.json5`), which holds the cooldowns, the auto-merge policy, the timetable and the groups with their rationale; `.github/renovate.json5` extends it and keeps only what differs here (the `deps:` prefix and `prConcurrentLimit`). Updates follow a weekly timetable shared with the other repositories (see `schedule` in the preset): crate minors and patches come as one `production dependencies` PR on Fridays and one `test and build` PR on Thursdays, action updates as one PR on Saturdays, each opened in a six-hour slot, and lock file maintenance re-resolves `Cargo.lock` within the declared ranges on Mondays, auto-merging once CI is green, so transitive crates move even when nothing above them does. 0.x crates (chrono, libc, sha2 and others) stay out of those groups — a held 0.x minor would park the safe updates with it — and come as their own PRs on Sundays, with majors. Majors arrive as their own PRs and are never auto-merged — Renovate raises them alongside a crate's routine updates rather than in place of them — and they are not rebased while they sit, since nothing will merge them until someone decides. `major-upgrade-check.yml` and `dependabot-automerge.yml` did those jobs before and are now deleted, along with `.github/scripts/major-upgrade-issues.sh`: the weekly `major-upgrade` issues existed only because Dependabot could not offer a major without displacing that crate's routine updates. Security fixes come from Renovate too, as PRs that are never auto-merged; Dependabot's own security PRs are switched off in the repository settings, and its alerts stay on. Nothing wakes Renovate between its four-hourly runs: with a PR or two a week, a merged update's neighbours rebasing hours later costs nothing.

A merged update reaches users only in a release, so `release-due.yml` checks every Monday, and after each release, whether one is due and keeps a "Release due" issue open while it is: at once when main has fixed a vulnerability in the last release that is rated high or critical, or not rated, and after 30 days for any other change to the crates that ship (fixes for lower-rated and informational advisories included) or for entries waiting under `## Unreleased`. The check itself lives in [`xiphux/workflows`](https://github.com/xiphux/workflows), shared with the other repositories.

## Code Quality Rules

**Before committing or after completing a set of changes**, always run:
```bash
cargo fmt && cargo clippy --all-targets -- -D warnings
```
The pre-commit hook in `.githooks/` scans what is staged for secrets, refusing the commit without [gitleaks](https://github.com/gitleaks/gitleaks#installing), and checks the formatting. Turn it on once per clone: `git config core.hooksPath .githooks`.

This is mandatory — CI will reject unformatted code. Since there is no editor format-on-save in the Claude Code workflow, `cargo fmt` must be run explicitly before commits to avoid delayed CI failures.

### CHANGELOG.md is part of the change, not part of the release

A commit that adds, changes or fixes something a user can notice edits
`## Unreleased` in the *same commit*. `dist` builds each GitHub release's body
from the section matching the version being tagged, and it does **not** fail on
a missing one — it publishes an empty release. `tests/changelog_test.rs` is the
guard dist doesn't provide.

What earns a line: commands and flags, behaviour changes, bug fixes, config
keys, and anything that changes what happens on someone's machine. What does
not: refactors, tests, deps (see below), CI, docs, and internal work nobody can
perceive.
Nor **fixes to problems introduced earlier in the same unreleased version** — no
release carried the bug, so to a user the fix is not a change. A feature built
over ten commits gets *one* entry, written from the user's side, not ten.

Dependency updates get their entry at release instead, since Renovate merges
them without one. If the crates that ship changed since the last tag, the
version-bump commit adds a single line for all of them, naming only the
vulnerabilities fixed: `- Updated dependencies, fixing RUSTSEC-2026-0190 in
anyhow.` That line alone is enough for a release.

Keep entries to a line or two; `README.md` and `docs/` carry the detail.
Subheadings here are mostly descriptive and release-specific — `### New Agent
Support`, `### Quality of Life`, `### Permission Model`, `### Status
Monitoring`. That is the established style: of the 18 subheadings in the file,
14 are of that kind, and `### Added` has never been used once.
`### Changed` / `### Fixed` / `### Security` do appear and are fine to reach
for, but don't assume the four-heading vocabulary the sibling repositories use
— this file does not follow it.

At release, a `## vX.Y.Z` heading is inserted directly BELOW `## Unreleased`,
taking the entries that were under it, in the `chore: bump version to X.Y.Z`
commit — so the tag is cut on a changelog that already names its version.
`## Unreleased` stays, now empty, so there is always somewhere to add the next
entry:

```
## Unreleased

## v0.7.0

### Fixed
- the thing this release shipped

## v0.6.1
```

That commit also carries `Cargo.lock`, which the version bump rewrites, since
CI runs `cargo test --locked`.

Don't name the version any earlier — whether a release ends up a patch or a
minor depends on what lands before it. The test above asserts exactly this: the
version in `Cargo.toml` must have a section, so a bump without a changelog
entry fails CI before the tag exists. Its corollary is that a release with
nothing to say cannot be cut, because the new section would be empty. That is
deliberate. A release of dependency updates alone does have something to say:
the line described above.

`dist` selects the section matching the version being tagged and ignores
`## Unreleased` entirely — verified against `dist plan`, including with the
Unreleased section populated.

## Architecture

Foundry is a CLI that manages AI agent workspaces using git worktrees and terminal automation. It shells out to the `git` CLI (not libgit2) for all git operations.

### Module Hierarchy

- **`cli.rs`** — Clap command definitions. **`main.rs`** dispatches commands to workflow modules via `resolve_workspace()` and `load_config()` helpers (avoids boilerplate repetition).
- **`config/`** — Two-level TOML config: global (`~/.foundry/config.toml`) merged with project (`.foundry.toml`). Submodules:
  - `mod.rs` — `ResolvedConfig`, `merge_configs()`, config loading, `expand_tilde`
  - `agents.rs` — `AgentCapabilities` struct, `AGENT_REGISTRY`, `build_agent_command()`. Adding a new agent = one registry entry here.
  - `template.rs` — `TemplateVars`, `validate_template()`, `resolve_template()`. Variables (`{source}`, `{worktree}`, etc.) validated at parse time, resolved at runtime.
  - `validation.rs` — Known config key lists, `unknown_keys()` (returns the warnings for the caller to print), `validate_panes()`. Detects typos in TOML config files; a test pins the key lists to the serde structs.
  - `global.rs` / `project.rs` / `types.rs` — Serde structs for config deserialization.
- **`git.rs`** — Thin wrappers around `git` CLI via `run_git()`. All commands use `-C <path>` for explicit repo targeting.
- **`forge/`** — `Forge` trait (analogous to `TerminalBackend`) for PR operations. `GitHubForge` shells out to `gh` CLI. `detect_forge()` resolves the remote and returns the right implementation.
- **`terminal/`** — `TerminalBackend` trait with implementations for Ghostty, iTerm2, WezTerm, tmux, Zellij, Windows Terminal, and a bare fallback. The trait uses `open_workspace()` (not individual split/command calls) because some backends (Ghostty, iTerm2) need all pane references within a single script execution.
- **`workflow/`** — One module per command (start, open, finish, discard, restore, pr, checks, diff, edit, status). Each follows: validate → record state → run scripts → git ops → terminal ops → cleanup state. Shared cleanup logic lives in `cleanup.rs`.
- **`agent_hooks.rs`** — Per-agent workspace setup (Claude settings.local.json, worktree-scoped permissions, conversation detection), reached through each agent's `WorkspaceHooks` in the registry.
- **`agent_status.rs`** — The per-workspace agent status files the hook script writes, read by the status dashboard and removed by cleanup.
- **`process.rs`** — `run_checked()`: every external tool (git, gh, osascript, tmux, …) runs through it; a failure is a typed `CommandFailed` carrying the tool's stderr.
- **`prompt.rs`** — `confirm()` for `[y/N]` prompts, and the `Aborted` error a declined prompt returns, which `main` reports with exit status 1.
- **`github.rs`** — GitHub issue fetching (`gh issue view`), issue-to-prompt conversion, slugification for branch names.
- **`history.rs`** — JSONL-based activity log (`~/.foundry/history.jsonl`). Events: started, finished, discarded, restored, pr_created, pr_merged.
- **`registry.rs`** / **`state.rs`** — TOML-backed persistence for project registry (`~/.foundry/projects.toml`) and active workspace state (`~/.foundry/state.toml`). Both save via `fs_util::write_atomic`.
- **`fs_util.rs`** — `write_atomic()`: temp-file-plus-rename write. Used by `registry.rs`/`state.rs` so a concurrent reader (`status --watch` polls `state.toml` every 2s) can never observe a truncated file — both structs deserialize an empty file as "no entries" rather than failing.

### Key Design Constraints

- **Ghostty `new tab` bug**: Ghostty 1.x's `new tab` command succeeds but throws a spurious error. The backend works around this by running `new tab` in a separate `osascript` invocation with errors ignored, followed by a 500ms pause, then the layout script.
- **Terminal tab closing must be last**: When finish/discard runs from inside the worktree's tab, closing the tab kills the foundry process. All git cleanup and state persistence must complete before `close_tab()`. The exception is the worktree-removal recovery path, which closes the tab early to stop whatever is writing into the worktree — it is guarded on the process not running inside that worktree.
- **A partly-failed `git worktree remove` is not a failure**: git drops its registration under `.git/worktrees/` even when deleting the directory fails, so files a dev server recreated mid-delete leave nothing for a retry to remove. `git::worktree_registered` distinguishes that from a removal git refused outright; only the latter is fatal.
- **State recorded before setup scripts**: `start` writes workspace state before running setup scripts so that `discard` can clean up if setup fails partway through.
- **Config pane merging**: Global config defines pane layout structure. Project config can only override `command` and `env` for existing panes and opt in to `optional` panes. Projects cannot add new panes or change split relationships.
- **Branch archiving**: Branches with commits get archived with a datestamp suffix (`archive/branch-YYYYMMDD`). Branches with no commits are deleted outright to avoid clutter.

### Testing

Most modules have inline `#[cfg(test)]` unit tests. Integration tests in `tests/` create temporary git repos via `tempfile::TempDir`. The `init_test_repo()` helper (in git_test.rs and integration_test.rs) sets up a repo with an initial empty commit on `main`. Terminal and forge operations cannot be tested in CI (require a running terminal / `gh` auth).

- **`tests/e2e_test.rs`** runs the built binary against a throwaway repo, with `FOUNDRY_HOME` pointing at a temp dir and `FOUNDRY_TERMINAL=bare` (the pane command runs in the foreground and returns). A change to a command's behavior belongs here; its `Sandbox` helper sets up repo, config and git identity.
- **`tests/persisted_format_test.rs`** loads state, registry, trust, history and config files in `tests/fixtures/persisted`, written by foundry 0.6. Never regenerate them to make a test pass: a fixture that stops loading means existing users' files would too. Add a new fixture when a format gains fields.
- **`cli.rs`'s tests** pin every command's arguments, and completions for every shell. Update them alongside any CLI change.
