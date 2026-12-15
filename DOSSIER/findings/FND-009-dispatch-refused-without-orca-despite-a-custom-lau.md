<!-- dossier-format: 1 -->
# FND-009 · Dispatch refused without Orca despite a custom launcher, and ignored todo dependencies

- kind: finding
- status: approved
- created: 2026-12-15T21:54:23+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T21:54:23+01:00 by reyna
- valid-from: 2026-12-15T21:54:23+01:00
- task: T-065
- software: phase,orca,todo
- topic: cli
- code: src/cmd/dispatch.rs, src/gates.rs, src/next.rs
- history: 2026-12-15T21:54:23+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T21:54:23+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

With Orca off PATH and a level mixing a default-template runner and a custom-launcher runner, phase dispatch refused with prereq_missing instead of trying the custom runner; and phase status suggested phase dispatch for open tasks whose todo dependencies were still open.

## Evidence

M11 LIVE_TEST temp repo with Orca removed from PATH and a git worktree add launcher
