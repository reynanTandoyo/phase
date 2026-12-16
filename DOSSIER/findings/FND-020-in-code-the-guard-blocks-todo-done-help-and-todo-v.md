<!-- dossier-format: 1 -->
# FND-020 · In CODE the guard blocks todo done --help and todo verify --help, although help

- kind: finding
- status: approved
- created: 2026-12-16T15:00:39+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T15:00:39+01:00 by reyna
- valid-from: 2026-12-16T15:00:39+01:00
- task: T-141
- topic: hooks
- code: src/guard/rules.rs::todo_check_run
- history: 2026-12-16T15:00:39+01:00 reyna via reyna - claude: created
- history: 2026-12-16T15:00:39+01:00 reyna via reyna - claude: approved

## Observation

In CODE the guard blocks todo done --help and todo verify --help, although help runs no verify check (DEC-029 rule in src/guard/rules.rs::todo_check_run).

## Evidence

T-139 worker report, 2026-12-16: 'The guard blocks any command containing todo done text, so I did not run todo done --help to check flags.'
