<!-- dossier-format: 1 -->
# DEC-099 · Tasks waiting for the built-in Rust land check are checked together and then lan

- kind: decision
- status: approved
- created: 2026-12-29T10:50:57+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-29T10:50:57+01:00 by reyna
- valid-from: 2026-12-29T10:50:57+01:00
- task: T-472
- topic: concurrency
- history: 2026-12-29T10:50:57+01:00 reyna via reyna - claude: created
- history: 2026-12-29T10:50:57+01:00 reyna via reyna - claude: approved

## Decision

Tasks waiting for the built-in Rust land check are checked together and then land

## Reason

Seven finished tasks each waited for a check of 8 to 11 minutes of their own (GitHub #84). Tasks that ran side by side change different files, so one check on all of them together is enough; when it fails, phase finds the task that breaks it and only that one gets the error. The check runs in one fixed folder, so only changed packages compile (GitHub #81). The owner agreed on 2026-12-29. This refines DEC-070: the group as a whole passed the check, not each commit alone.

## Rejected

Landing first and checking later: the target branch can be broken for minutes and the worker who caused it is gone. Checking only selected packages with -p: cargo then chooses other features for shared crates and compiles them again.
