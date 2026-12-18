<!-- dossier-format: 1 -->
# DIG-014 · M35: cycle time per phase

- kind: digest
- status: approved
- created: 2026-12-18T22:24:02+01:00
- author: reyna
- via: reyna - claude
- milestone: T-257
- tasks: T-257, T-258, T-259
- approved: 2026-12-18T22:24:02+01:00 by reyna
- valid-from: 2026-12-18T22:24:02+01:00
- history: 2026-12-18T22:24:02+01:00 reyna via reyna - claude: created
- history: 2026-12-18T22:24:02+01:00 reyna via reyna - claude: approved

## Summary

M35 added cycle time per phase (DEC-066): src/timing.rs computes each cycle's CODE, TEST, BUILD and LIVE_TEST time, total and run counts from the journal (T-258); phase status shows the running cycle's Time line, reaching DONE and phase finish print the Cycle time, and phase log --cycles lists cycles, human and --json (T-259). TEST, BUILD and live-check passed on the first run. On this repository's journal it listed all 30 cycles; the M33 and M34 rows matched a hand calculation (24m15s and 9m12s).
