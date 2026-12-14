<!-- dossier-format: 1 -->
# DEC-003 · Git-common-dir shared state with OS file lock and atomic writes

- kind: decision
- status: approved
- created: 2026-12-15T00:05:20+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:20+01:00 by reyna
- valid-from: 2026-12-15T00:05:20+01:00
- standing: yes
- tags: concurrency,git,worktrees,locking,atomic
- topic: concurrency
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: approved

## Decision

Active workflow state (state.json), lockfile (state.lock), and append-only audit journal (journal.jsonl) live inside the repository git common directory (<git-common-dir>/phase/), protected by an OS file lock and temp-file atomic rename writes. All linked git worktrees and parallel subagents share one single source of truth, and runtime state never pollutes the working tree or gets committed.

## Reason

Parallel AI agents run in linked git worktrees; git common dir guarantees one consistent phase across all workers without polluting git status.

## Rejected

Storing runtime phase state in a committed repo file or per-worktree temp directory (causes worktree drift and merge conflicts).
