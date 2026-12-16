<!-- dossier-format: 1 -->
# DEC-039 · The cycle's tasks include in-scope tasks created during the cycle

- kind: decision
- status: approved
- created: 2026-12-16T20:25:11+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T20:25:11+01:00 by reyna
- valid-from: 2026-12-16T20:25:11+01:00
- task: T-160
- tags: verify,todo,stamps
- topic: state-machine
- code: src/state.rs, src/cmd/run.rs, src/cmd/status.rs
- history: 2026-12-16T20:25:11+01:00 reyna via reyna - claude: created
- history: 2026-12-16T20:25:11+01:00 reyna via reyna - claude: approved

## Decision

The cycle's tasks are the tasks open at phase start, the tasks dispatched during the cycle, and every task created during the cycle (ID above the highest at phase start) that is in the cycle's scope. phase run test and phase status use the same list.

## Reason

T-158 and T-159 were added and closed during M21 without a dispatch; DEC-038's list left them out, so T-159's check never ran.
