<!-- dossier-format: 1 -->
# FND-063 · Not split Flutter call lost Dart files that tests read at run time

- kind: finding
- status: approved
- created: 2026-12-27T06:33:30+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T06:33:30+01:00 by reyna
- valid-from: 2026-12-27T06:33:30+01:00
- task: T-397
- topic: testing
- code: src/cmd/test_changed.rs, src/select/trace_windows.rs
- history: 2026-12-27T06:33:30+01:00 reyna via reyna - claude: created
- history: 2026-12-27T06:33:30+01:00 reyna via reyna - claude: approved

## Observation

After a Flutter call that could not be split, T-372 dropped every Dart source a test does not import, also when a test read it while it ran. SplitTrace::not_split keeps no log per tester, so nothing held these files back.

## Evidence

Code review of 9f960e8 before any release: trace_files in src/cmd/test_changed.rs, not_split in src/select/trace.rs
