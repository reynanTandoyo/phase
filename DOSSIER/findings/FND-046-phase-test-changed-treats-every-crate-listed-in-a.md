<!-- dossier-format: 1 -->
# FND-046 · phase test-changed treats every crate listed in a workspace's exclude as a proje

- kind: finding
- status: approved
- created: 2026-12-17T07:45:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T07:45:29+01:00 by reyna
- valid-from: 2026-12-17T07:45:29+01:00
- task: T-236
- topic: testing
- history: 2026-12-17T07:45:29+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:45:29+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed treats every crate listed in a workspace's exclude as a project of its own: in Zephium the vendored adblock, wry, tauri and others add about 150 Rust units that cargo test at the root never runs.

## Evidence

M29 LIVE_TEST: target/release/phase.exe test-changed --dry-run in C:\Project\Zephium selected 1391 rust units, 63 of them rust:adblock, 32 wry, 25 tauri
