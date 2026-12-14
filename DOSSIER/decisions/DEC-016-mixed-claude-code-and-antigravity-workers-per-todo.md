<!-- dossier-format: 1 -->
# DEC-016 · Mixed Claude Code and Antigravity workers per todo level, started only through phase dispatch

- kind: decision
- status: approved
- created: 2026-12-15T00:37:12+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: agents,models,difficulty,dispatch,orca,antigravity,claude
- topic: hooks
- approved: 2026-12-15T00:39:12+01:00 by reyna
- valid-from: 2026-12-15T00:39:12+01:00
- history: 2026-12-15T00:37:12+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:12+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: accepted

## Decision

Replaces the DEC-013 draft. phase.toml [agents] lists, for each todo difficulty level, the allowed workers as runner, exact model id and effort. phase init writes these defaults: level 1 = claude claude-haiku-5-5 xhigh; level 2 = claude claude-sonnet-5-5 high or antigravity gemini-4-neon low; level 3 = claude claude-opus-5-5 high or antigravity gemini-4-neon medium; level 4 = claude claude-fable-5-2 high or antigravity gemini-4-neon xhigh. Level 5 is never dispatched (todo requires a split). phase dispatch <task-id> is the one way to start a task worker: it reads the level with todo show --json; picks the least-used runner of that level in the current cycle (ties alternate, so both harnesses get work), or the --runner given if it is in that level's list; writes the work order from todo brief; fixes the worker's todo agent name (phase-<task>-<runner>); and launches it with orca orchestration worker-start --agent <runner> --model <id> --effort <effort> (launch template configurable in phase.toml). If a runner is not installed or its launch fails, it falls back to the level's other runner and journals why. Every dispatch is recorded in state and journal. phase guard denies direct worker launches that name a todo task ID (Claude Code Agent tool, orca orchestration worker-start, orca agent launch, orca worktree create --agent) and points to phase dispatch; helper subagents whose prompt names no task ID stay allowed. The enforcement is a gate: every advance refuses while a task finished in this cycle has no dispatch record or was finished under a todo agent name other than the dispatched one. phase dispatch refuses with a hint when Orca is not available. The orchestrator's own model is outside phase's control.

## Reason

Owner wants each task worked by a model and effort that fit its level, mixing Claude and Gemini models instead of one harness, with phase carrying and enforcing the choice. Orca worker-start is the one launcher that starts both Claude and Antigravity workers with exact model ids and effort; the Claude Code Agent tool only picks a model family and cannot start Gemini. A gate on dispatch records does not depend on command text, so wrappers do not get around it.

## Rejected

Checking model and effort on Claude Code Agent tool calls (DEC-013 draft): family only, Claude only, and bypassed by leaving the task ID out of the prompt. One mapping per harness with no mixing. Leaving the runner choice to the orchestrator: it drifts to one harness.
