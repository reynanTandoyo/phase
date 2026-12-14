<!-- dossier-format: 1 -->
# DEC-010 · Five-state delivery cycle with HEAD SHA stamps; clean-tree check ignores tracker paths

- kind: decision
- status: superseded
- created: 2026-12-15T00:13:03+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T00:13:03+01:00 by reyna
- valid-from: 2026-12-15T00:13:03+01:00
- standing: yes
- tags: state-machine,stamps,git,clean-tree,todo
- topic: state-machine
- supersedes: DEC-002
- code: src/gates.rs, src/git.rs, src/config.rs
- valid-until: 2026-12-15T00:39:12+01:00
- superseded-by: DEC-019
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: approved
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: superseded — by DEC-019

## Decision

Every delivery cycle moves through five explicit states: CODE (steps 1-2: finish all in-scope tasks code-only and merge all branches into the target branch), TEST (steps 3-4: run unit tests and fix-and-retest until 100% green), BUILD (step 5: build only after tests pass on the exact current git HEAD SHA; any build error bounces back to CODE), LIVE_TEST (step 6: run all live tests without editing source code, filing every discovered bug into the task tracker), and DONE. Test and build pass stamps bind to the exact git HEAD SHA and a clean working tree; a new commit or an edit to a tracked file invalidates prior TEST and BUILD stamps. The clean-tree check ignores the paths in phase.toml clean_ignore, which defaults to TODO.md, TODO-archive.md and DOSSIER/, so task-tracker and dossier updates never invalidate a stamp.

## Reason

Stamps bound to git HEAD stop stale or self-reported passes. todo and dossier write TODO.md, TODO-archive.md and DOSSIER/ inside the repo during every phase, so a strict clean-tree check would invalidate stamps and block TEST -> BUILD whenever an agent claims or updates a task.

## Rejected

Trusting LLM self-reporting that tests or builds passed; a strict clean-tree check that counts task-tracker and dossier files as dirty.
