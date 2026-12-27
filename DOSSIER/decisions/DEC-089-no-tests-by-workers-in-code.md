<!-- dossier-format: 1 -->
# DEC-089 · No tests by workers in CODE

- kind: decision
- status: approved
- created: 2026-12-27T08:37:27+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T08:37:27+01:00 by reyna
- valid-from: 2026-12-27T08:37:27+01:00
- topic: testing
- history: 2026-12-27T08:37:27+01:00 reyna via reyna - claude: created
- history: 2026-12-27T08:37:27+01:00 reyna via reyna - claude: approved

## Decision

Task workers do not run their own tests before they land. The rule that no test runs in CODE stays as it is.

## Reason

The owner on 2026-12-27: a mistake costs the same whether it shows first or later. After the failed test run of 1.14.0 only 5 of 91 steps ran again.
