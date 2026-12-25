<!-- dossier-format: 1 -->
# DEC-071 · phase run test runs test_cmd before the task checks, and test_cmd can report the checks it covered

- kind: decision
- status: approved
- created: 2026-12-25T09:57:32+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-25T09:57:32+01:00 by reyna
- valid-from: 2026-12-25T09:57:32+01:00
- task: T-277
- standing: yes
- tags: run-test,deferred-checks,verify
- topic: concurrency
- code: src/cmd/run.rs
- history: 2026-12-25T09:57:32+01:00 reyna via reyna - claude: created
- history: 2026-12-25T09:57:32+01:00 reyna via reyna - claude: approved

## Decision

phase run test runs in this order: test stages, test_cmd, the retry of given-back tasks, the deferred task checks. test_cmd may report the task checks it covered (PHASE_TASK_CHECKS_PATH lists the pending ones, PHASE_COVERED_CHECKS_PATH takes the task IDs). phase marks a reported check as verified only when the stages passed and test_cmd exited 0 on the same commit, and then runs only the rest. After a failed, excused or moved run nothing is marked. A task check that times out is tried once more. TEST still passes only when test_cmd and all task checks passed, and one report lists both. This changes only the order in DEC-038 and DEC-056; the rest of both stays.

## Reason

The task checks ran first and mostly repeated tests of test_cmd: 12 minutes and more per cycle in one project, and a check that timed out while compiling gave back a finished task (GitHub #29). Only after test_cmd is it known what it covered, and by then the code is compiled. The owner started M40 on 2026-12-25.

## Rejected

phase guesses the coverage from the command text: a wrong guess would mark an untested task as verified. Running only the reported checks later without marking them: they would run in the next cycle. Skipping checks after a failed test_cmd as covered: nothing is verified without a passed run.
