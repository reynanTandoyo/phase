<!-- dossier-format: 1 -->
# DEC-013 · phase carries and enforces subagent model and effort per todo difficulty level

- kind: decision
- status: declined
- created: 2026-12-15T00:29:59+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: agents,models,difficulty,guard,todo
- topic: hooks
- declined-reason: Replaced by DEC-016: workers mix Claude and Antigravity and start only through phase dispatch, per the owner's instruction in chat on 2026-12-15.
- history: 2026-12-15T00:29:59+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:29:59+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:37:48+01:00 reyna via reyna - claude opus 5.5: declined — Replaced by DEC-016: workers mix Claude and Antigravity and start only through phase dispatch, per the owner's instruction in chat on 2026-12-15.

## Decision

phase.toml has one [agents.<harness>] table per harness mapping todo difficulty 1-4 to a model and a reasoning effort. phase init writes these Claude Code defaults: 1 = claude-haiku-5-5 xhigh, 2 = claude-sonnet-5-5 high, 3 = claude-opus-5-5 high, 4 = claude-fable-5-2 high; Antigravity defaults are still to be confirmed by the owner. 'phase model <task-id>' prints the entry for a task. phase guard also matches the harness's subagent tool (Claude Code: Agent). When its prompt names one or more todo task IDs, the guard reads each task's difficulty with 'todo show <id> --json', takes the highest, and denies the call unless its model and effort match that level's entry. Difficulty 5 (must be split first) and tasks without a difficulty are denied, and so are fork subagents for task work, since they always inherit the parent model. Calls whose prompt names no task ID are allowed so helper subagents keep working. The check runs whenever phase.toml has an [agents] table, independent of the delivery phase; '[agents] enforce = false' is the owner's off switch. Claude Code's Agent tool picks models by family (haiku, sonnet, opus, fable), so the guard compares family and effort, not the exact version. The phase-managed AGENTS.md block and skill state the mapping, which is the explicit instruction Claude Code requires before an agent sets a subagent's model and effort. On guard-internal errors (todo unavailable, unknown task ID) the check fails open per DEC-009. Limits: it cannot change the main session's model, and it does not see workers started outside the hooks, such as Orca workers.

## Reason

Owner wants each todo task worked by a subagent whose model and reasoning effort fit the task's difficulty, and wants phase to enforce it rather than leave it to prose instructions that agents drift from under long context.

## Rejected

Mapping in todo's config: todo hands out tasks but has no hook that can block a subagent spawn, and it would need changes in the todo repo. Advice only (skill or AGENTS.md text): not enforced.
