<!-- dossier-format: 1 -->
# DIG-010 · M31: GitHub issues 17 to 21 and todo 1.8.0

- kind: digest
- status: approved
- created: 2026-12-18T09:06:34+01:00
- author: reyna
- via: reyna - claude
- milestone: T-239
- tasks: T-239, T-240, T-241, T-242, T-243, T-244, T-245
- approved: 2026-12-18T09:06:38+01:00 by reyna
- valid-from: 2026-12-18T09:06:38+01:00
- history: 2026-12-18T09:06:34+01:00 reyna via reyna - claude: created
- history: 2026-12-18T09:06:38+01:00 reyna via reyna - claude: approved

## Summary

M31 fixed the five GitHub issues filed from the owner's projects on 2026-12-17.

- #17 (T-240, DEC-059, which replaced DEC-054): a test unit without pass history runs only when its import-graph inputs changed since the cycle's start commit (outside a cycle, since the merge-base with the target branch; on the target branch itself every new unit still runs). Zephium mid-cycle: 1709 of 2061 units selected instead of all, the 352 skipped all in crates that do not depend on the changed zephium-engine. Known gap: a new test that reaches files without importing them runs only once its own inputs change.
- #18 (T-241, DEC-055): phase land lands a task with no commits of its own as one empty commit under the worker's name.
- #21 (T-245, FND-047): the real cause was found in review, not by the T-241 worker: dispatch --again recorded the first worker's worktree (named exactly like the task) instead of Orca's <task>-2, so land used the stale branch at the target tip. Now dispatch skips earlier recorded worktrees and matches <task>-<n>, and phase land never lands or empty-commits another worktree than the one it runs in.
- #19 (T-242, DEC-056): phase run test runs test_cmd even when deferred task checks fail, and one report lists both.
- #20 (T-243, DEC-057): the CODE gate accepts a task its dispatched worker landed that a given-back retry closed again.
- T-244 (DEC-058): phase requires todo 1.8.0; phase defer suggests todo block --release.

TEST was green on the first run (6 task checks passed), BUILD and the live check passed.
