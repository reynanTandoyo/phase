<!-- dossier-format: 1 -->
# DEC-035 · phase finish finds sub-folder Cargo workspaces, treats a clean failure as a warning and removes line-ending-only worktrees

- kind: decision
- status: approved
- created: 2026-12-16T11:33:25+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T11:33:25+01:00 by reyna
- valid-from: 2026-12-16T11:33:25+01:00
- task: T-084
- tags: finish,clean,worktrees,line-endings
- topic: state-machine
- code: src/cmd/finish.rs, src/presets.rs, src/config.rs, src/cmd/init.rs
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: approved

## Decision

Without a Cargo.toml at the repository root, the Rust preset clean runs cargo clean --profile dev --manifest-path for each Cargo.toml up to two folders deep that is not inside another one; with none found it is skipped with a line saying to set clean_cmd. An explicit clean_cmd always wins. When every worktree removal succeeded and only the clean step failed, phase finish exits 0 with a warning and clean.failed in JSON. A worktree whose only uncommitted changes are line endings of tracked files, with no untracked files, is removed; every kept worktree lists up to 5 changed paths. phase init writes the effective clean command as a comment.

## Reason

GitHub issue #3 point 5: in a repository with its Cargo workspace in crates/, finish ran cargo clean at the root, failed, and exited 1 after 42 successful removals; an agent reads exit 1 as a failed finish. 9 kept worktrees had only line-ending changes or notes and had to be checked one by one.

## Rejected

Skipping the clean without a root Cargo.toml: the build cache of the sub-folder workspace stays. A separate exit code for a clean failure: still reads as a failure to an agent.
