<!-- dossier-format: 1 -->
# FND-015 · phase leave without Orca leaves an empty folder and the task branch behind when

- kind: finding
- status: approved
- created: 2026-12-16T13:42:30+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T13:42:30+01:00 by reyna
- valid-from: 2026-12-16T13:42:30+01:00
- task: T-129
- topic: architecture,concurrency
- code: src/worktree_ops.rs, src/cmd/land.rs
- history: 2026-12-16T13:42:30+01:00 reyna via reyna - claude: created
- history: 2026-12-16T13:42:30+01:00 reyna via reyna - claude: approved

## Observation

phase leave without Orca leaves an empty folder and the task branch behind when the worker's shell is still in the worktree: git unregisters the worktree but cannot delete the busy folder, and the detached phase leave --wait re-resolves the worktree with git, fails, and exits.

## Evidence

M16 live test 2026-12-16 in a scratch repo (git fallback, no Orca): phase leave T-001 from inside the worktree reported 'scheduled'; afterwards the worktree was unregistered, the folder empty, branch live/t-001 still present, no phase.exe process running, no left_at; a second phase leave refused with 'cannot find the worktree of T-001'.
