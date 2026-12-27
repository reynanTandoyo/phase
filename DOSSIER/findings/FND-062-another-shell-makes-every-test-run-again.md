<!-- dossier-format: 1 -->
# FND-062 · Another shell makes every test run again

- kind: finding
- status: approved
- created: 2026-12-27T05:20:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T05:20:58+01:00 by reyna
- valid-from: 2026-12-27T05:20:58+01:00
- task: T-396
- topic: testing
- code: src/select/trace.rs
- history: 2026-12-27T05:20:58+01:00 reyna via reyna - claude: created
- history: 2026-12-27T05:20:58+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed selects every unit again when phase is started from another shell: a script in Git Bash has another SHELL than a command typed in Git Bash, and PowerShell lacks the variables that Git Bash sets.

## Evidence

Live test of 1.12.0: dry run in this repository, 90 of 90 units with 'environment changed: SHELL', from PowerShell 13 variables
