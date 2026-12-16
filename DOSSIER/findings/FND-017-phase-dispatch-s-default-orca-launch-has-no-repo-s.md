<!-- dossier-format: 1 -->
# FND-017 · phase dispatch's default Orca launch has no --repo, so Orca creates the worker w

- kind: finding
- status: approved
- created: 2026-12-16T13:42:30+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T13:42:30+01:00 by reyna
- valid-from: 2026-12-16T13:42:30+01:00
- task: T-131
- topic: config
- code: src/config.rs
- history: 2026-12-16T13:42:30+01:00 reyna via reyna - claude: created
- history: 2026-12-16T13:42:30+01:00 reyna via reyna - claude: approved

## Observation

phase dispatch's default Orca launch has no --repo, so Orca creates the worker worktree in the repository of the caller's Orca workspace, not in the repository phase dispatch runs in.

## Evidence

M16 live test 2026-12-16: phase dispatch T-001 run in a scratch repo from an Orca session whose workspace is the phase repo created worktree C:/Users/reyna/orca/workspaces/phase/t-001 in the phase repo; the worker found no matching task and stopped without changes. orca worktree create --help: 'If --repo is omitted, Orca infers the repo from the current Orca-managed worktree.'
