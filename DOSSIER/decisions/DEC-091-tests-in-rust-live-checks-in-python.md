<!-- dossier-format: 1 -->
# DEC-091 · Tests in Rust, live checks in Python

- kind: decision
- status: approved
- created: 2026-12-27T09:01:09+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T09:01:09+01:00 by reyna
- valid-from: 2026-12-27T09:01:09+01:00
- task: T-402
- topic: testing
- history: 2026-12-27T09:01:09+01:00 reyna via reyna - claude: created
- history: 2026-12-27T09:01:09+01:00 reyna via reyna - claude: approved

## Decision

The tests of phase stay in Rust; the live checks with real projects stay in Python.

## Reason

The owner on 2026-12-27: 'Ok then rust only'. Python would not make the tests that start phase.exe faster, and a source change would run them all again.
