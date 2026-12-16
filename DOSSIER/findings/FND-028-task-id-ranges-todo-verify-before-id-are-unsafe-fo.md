<!-- dossier-format: 1 -->
# FND-028 · Task-id ranges (todo verify --before <id>) are unsafe for cycle scoping: cycle t

- kind: finding
- status: approved
- created: 2026-12-16T23:36:44+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:36:44+01:00 by reyna
- valid-from: 2026-12-16T23:36:44+01:00
- task: T-212
- tags: deferred-checks,status
- topic: cli
- code: src/cmd/status.rs
- history: 2026-12-16T23:36:44+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:36:44+01:00 reyna via reyna - claude: approved

## Observation

Task-id ranges (todo verify --before <id>) are unsafe for cycle scoping: cycle tasks interleave with earlier task numbers, so any --before bound covers cycle tasks or misses earlier ones; only an explicit --only id list is exact

## Evidence

GitHub #9: --before T-1034 would mark 11 cycle tasks (T-995..T-1000, T-1026..T-1032) verified; T-212 now prints --only with the before_cycle ids
