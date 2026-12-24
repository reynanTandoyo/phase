<!-- dossier-format: 1 -->
# FND-050 · phase reported a false integrity mismatch after phase finish: serde_json without

- kind: finding
- status: approved
- created: 2026-12-24T18:53:23+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-24T18:53:23+01:00 by reyna
- valid-from: 2026-12-24T18:53:23+01:00
- task: T-268
- topic: state-machine
- history: 2026-12-24T18:53:23+01:00 reyna via reyna - claude: created
- history: 2026-12-24T18:53:23+01:00 reyna via reyna - claude: approved

## Observation

phase reported a false integrity mismatch after phase finish: serde_json without float_roundtrip can read a decimal number back one bit different, so the entry's hash no longer matched. Possible since 0.10.0, when phase finish began to journal cycle times. An integrity mismatch blocks phase start.

## Evidence

Journal entry 761 of this repository, written by phase finish 1.0.0, showed a hash mismatch; it verifies again with the feature on. The new test in tests/integrity_tests.rs fails without the feature and passes with it.
