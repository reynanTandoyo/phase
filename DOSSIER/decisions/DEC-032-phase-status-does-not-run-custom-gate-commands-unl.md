<!-- dossier-format: 1 -->
# DEC-032 · phase status does not run custom gate commands unless --gates is given

- kind: decision
- status: approved
- created: 2026-12-16T11:33:25+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T11:33:25+01:00 by reyna
- valid-from: 2026-12-16T11:33:25+01:00
- task: T-079
- tags: status,gates,custom-commands,session-start
- topic: state-machine,hooks
- code: src/cmd/status.rs, src/gates.rs, src/cli.rs
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: approved

## Decision

phase status does not run unmerged_cmd or open_tasks_cmd; it lists each configured one as not run and points at phase status --gates, which runs them. phase advance and every other gate always run them. The built-in checks still run in phase status.

## Reason

GitHub issue #2: phase status runs from the SessionStart hook of every agent session; a custom audit taking 4-5 minutes stalled each session start. A status call must stay fast.

## Rejected

Caching the result by HEAD and worktree list: a stale cache can hide a real blocker and is hard to reason about. A per-command timeout in status: still slow, and a timed-out check says nothing.
