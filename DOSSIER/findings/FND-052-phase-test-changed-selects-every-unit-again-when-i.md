<!-- dossier-format: 1 -->
# FND-052 · phase test-changed selects every unit again when it starts from another shell or

- kind: finding
- status: approved
- created: 2026-12-26T22:20:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T22:20:29+01:00 by reyna
- valid-from: 2026-12-26T22:20:29+01:00
- task: T-340
- topic: cli
- history: 2026-12-26T22:20:29+01:00 reyna via reyna - claude: created
- history: 2026-12-26T22:20:29+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed selects every unit again when it starts from another shell or agent session: the environment digest counts variables that only name the session, such as CLAUDE_CODE_SESSION_ID, SHLVL and PWD

## Evidence

Live test of 1.9.0 in a clone of the todo repository: after 165 passes from Python, a dry run from Git Bash selected 165 of 165 units with the reason environment changed
