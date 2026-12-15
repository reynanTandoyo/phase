<!-- dossier-format: 1 -->
# DEC-028 · In CODE a task is closed with its verify check deferred to TEST. The worker brie

- kind: decision
- status: superseded
- created: 2026-12-15T23:52:35+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-15T23:52:35+01:00 by reyna
- valid-from: 2026-12-15T23:52:35+01:00
- standing: yes
- tags: guard,todo,verify,powershell
- topic: state-machine,hooks
- revisit-if: todo ships a defer-verify flag or TODO_DEFER_VERIFY setting that needs no --force
- code: src/guard/rules.rs, src/guard/shell.rs, src/cmd/run.rs, src/cmd/dispatch.rs
- valid-until: 2026-12-15T23:54:48+01:00
- superseded-by: DEC-029
- history: 2026-12-15T23:52:35+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-15T23:52:35+01:00 reyna via reyna - claude opus 5.5 high: approved
- history: 2026-12-15T23:54:48+01:00 reyna via reyna - claude opus 5.5 high: superseded — by DEC-029

## Decision

In CODE a task is closed with its verify check deferred to TEST. The worker brief finishes with `todo done <id> --commit HEAD --no-verify --force`, and a worker whose check fails in CODE reports it with `todo stuck` instead of debugging it. The guard refuses `todo done` without `--no-verify` and `todo verify` in CODE. After test_cmd passes, `phase run test` runs `todo verify --wave`, so every deferred check still runs once in TEST, and TEST stays open while one fails. For the PowerShell tool, the guard splits commands with PowerShell quoting: a backtick escapes, it is not a command substitution.

## Reason

GitHub issue #1: in CODE the brief told workers to run todo done, which runs the task's verify (tests) although CODE forbids tests. About 10 of 30 workers got stuck, one debugged a hanging test, and the orchestrator closed almost every task by hand. The guard missed it because todo done matches no blocked_in_code pattern, and it refused todo add --verify lines from PowerShell because backticks were read as POSIX substitutions.

## Rejected

A todo --defer-verify flag without --force (todo issue #2): not in todo 1.3.0 yet; phase can switch to it once todo ships it.
