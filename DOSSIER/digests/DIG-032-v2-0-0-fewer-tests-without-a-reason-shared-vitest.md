<!-- dossier-format: 1 -->
# DIG-032 · v2.0.0: fewer tests without a reason, shared Vitest calls

- kind: digest
- status: approved
- created: 2026-12-27T12:59:37+01:00
- author: reyna
- via: reyna - claude
- milestone: T-362
- tasks: T-362, T-363, T-364, T-365, T-366, T-375, T-376, T-386, T-387, T-388, T-389, T-398, T-403, T-406, T-407, T-408, T-409
- approved: 2026-12-27T12:59:37+01:00 by reyna
- valid-from: 2026-12-27T12:59:37+01:00
- history: 2026-12-27T12:59:37+01:00 reyna via reyna - claude: created
- history: 2026-12-27T12:59:37+01:00 reyna via reyna - claude: approved

## Summary

Fewer tests run without a reason, and tests start as they do without phase (#47, #50, #53, #54, #55, #57, #59, T-403).

- Vitest 4 and newer: the selected files of a project share one call, and each keeps its own result and record (#47). Files in threads, in browser mode or without isolation keep a call of their own. A project with its own js_runner keeps one call per file unless it sets vitest_batch = true. Measured: 105 files take 7.0 s, Vitest alone 3.5 s.
- pytest: a new test file selects itself and only those tests whose code could look through its folder (#59).
- Rust: what cargo built is judged by its sources, so a clean or a new worktree selects nothing by itself (#55). A test whose built program is the same is skipped (T-403).
- Rust tests get cargo's runner, its [env] table and the variables of their build script (#54, T-407).
- Files for Node's own runner run with node --test, also with brackets in their name (#53, T-406). A missing Vitest or Jest is one clear error.
- phase test-changed reports the task checks it covered, also with a project's own rust_args and runners (#50, T-386, T-408). A check with a test name filter still runs.
- phase test-changed --explain and --dry-run work in CODE again (T-409). The skill file has one kind of line ending (#57).

What to know: with a missing target folder every Rust test runs once more after the update. A Python test that copies its tests folder with shutil.copytree does not notice a new file there (FND-068); an audit shows it.
