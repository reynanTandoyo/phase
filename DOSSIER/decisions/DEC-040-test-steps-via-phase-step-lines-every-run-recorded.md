<!-- dossier-format: 1 -->
# DEC-040 · Test steps via PHASE-STEP lines; every run recorded with duration; rerun warnings

- kind: decision
- status: approved
- created: 2026-12-16T20:25:35+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T20:25:35+01:00 by reyna
- valid-from: 2026-12-16T20:25:35+01:00
- task: T-160
- tags: stamps,verify,journal
- topic: testing
- code: src/steps.rs, src/cmd/run.rs, src/state.rs, src/cmd/status.rs
- history: 2026-12-16T20:25:35+01:00 reyna via reyna - claude: created
- history: 2026-12-16T20:25:35+01:00 reyna via reyna - claude: approved

## Decision

test_cmd may print one line per step, 'PHASE-STEP <name> ok|failed|skipped <seconds>', on stdout or stderr. phase records every test, build and live-check run (also failed test runs) with its duration and steps in the journal and in the cycle state (last run per target plus the previous test run), shows them in phase status, and hands the next test run PHASE_RERUN_STEPS (failed steps of the last run) and PHASE_CHANGED_SINCE (sha of the last test run). After a run phase warns, never fails, when a rerun repeated steps that passed in the run before, when a run is more than 20% and at least a minute slower than the run before, and when it exceeds the optional max_test_minutes.

## Reason

GitHub #6 and #7: phase ran test_cmd as one opaque command, failed runs left no record, and nobody noticed wasted reruns.

## Rejected

A JSON step file: a plain line on stdout works from any shell and test framework. Warning only when a step's inputs did not change: phase cannot know a step's inputs, so the warning names the repeated steps instead.
