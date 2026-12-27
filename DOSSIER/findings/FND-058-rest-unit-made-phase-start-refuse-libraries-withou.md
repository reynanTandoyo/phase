<!-- dossier-format: 1 -->
# FND-058 · Rest unit made phase start refuse libraries without tests

- kind: finding
- status: approved
- created: 2026-12-27T02:05:47+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T02:05:47+01:00 by reyna
- valid-from: 2026-12-27T02:05:47+01:00
- task: T-352
- topic: testing
- history: 2026-12-27T02:05:47+01:00 reyna via reyna - claude: created
- history: 2026-12-27T02:05:47+01:00 reyna via reyna - claude: approved

## Observation

The rest unit of T-352 made every Rust library count as a stack with tests, so phase start refused projects that have no test at all (test_cmd without phase test-changed). Fixed before the release: the rule counts a library only when its source shows a test, as for programs.

## Evidence

phase run test of cycle-20261226T235107Z at 550c4614: 5 failures in tests/e2e_lifecycle.rs
