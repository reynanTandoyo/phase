<!-- dossier-format: 1 -->
# DEC-029 · In CODE a task is closed with its verify check deferred to TEST. The worker brie

- kind: decision
- status: superseded
- created: 2026-12-15T23:54:48+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-15T23:54:48+01:00 by reyna
- valid-from: 2026-12-15T23:54:48+01:00
- standing: yes
- tags: guard,todo,verify,powershell
- topic: state-machine,hooks
- supersedes: DEC-028
- code: src/guard/rules.rs, src/guard/shell.rs, src/cmd/run.rs, src/cmd/dispatch.rs
- valid-until: 2026-12-16T11:33:25+01:00
- superseded-by: DEC-030
- history: 2026-12-15T23:54:48+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-15T23:54:48+01:00 reyna via reyna - claude opus 5.5 high: approved
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: superseded — by DEC-030

## Decision

In CODE a task is closed with its verify check deferred to TEST. The worker brief's finish line uses `todo done <id> --commit HEAD --defer-verify` when the installed todo lists `--defer-verify` in `todo done --help`, and `--no-verify --force` otherwise (todo 1.3.0). A worker whose check fails in CODE reports it with `todo stuck` instead of debugging it. In CODE the guard refuses `todo verify` and a `todo done` that has neither `--defer-verify` nor `--no-verify`. After test_cmd passes, `phase run test` runs `todo verify --wave`, so every deferred check still runs once in TEST, and TEST stays open while one fails. For the PowerShell tool, the guard splits commands with PowerShell quoting: a backtick escapes, it is not a command substitution.

## Reason

GitHub issue #1: in CODE the brief told workers to run todo done, which runs the task's verify (tests) although CODE forbids tests. About 10 of 30 workers got stuck, one debugged a hanging test, and the orchestrator closed almost every task by hand. The guard missed it because todo done matches no blocked_in_code pattern, and it refused todo add --verify lines from PowerShell because backticks were read as POSIX substitutions. todo is gaining --defer-verify (todo issue #2), which needs no --force, so phase prefers it when present.

## Rejected

Always --no-verify --force: --force also overrides claims and the file-scope check, so it is used only while todo has no --defer-verify.
