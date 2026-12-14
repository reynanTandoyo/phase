<!-- dossier-format: 1 -->
# DEC-012 · phase requires initialized todo and dossier in the repository

- kind: decision
- status: approved
- created: 2026-12-15T00:29:59+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: prerequisites,todo,dossier,scope
- topic: architecture
- approved: 2026-12-15T00:39:12+01:00 by reyna
- valid-from: 2026-12-15T00:39:12+01:00
- supersedes: DEC-001
- history: 2026-12-15T00:29:59+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:29:59+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: accepted
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: changed — supersedes DEC-001

## Decision

Replaces DEC-001. phase stays a standalone Rust CLI that never reads todo or dossier files directly, but it refuses to work unless the repository has both initialized. Every command except version, help and completions first runs 'todo where --json' and 'dossier where --json' and refuses with exit 2 and a hint (run 'todo init' or 'dossier init --code <CODE>') if either fails. phase guard skips this check to stay fast; it is inactive anyway because no cycle can start without both tools. Because todo is required, the CODE -> TEST open-task gate uses a built-in 'todo list --json' check by default; open_tasks_cmd only overrides it.

## Reason

Owner wants phase used only in projects that also track tasks with todo and keep decisions with dossier; the delivery cycle depends on both (open-task gate, bug filing during LIVE_TEST, recorded decisions).

## Rejected

Optional todo and dossier integration through user-configured shell commands only (DEC-001): lets phase run in repos without a task tracker or project memory. Reading TODO.md or DOSSIER/ files directly: couples phase to their internal formats.
