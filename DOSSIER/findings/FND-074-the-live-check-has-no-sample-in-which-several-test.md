<!-- dossier-format: 1 -->
# FND-074 · The live check has no sample in which several tests start real cargo, or in whic

- kind: finding
- status: approved
- created: 2026-12-27T16:18:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T16:18:29+01:00 by reyna
- valid-from: 2026-12-27T16:18:29+01:00
- task: T-430
- topic: testing
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: approved

## Observation

The live check has no sample in which several tests start real cargo, or in which the Vitest pool changes, so it could not show #70 and #71.

## Evidence

Read live/same_projects.py and live/same_tests.py while planning M57
