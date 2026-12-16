<!-- dossier-format: 1 -->
# DEC-030 · In CODE a task is closed with its verify check deferred; phase run test retries, then checks, then tests

- kind: decision
- status: superseded
- created: 2026-12-16T11:33:25+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T11:33:25+01:00 by reyna
- valid-from: 2026-12-16T11:33:25+01:00
- task: T-080
- standing: yes
- tags: guard,todo,verify,powershell
- topic: state-machine,hooks
- supersedes: DEC-029
- code: src/guard/rules.rs, src/guard/shell.rs, src/cmd/run.rs, src/cmd/dispatch.rs, src/todo_cli.rs
- valid-until: 2026-12-16T16:24:57+01:00
- superseded-by: DEC-038
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: approved
- history: 2026-12-16T16:24:57+01:00 reyna via reyna - claude: superseded — by DEC-038

## Decision

In CODE a task is closed with its verify check deferred to TEST. The worker brief's finish line uses `todo done <id> --commit HEAD --defer-verify` when the installed todo lists `--defer-verify` in `todo done --help`, and `--no-verify --force` otherwise. A worker whose check fails in CODE reports it with `todo stuck` instead of debugging it. In CODE the guard refuses `todo verify` and a `todo done` that has neither `--defer-verify` nor `--no-verify`. `phase run test` does three steps in this order: when todo lists `--retry-given-back` it runs `todo verify --retry-given-back` so tasks a failed check gave back are finished again when their check now passes; it runs `todo verify --wave`; then it runs test_cmd. A failure in the first two steps refuses at once without running test_cmd, and TEST stays open. For the PowerShell tool, the guard splits commands with PowerShell quoting: a backtick escapes, it is not a command substitution.

## Reason

GitHub issue #1 (workers ran tests in CODE through todo done) and issue #3 point 1: a 33-minute test_cmd passed, then 25 broken deferred checks failed, and getting the stamp meant running the whole suite again. The deferred checks are usually much cheaper than test_cmd, so they run first. todo 1.5.0 added verify --retry-given-back, so phase runs it itself and the agent's loop is only: fix, run phase run test again.

## Rejected

Running the wave after test_cmd (DEC-029): a broken check costs a full test run. A separate phase run test --deferred-only flag: one more command an agent must know to pick. Leaving the retry to the agent (todo unblock or verify --retry-given-back by hand): an extra step agents forget.
