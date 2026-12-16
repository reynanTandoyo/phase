<!-- dossier-format: 1 -->
# DEC-038 · phase needs todo 1.6.0; phase run test checks only the cycle's tasks (retry, wave, then test_cmd)

- kind: decision
- status: approved
- created: 2026-12-16T16:24:57+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T16:24:57+01:00 by reyna
- valid-from: 2026-12-16T16:24:57+01:00
- task: T-080
- standing: yes
- tags: todo,verify,prereq
- topic: state-machine,config
- supersedes: DEC-030
- code: src/prereq.rs, src/cmd/run.rs, src/todo_cli.rs, src/config.rs, src/cmd/dispatch.rs, src/cmd/land.rs
- history: 2026-12-16T16:24:57+01:00 reyna via reyna - claude: created
- history: 2026-12-16T16:24:57+01:00 reyna via reyna - claude: approved

## Decision

phase needs todo 1.6.0 or newer, and phase run test checks only the cycle's tasks. Before every command except version, help, completions and guard, phase reads todo's running_version from the todo where --json probe it already runs; an older todo, or one that reports no version, is refused with prereq_missing naming the installed and the needed version and the hint to update todo. In CODE a task is closed with todo done <id> --commit HEAD --defer-verify (the --no-verify --force fallback for old todo is removed); a worker whose check fails reports it with todo stuck, and the guard still refuses todo verify and a todo done without --defer-verify or --no-verify. phase run test does three steps in this order, each limited with --only to the cycle's tasks (the tasks open at phase start plus the tasks dispatched during the cycle): todo verify --retry-given-back --only <ids>, todo verify --wave --only <ids>, then test_cmd. A failure in the first two steps refuses at once without running test_cmd, and TEST stays open. With no cycle tasks the two todo steps are skipped. A phase.toml key deferred_checks = "cycle" (default) or "all" lets a project run the whole wave without --only; changing it from all to cycle is a loosening that needs the owner. phase status and phase start still list the pending checks of tasks finished before the cycle, as information only; they never block TEST. For the PowerShell tool the guard splits commands with PowerShell quoting.

## Reason

GitHub issue #4: todo verify --wave took every unverified done task, so a project with 396 checks from before phase was used could not pass TEST (hours of checks, old tasks reopened as stuck, ALREADY_CLAIMED from unrelated claims). todo 1.6.0 added --only for --wave and --retry-given-back (todo#5). The owner asked for a hard minimum todo version instead of fallbacks for older todo.

## Rejected

Keeping a fallback that runs the full wave with older todo: the owner wants an error, and the full wave is exactly the bug. A separate todo version probe: todo where --json already reports running_version. Blocking TEST on the before-cycle checks: they are not this cycle's work; todo verify --mark-verified --before clears them once.
