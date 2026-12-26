<!-- dossier-format: 1 -->
# DEC-084 · phase test-changed runs the selected Vitest files of a project in shared vitest

- kind: decision
- status: approved
- created: 2026-12-27T00:50:45+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T00:50:45+01:00 by reyna
- valid-from: 2026-12-27T00:50:45+01:00
- task: T-362
- topic: testing
- code: src/select/js_run.rs, src/select/trace_windows.rs
- history: 2026-12-27T00:50:45+01:00 reyna via reyna - claude: created
- history: 2026-12-27T00:50:45+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed runs the selected Vitest files of a project in shared vitest calls under the tracer, and still records each file on its own. A worker process belongs to its test file through VITEST_WORKER_ID and a reporter of phase. A repository file that the shared process read belongs to the test files whose Vitest module graph holds it; everything else it observed belongs to every file of the call. When a call cannot be split (threads, no isolation, browser mode, missing data), each file runs alone as before. A failing file runs again alone; phase never changes the project's pool. [test_select] vitest_batch = false switches it off. Jest keeps one call per file.

## Reason

Comment in GitHub #47: 99 files take 15 s in one call and 3 min 14 s with one call each. Checked on 2026-12-27 with Vitest 5.1.2: one process per test file, and the module graph holds computed imports too. The owner approved the plan of M51 on 2026-12-27.

## Rejected

Giving every file everything the call read: a change would select all files again. The static import graph alone: Vitest's own graph is what really ran.
