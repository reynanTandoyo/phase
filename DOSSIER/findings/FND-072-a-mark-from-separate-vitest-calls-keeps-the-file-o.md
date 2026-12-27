<!-- dossier-format: 1 -->
# FND-072 · A mark from separate Vitest calls keeps the file out of the shared call after th

- kind: finding
- status: approved
- created: 2026-12-27T16:18:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T16:18:29+01:00 by reyna
- valid-from: 2026-12-27T16:18:29+01:00
- task: T-428
- topic: testing
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: approved

## Observation

A mark from separate Vitest calls keeps the file out of the shared call after the pool is changed to forks: 1653 s instead of 214 s, partly with another project on the PC.

## Evidence

GitHub #71; marked units are put aside before the shared call is made
