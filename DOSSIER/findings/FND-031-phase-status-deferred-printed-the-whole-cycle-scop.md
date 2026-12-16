<!-- dossier-format: 1 -->
# FND-031 · phase status --deferred printed the whole cycle scope under 'from this cycle' wh

- kind: finding
- status: approved
- created: 2026-12-17T00:00:18+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T00:00:18+01:00 by reyna
- valid-from: 2026-12-17T00:00:18+01:00
- task: T-219
- tags: deferred-checks,status
- topic: cli
- code: src/cmd/status.rs
- history: 2026-12-17T00:00:18+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:00:18+01:00 reyna via reyna - claude: approved

## Observation

phase status --deferred printed the whole cycle scope under 'from this cycle' while the count was cycle tasks with a pending check

## Evidence

scratch repo: count 1, list T-002, T-003 (T-003 blocked, no pending check)
