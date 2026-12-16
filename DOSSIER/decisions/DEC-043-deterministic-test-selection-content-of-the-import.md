<!-- dossier-format: 1 -->
# DEC-043 · Deterministic test selection: content of the import-graph inputs since the last pass; unresolvable means everything

- kind: decision
- status: superseded
- created: 2026-12-16T21:05:01+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T21:05:01+01:00 by reyna
- valid-from: 2026-12-16T21:05:01+01:00
- task: T-177
- tags: select,git,presets
- topic: testing,architecture
- code: src/select, src/cmd/test_changed.rs
- valid-until: 2026-12-16T23:35:19+01:00
- superseded-by: DEC-044
- history: 2026-12-16T21:05:01+01:00 reyna via reyna - claude: created
- history: 2026-12-16T21:05:01+01:00 reyna via reyna - claude: approved
- history: 2026-12-16T23:35:19+01:00 reyna via reyna - claude: superseded — by DEC-044

## Decision

phase test-changed selects tests deterministically, without LLM input and without coverage: a test unit runs exactly when the content (git blob id) of one of its inputs differs from when it last passed. A unit's inputs are the files it can reach through its language's import graph (Rust module tree and crate paths, Python imports and conftest files, JS/TS imports with tsconfig paths and workspaces, Dart import/export/part), plus its project's manifest, lock and config files, plus every project file of unknown kind (fixtures, data, assets), plus the toolchain version. Whatever cannot be resolved statically (computed imports, inherent impls of a foreign type, aliases from executable bundler config) makes the unit depend on every file of its project, so a needed test is never skipped. Docs (*.md) and configured ignore paths never trigger tests. Passed units are recorded in a pass store; failed units stay selected until they pass. Supported: Rust, Python, JS/TS, Dart/Flutter.

## Reason

The owner wants phase to know exactly which tests must run, 100% deterministic and without LLM input, for the four languages of their projects (after GitHub #8).

## Rejected

Coverage-based selection: misses compile-time inlined code and needs instrumented builds. Diff against a base commit: content per unit since its own last pass handles reruns and reverts exactly. Selection that may skip a needed test in rare cases: the owner requires completeness.
