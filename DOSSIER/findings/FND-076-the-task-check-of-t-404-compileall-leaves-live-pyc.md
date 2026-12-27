<!-- dossier-format: 1 -->
# FND-076 · The task check of T-404 (compileall) leaves live/__pycache__ behind, which made

- kind: finding
- status: approved
- created: 2026-12-27T16:18:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T16:18:29+01:00 by reyna
- valid-from: 2026-12-27T16:18:29+01:00
- task: T-432
- topic: testing
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: approved

## Observation

The task check of T-404 (compileall) leaves live/__pycache__ behind, which made the test stamp stale after TEST.

## Evidence

phase status after the TEST run of cycle-20261227T143831Z
