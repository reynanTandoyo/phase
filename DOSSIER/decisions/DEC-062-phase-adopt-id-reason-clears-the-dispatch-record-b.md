<!-- dossier-format: 1 -->
# DEC-062 · phase adopt <id> --reason clears the dispatch-record blocker of a task finished by hand

- kind: decision
- status: approved
- created: 2026-12-18T21:11:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T21:11:58+01:00 by reyna
- valid-from: 2026-12-18T21:11:58+01:00
- task: T-251
- topic: state-machine,cli
- revisit-if: adoptions are used to skip workers for real code tasks
- code: src/cmd/adopt.rs, src/gates.rs, src/state.rs
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: approved

## Decision

phase adopt <id> --reason <text> works in CODE and TEST for an in-scope, done, non-milestone task with no dispatch record in the cycle. It records the adoption and an adopt journal entry; the dispatch-record gate then passes that task, and phase status lists it. The orchestrator may run it.

## Reason

GitHub #24: the orchestrator playbook allows closing a task by hand in CODE, but the gate then refuses it with no way out except reopening and redoing the work. The owner wants no babysitting, so the orchestrator may adopt; every adoption is journaled with its reason and shown in phase status, so it stays visible.

## Rejected

Silently accepting tasks closed with --defer-verify (makes enforce = true meaningless without a trace); making adopt owner-only (the owner would have to step in every time); letting phase defer take done tasks (defer means moved to a later cycle).
