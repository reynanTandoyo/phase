<!-- dossier-format: 1 -->
# DEC-096 · The release build uses 8 codegen units

- kind: decision
- status: approved
- created: 2026-12-27T20:18:44+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T20:18:44+01:00 by reyna
- valid-from: 2026-12-27T20:18:44+01:00
- task: T-447
- topic: architecture
- history: 2026-12-27T20:18:44+01:00 reyna via reyna - claude: created
- history: 2026-12-27T20:18:44+01:00 reyna via reyna - claude: approved

## Decision

The release build of phase uses thin LTO and 8 codegen units instead of full LTO and one. The rest of the release profile in DEC-006 stays.

## Reason

The owner wants a faster build with 4 or 8 parts. Measured on 2026-12-27 beside other tests: one part 270 to 300 s and 9.1 MB, 4 parts 125 s and 9.6 MB, 8 parts 57 s and 9.7 MB. phase guard, status and test-changed took the same time.

## Rejected

4 parts: slower in the measurement and only a little smaller. 16 parts: little more to win.
