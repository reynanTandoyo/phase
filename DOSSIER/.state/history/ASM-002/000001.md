<!-- dossier-format: 1 -->
# ASM-002 · git rev-parse --git-common-dir resolves consistently across Windows PowerShell,

- kind: assumption
- status: approved
- created: 2026-12-15T00:05:08+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:08+01:00 by reyna
- valid-from: 2026-12-15T00:05:08+01:00
- state: open
- tags: git,worktrees,windows,locking
- topic: concurrency
- settle-by: Windows linked-worktree integration test in M3 (src/git.rs + src/lock.rs).
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: approved

## Assumption

git rev-parse --git-common-dir resolves consistently across Windows PowerShell, cmd.exe, and Git Bash for linked worktrees so all parallel workers lock and read the same state file.

## Reason

Windows path separators and MSYS path translation can occasionally differ between shells.
