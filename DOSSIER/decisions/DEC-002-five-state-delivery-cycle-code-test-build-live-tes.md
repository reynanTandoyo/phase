<!-- dossier-format: 1 -->
# DEC-002 · Five-state delivery cycle (CODE -> TEST -> BUILD -> LIVE_TEST -> DONE) with HEAD SHA stamps

- kind: decision
- status: superseded
- created: 2026-12-15T00:05:20+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:20+01:00 by reyna
- valid-from: 2026-12-15T00:05:20+01:00
- standing: yes
- tags: state-machine,workflow,git,stamps
- topic: state-machine
- valid-until: 2026-12-15T00:13:03+01:00
- superseded-by: DEC-010
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: approved
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: superseded — by DEC-010

## Decision

Every delivery cycle moves through five explicit states: CODE (steps 1-2: finish all in-scope tasks code-only and merge all branches into the target branch), TEST (steps 3-4: run unit tests and fix-and-retest until 100% green), BUILD (step 5: build only after tests pass on the exact current git HEAD SHA; any build error bounces back to CODE), LIVE_TEST (step 6: run all live tests without editing source code, filing every discovered bug into the task tracker), and DONE. Both test and build pass stamps bind to the exact git HEAD SHA and clean working-tree state; any subsequent code edit automatically invalidates prior TEST and BUILD stamps.

## Reason

Makes the owner's 6-step workflow mathematically impossible to bypass or stale-stamp across commits.

## Rejected

Trusting LLM self-reporting that tests or builds passed without binding stamps to git HEAD.
