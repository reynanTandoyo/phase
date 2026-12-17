<!-- dossier-format: 1 -->
# DEC-051 · Excluded crates without their own workspace are not test projects

- kind: decision
- status: approved
- created: 2026-12-17T07:55:00+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T07:55:00+01:00 by reyna
- valid-from: 2026-12-17T07:55:00+01:00
- tags: test-select,rust,vendor
- topic: testing
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed treats a crate listed in a Cargo workspace's exclude, that has no [workspace] table of its own, as no test project: its tests are not selected, like cargo test at the workspace root. An excluded folder with its own [workspace] table stays a project of its own.

## Reason

In Zephium the excluded vendored copies (adblock, wry, tauri and others) added about 150 units that the project's own test run never runs (FND-046). A sub-folder workspace is a real project and keeps its tests. The owner asked Claude to decide the open questions and approved the choices in advance (2026-12-17).

## Rejected

Selecting every excluded crate (vendored tests run that the project never runs); skipping only through a setting (every project with vendored crates must configure it first).
