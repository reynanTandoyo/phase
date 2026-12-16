<!-- dossier-format: 1 -->
# DEC-042 · Owner-accepted baseline of failures on the start commit; valid for one cycle

- kind: decision
- status: approved
- created: 2026-12-16T20:25:45+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T20:25:45+01:00 by reyna
- valid-from: 2026-12-16T20:25:45+01:00
- task: T-160
- tags: stamps,worktrees,owner
- topic: testing,state-machine
- code: src/cmd/baseline.rs, src/cmd/run.rs, src/guard/protect.rs, src/state.rs
- history: 2026-12-16T20:25:45+01:00 reyna via reyna - claude: created
- history: 2026-12-16T20:25:45+01:00 reyna via reyna - claude: approved

## Decision

phase baseline runs test_cmd on the cycle's start commit in a temporary detached worktree and records the failing PHASE-STEP steps as a proposed baseline; it runs in CODE or TEST and refuses when test_cmd reports no steps. Only the owner accepts it (phase baseline accept, interactive terminal, refused by the guard for agents). In TEST a run whose only failed steps are in the accepted baseline passes and is stamped, listing them as already failing before this cycle; any other failure still blocks. A baseline holds for one cycle: phase start clears it, and a new phase baseline replaces it and must be accepted again. phase status lists it.

## Reason

GitHub #5: failures already on the target branch blocked TEST and cost reruns. Owner acceptance keeps an agent from hiding a failure in the baseline.

## Rejected

A baseline without step lines: phase could not tell an old failure from a new one. A baseline kept across cycles: it would go stale without anyone looking at it again.
