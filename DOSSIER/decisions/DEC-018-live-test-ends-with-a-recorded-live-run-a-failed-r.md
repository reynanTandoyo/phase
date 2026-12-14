<!-- dossier-format: 1 -->
# DEC-018 · LIVE_TEST ends with a recorded live run; a failed run must be filed as new todo tasks

- kind: decision
- status: approved
- created: 2026-12-15T00:37:36+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: live-test,todo,stamps,done
- topic: state-machine
- approved: 2026-12-15T00:39:12+01:00 by reyna
- valid-from: 2026-12-15T00:39:12+01:00
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: accepted

## Decision

live_check_cmd is required in phase.toml; a config without it fails validation. phase run live-check is allowed only in LIVE_TEST and records a live stamp with the outcome, pass or fail, bound to HEAD. LIVE_TEST -> DONE needs a fresh live stamp; if the run failed, it also needs at least one todo task created since LIVE_TEST began (phase records the highest task ID when LIVE_TEST starts and compares it with todo list --json). DONE records whether the cycle ended clean or with filed bugs; status and the journal show which.

## Reason

The earlier plan let an agent close LIVE_TEST by confirming it itself, and a failing live run could never reach DONE although step 6 is to file bugs, not fix them.

## Rejected

Agent confirmation when no live_check_cmd is set: self-reporting. Requiring a passing live run for DONE: contradicts the no-fix rule of LIVE_TEST.
