# Changelog

## Unreleased

Fixes #1: task verify checks now run in TEST instead of CODE (DEC-029).

- Guard: in CODE, refuse `todo verify` and any `todo done` that has neither `--defer-verify` nor `--no-verify`.
- Guard: split PowerShell commands with PowerShell quoting so backticks are treated as escapes rather than POSIX command substitutions.
- `phase run test`: after `test_cmd` passes, run `todo verify --wave` so every deferred task check runs once in TEST, keeping TEST open while any check fails.
- Worker brief, gate fix, and playbooks: close CODE tasks with `--defer-verify` when the installed `todo` supports it (or `--no-verify --force` on todo 1.3.0), and report CODE check failures with `todo stuck`.
- Guard: in LIVE_TEST, edits to files outside the repository and its linked worktrees are no longer blocked, so agents can keep notes and helper scripts elsewhere while live-testing.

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
