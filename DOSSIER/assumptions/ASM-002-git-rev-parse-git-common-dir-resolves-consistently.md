<!-- dossier-format: 1 -->
# ASM-002 · git rev-parse --git-common-dir resolves consistently across Windows PowerShell,

- kind: assumption
- status: approved
- created: 2026-12-15T00:05:08+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:08+01:00 by reyna
- valid-from: 2026-12-15T00:05:08+01:00
- state: confirmed
- tags: git,worktrees,windows,locking
- topic: concurrency
- settle-by: Windows linked-worktree integration test in M3 (src/git.rs + src/lock.rs).
- confirmed: 2026-12-15T08:59:19+01:00 by reyna
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: approved
- history: 2026-12-15T08:59:19+01:00 reyna via reyna - claude opus 5.5: confirmed — T-052 test linked_worktree_common_dir_is_the_same_in_every_shell: git, cmd.exe and pwsh from a linked worktree give the main .git as git-common-dir, equal to Repo::discover from both checkouts (phase run test, 715 passed, stamp 0b127e19)

## Assumption

git rev-parse --git-common-dir resolves consistently across Windows PowerShell, cmd.exe, and Git Bash for linked worktrees so all parallel workers lock and read the same state file.

## Reason

Windows path separators and MSYS path translation can occasionally differ between shells.

## Confirmation

T-052 test linked_worktree_common_dir_is_the_same_in_every_shell: git, cmd.exe and pwsh from a linked worktree give the main .git as git-common-dir, equal to Repo::discover from both checkouts (phase run test, 715 passed, stamp 0b127e19)
