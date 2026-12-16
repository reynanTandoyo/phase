<!-- dossier-format: 1 -->
# DIG-005 · Digest of T-217: [M27] M26 live-test follow-ups: live-check survivors never block or break, status lists only pending cycle checks

- kind: digest
- status: approved
- created: 2026-12-17T00:15:31+01:00
- author: reyna
- via: reyna - claude
- milestone: T-217
- tasks: T-217, T-218, T-219
- approved: 2026-12-17T00:23:27+01:00 by reyna
- valid-from: 2026-12-17T00:23:27+01:00
- history: 2026-12-17T00:15:31+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:23:27+01:00 reyna via reyna - claude: approved

## Summary

M27 (done 2026-12-17) fixed the two M26 live-test findings.
live-check survivors now write to an append-mode log file that phase tails, and phase's own standard handles are never inherited by children on Windows, so phase run live-check returns at once also inside an agent's shell tool and the app keeps writing after phase exits (FND-030).
phase status --deferred lists only cycle tasks with a pending check (FND-031).
Logs of survivors stay in %TEMP%\phase-run while a survivor holds them.
