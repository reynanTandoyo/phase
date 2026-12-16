<!-- dossier-format: 1 -->
# FND-016 · phase leave refuses with 'cannot find the worktree' once git has unregistered a

- kind: finding
- status: approved
- created: 2026-12-16T13:42:30+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T13:42:30+01:00 by reyna
- valid-from: 2026-12-16T13:42:30+01:00
- task: T-130
- topic: architecture
- code: src/cmd/land.rs::find_worktree
- history: 2026-12-16T13:42:30+01:00 reyna via reyna - claude: created
- history: 2026-12-16T13:42:30+01:00 reyna via reyna - claude: approved

## Observation

phase leave refuses with 'cannot find the worktree' once git has unregistered a worktree, although the dispatch record still names its path and branch; leave must use the recorded path.

## Evidence

M16 live test 2026-12-16 in a scratch repo (git fallback, no Orca): phase leave T-001 from inside the worktree reported 'scheduled'; afterwards the worktree was unregistered, the folder empty, branch live/t-001 still present, no phase.exe process running, no left_at; a second phase leave refused with 'cannot find the worktree of T-001'.
