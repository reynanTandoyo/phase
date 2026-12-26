<!-- dossier-format: 1 -->
# FND-055 · A direct phase test-changed --all from Git Bash is followed by a full rerun in p

- kind: finding
- status: approved
- created: 2026-12-26T23:37:49+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T23:37:49+01:00 by reyna
- valid-from: 2026-12-26T23:37:49+01:00
- task: T-343
- topic: cli
- code: src/select/trace.rs
- history: 2026-12-26T23:37:49+01:00 reyna via reyna - claude: created
- history: 2026-12-26T23:37:49+01:00 reyna via reyna - claude: approved

## Observation

A direct phase test-changed --all from Git Bash is followed by a full rerun in phase run test, because cmd.exe adds PROMPT to the environment

## Evidence

check48.py on 1.10.0: 'environment changed: PROMPT' for every unit; the only variable that differs between bash and cmd started from bash
