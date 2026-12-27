<!-- dossier-format: 1 -->
# FND-069 · The live checks expect Rust tests to run whose built program did not change

- kind: finding
- status: approved
- created: 2026-12-27T12:53:08+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T12:53:08+01:00 by reyna
- valid-from: 2026-12-27T12:53:08+01:00
- task: T-410
- topic: testing
- history: 2026-12-27T12:53:08+01:00 reyna via reyna - claude: created
- history: 2026-12-27T12:53:08+01:00 reyna via reyna - claude: approved

## Observation

The live checks expect Rust tests to run whose built program did not change

## Evidence

phase run live-check on 45127325, 2026-12-27: rust_inputs.py 10 lines MISS and same_tests.py 2 lines FAIL; every unit named there is in same_program of the report, and the audits at the end missed nothing.
