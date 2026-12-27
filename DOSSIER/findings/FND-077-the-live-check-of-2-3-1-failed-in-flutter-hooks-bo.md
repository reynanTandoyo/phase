<!-- dossier-format: 1 -->
# FND-077 · The live check of 2.3.1 failed in flutter_hooks: both tests were selected with t

- kind: finding
- status: approved
- created: 2026-12-27T19:30:42+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T19:30:42+01:00 by reyna
- valid-from: 2026-12-27T19:30:42+01:00
- task: T-444
- topic: testing
- history: 2026-12-27T19:30:42+01:00 reyna via reyna - claude: created
- history: 2026-12-27T19:30:42+01:00 reyna via reyna - claude: approved

## Observation

The live check of 2.3.1 failed in flutter_hooks: both tests were selected with the reason changed: . because the script makes the folder empty inside the sample. Flutter's notes were not among the reasons.

## Evidence

phase run live-check at 830b4c82
