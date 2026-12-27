<!-- dossier-format: 1 -->
# DEC-086 · Build outputs of cargo are judged by their sources

- kind: decision
- status: approved
- created: 2026-12-27T06:55:21+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T06:55:21+01:00 by reyna
- valid-from: 2026-12-27T06:55:21+01:00
- task: T-376
- topic: testing
- code: src/select/rust_run.rs
- history: 2026-12-27T06:55:21+01:00 reyna via reyna - claude: created
- history: 2026-12-27T06:55:21+01:00 reyna via reyna - claude: approved

## Decision

Files that cargo itself built in the target folder are no input of a test by their content. Instead the test depends on what they were built from: the sources of each workspace program and library it opened, the manifest, the lock file, the toolchain, and for a build script its sources and what its rerun-if lines name (without such lines every file of the package). Any other file in the target folder, and a program that cargo did not report, count by content as before. So a missing target folder, after cargo clean or in a new worktree, selects no test by itself.

## Reason

After cargo clean and in every new worktree all Rust tests ran although no source had changed (GitHub #55). The same sources give the same build outputs. The owner approved it on 2026-12-27.

## Rejected

Leaving the whole target folder out: a test that reads its own data there, or a program built in another way, would be missed.
