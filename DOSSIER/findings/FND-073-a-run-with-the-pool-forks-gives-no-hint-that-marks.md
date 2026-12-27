<!-- dossier-format: 1 -->
# FND-073 · A run with the pool forks gives no hint that marks keep Vitest files out of the

- kind: finding
- status: approved
- created: 2026-12-27T16:18:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T16:18:29+01:00 by reyna
- valid-from: 2026-12-27T16:18:29+01:00
- task: T-429
- topic: testing
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: approved

## Observation

A run with the pool forks gives no hint that marks keep Vitest files out of the shared call.

## Evidence

GitHub #71; warn_unshared covers only files that were in the shared call
