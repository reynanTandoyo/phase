<!-- dossier-format: 1 -->
# DEC-055 · phase land lands a task with no commits of its own as one empty commit

- kind: decision
- status: approved
- created: 2026-12-18T08:46:17+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T08:46:17+01:00 by reyna
- valid-from: 2026-12-18T08:46:17+01:00
- task: T-241
- topic: architecture
- code: src/cmd/land.rs, src/git.rs
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: created
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: approved

## Decision

When the task branch has no commits that the target lacks, phase land makes the empty commit '<task>: no repository change (landed by phase land)' in the worktree and lands it as usual (dry run, fast-forward, push, record, todo done under the worker's name).

## Reason

GitHub #18: todo done checks the files of the given commit against its first parent; a branch without own commits sits at the target tip, which is another task's commit, so the land was refused OUT_OF_SCOPE. Owner approved the M31 plan on 2026-12-18.

## Rejected

Finishing with todo done --force: records other tasks' files in a note and hides real scope problems. An orchestrator-only finish command: needs a person; the land path already records the dispatched agent.
