<!-- dossier-format: 1 -->
# DEC-056 · phase run test runs test_cmd even when deferred task checks fail and reports both

- kind: decision
- status: approved
- created: 2026-12-18T08:46:17+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T08:46:17+01:00 by reyna
- valid-from: 2026-12-18T08:46:17+01:00
- task: T-242
- topic: testing
- code: src/cmd/run.rs
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: created
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: approved

## Decision

A failed given-back retry or deferred wave no longer stops phase run test. test_cmd runs anyway; the run fails when either failed, nothing is stamped, the cycle stays in TEST, and one report lists the failed task checks and the test result. A todo that cannot run at all still refuses.

## Reason

GitHub #19: stopping before test_cmd made failures surface in two rounds. Owner approved the M31 plan on 2026-12-18.

## Rejected

A flag to opt in: the default would still cost a round.
