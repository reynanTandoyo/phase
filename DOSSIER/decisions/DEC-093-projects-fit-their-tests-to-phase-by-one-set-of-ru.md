<!-- dossier-format: 1 -->
# DEC-093 · Projects fit their tests to phase by one set of rules

- kind: decision
- status: approved
- created: 2026-12-27T13:02:59+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T13:02:59+01:00 by reyna
- valid-from: 2026-12-27T13:02:59+01:00
- task: T-411
- standing: yes
- topic: testing
- history: 2026-12-27T13:02:59+01:00 reyna via reyna - claude: created
- history: 2026-12-27T13:02:59+01:00 reyna via reyna - claude: approved

## Decision

The projects that use phase first refactor their tests so that they fit the test picker of phase and run side by side, before other work goes on. The rules for all languages are in docs/TEST-RULES.md of the phase repository and later in phase help tests (T-411).

## Reason

phase can only skip and share tests that touch little, are independent and have a file of their own topic. The owner asked for it on 2026-12-27, before the agents of Zephium and the other projects go on.

## Rejected

Rules in each project by itself: they would drift apart and repeat the same mistakes.
