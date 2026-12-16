# Changelog

## Unreleased

Fixes #1: task verify checks now run in TEST instead of CODE (DEC-029).

- Guard: in CODE, refuse `todo verify` and any `todo done` that has neither `--defer-verify` nor `--no-verify`.
- Guard: split PowerShell commands with PowerShell quoting so backticks are treated as escapes rather than POSIX command substitutions.
- `phase run test`: after `test_cmd` passes, run `todo verify --wave` so every deferred task check runs once in TEST, keeping TEST open while any check fails.
- Worker brief, gate fix, and playbooks: close CODE tasks with `--defer-verify` when the installed `todo` supports it (or `--no-verify --force` on todo 1.3.0), and report CODE check failures with `todo stuck`.
- Guard: in LIVE_TEST, edits to files outside the repository and its linked worktrees are no longer blocked, so agents can keep notes and helper scripts elsewhere while live-testing.
- `phase dispatch` passes `--repo path:<main checkout>` to the default Orca launch (`{repo}` in the template), so Orca never creates a worker in another repository.
- `phase leave` and its detached `--wait` retry find a worktree that git only half removed (from the recorded worktree path), and finish it instead of failing.

### Added

- `phase land <id> [--note ..]`: a worker's finish in CODE. It rebases the task branch onto the target branch, runs `land_check_cmd` in the worktree, fast-forwards the target in the main checkout, pushes it when it has an upstream, and runs `todo done` for the task with the deferred check. A rebase conflict changes nothing (DEC-037).
- `phase leave <id>`: removes the task worktree and branch after the land, through `orca worktree rm --delete-branch` when Orca manages the worktree and through `git worktree remove` and `git branch -d` otherwise. A detached `--wait` retries while the folder is in use (DEC-037).
- `land_check_cmd` in `phase.toml`: the command `phase land` runs after the rebase. The presets default to `cargo check --all-targets` (Rust) and `flutter analyze` (Flutter). A change to it needs the owner, like `clean_cmd` (DEC-037).

### Changed

- The worker brief finishes with `phase land` and `phase leave` instead of `todo done`, and the orchestrator playbook no longer merges worker branches: it dispatches each task as soon as its dependencies have landed and resolves the land conflicts that workers report (DEC-037).
- `phase dispatch` removes the worktrees of landed tasks whose workers could not leave, and `phase status` shows which dispatched tasks have landed and left (DEC-037).

## 0.2.0 (2026-12-15)

The release after the first live cycles: phase now runs its own repository.

- Antigravity: the guard reads the real `toolCall` hook payload, answers with a strict `deny`, and installs as a user-level hook group because Orca-launched sessions never load workspace hooks (DEC-022).
- Level 4 on Antigravity runs `gemini-4-neon-xhigh` without an effort flag; an `[agents]` entry may leave `effort` out (DEC-023).
- The guard matches blocked commands only where a command starts, also inside `bash -c`, `cmd /c`, `pwsh -Command` and `$(...)`, so a `todo add --verify "cargo test"` is no longer denied.
- Configured `test_cmd` and `build_cmd` are blocked in CODE even without presets.
- `phase finish` removes the merged, clean worktrees that `phase dispatch` started and then runs the clean command; manual worktrees are left alone (DEC-024, DEC-026).
- `clean_cmd` with preset defaults (`cargo clean --profile dev` for Rust, `flutter clean` for Flutter) and `phase run clean` in DONE or OFF.
- `phase status` reports the build-cache size against `max_build_cache_gb` (default 20), reuses a measurement younger than 10 minutes, and takes `--refresh-cache`.
- Pluggable worker launcher: `[runners.<name>] launch` and `installed_check`; Orca is the default, not a requirement (DEC-025). Dispatch falls back to a custom launcher when Orca is missing.
- The DONE gate checks only worktrees started by `phase dispatch` (DEC-026).
- Dispatch and the gate hints respect todo dependencies.
- Every bug filed during LIVE_TEST needs a dossier finding linked with `dossier found --task <id>`; the LIVE_TEST -> DONE gate refuses until each has one, drafts included (DEC-027). The playbooks, skill and next steps say so.
- A custom launcher's worktree is recorded when its folder or its branch's last segment is the task ID, so `phase finish` can remove it.

## 0.1.0

First version: the CODE -> TEST -> BUILD -> LIVE_TEST -> DONE state machine with HEAD stamps, the `phase guard` PreToolUse hook for Claude Code and Antigravity, `phase.toml` with stack presets and an owner-accepted frozen copy, the hash-chained journal, mixed Claude Code and Antigravity worker dispatch per todo level, and the hooks, skill and agents installers.
