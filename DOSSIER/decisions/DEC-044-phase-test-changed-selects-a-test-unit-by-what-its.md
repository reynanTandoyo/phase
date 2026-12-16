<!-- dossier-format: 1 -->
# DEC-044 · phase test-changed selects a test unit by what its last passing run observed, no

- kind: decision
- status: approved
- created: 2026-12-16T23:35:19+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:35:19+01:00 by reyna
- valid-from: 2026-12-16T23:35:19+01:00
- tags: test-selection,tracing,test-changed
- topic: testing
- supersedes: DEC-043
- code: src/select
- history: 2026-12-16T23:35:19+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:35:19+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed selects a test unit by what its last passing run observed, not by the import graph: every file its whole process tree opened or wrote, every folder it listed, every missing path it looked up, the sources compiled into it (Rust dep-info), its environment and its toolchain. A unit is skipped only when all of these are unchanged. Each selected unit runs alone in its own traced process tree. Without a working tracer (tracer = off, or a system without one) every unit runs; there is never a static-only guess. A trace that does not contain the unit itself, or a child process that was not traced, makes the unit always run. File-level tracing is not coverage: it records which files were touched, not which lines ran.

## Reason

The import graph missed tests that reach files without importing them: tests/test_ruff_baseline.py in MusicDownloader runs ruff over src, and a change to backup.py did not select it (FND-026). The owner requires 100% complete, deterministic selection with no LLM; only observing what a test really touched gives that. Owner chose option 2 on 2026-12-16.
