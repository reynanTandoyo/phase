<!-- dossier-format: 1 -->
# DEC-034 · A live-check command that cannot be found records no stamp; exit 2 is flagged as a likely usage error

- kind: decision
- status: approved
- created: 2026-12-16T11:33:25+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T11:33:25+01:00 by reyna
- valid-from: 2026-12-16T11:33:25+01:00
- task: T-083
- tags: live-test,config,exit-codes
- topic: state-machine
- code: src/cmd/run.rs
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: approved

## Decision

When live_check_cmd cannot be found (exit 127 with sh, 9009 with cmd /C), phase run live-check records no stamp and refuses with a configuration error naming live_check_cmd. When it exits 2, the Fail stamp is recorded as before, the report says exit 2 is usually a usage error, and the first next step is to run the command on its own and check live_check_cmd before filing tasks.

## Reason

GitHub issue #3 point 4: a live_check_cmd missing a required option always exited 2, was recorded as a normal live failure, and the DONE gate was satisfied by an unrelated new task. Agents follow next, so pointing it at the command catches the misconfiguration.

## Rejected

Refusing every exit 2: a real check may use exit 2 for failures and could then never record a result. A flag to accept exit 2: an agent would add it by reflex. Requiring filed tasks to name the failure: hard to check reliably, and DEC-027 already asks for a finding per task.
