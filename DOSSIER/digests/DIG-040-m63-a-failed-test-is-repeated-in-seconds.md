<!-- dossier-format: 1 -->
# DIG-040 · M63: a failed test is repeated in seconds

- kind: digest
- status: approved
- created: 2026-12-29T20:30:23+01:00
- author: reyna
- via: reyna - claude
- milestone: T-488
- tasks: T-488, T-489, T-490, T-491, T-492
- approved: 2026-12-29T20:30:27+01:00 by reyna
- valid-from: 2026-12-29T20:30:27+01:00
- history: 2026-12-29T20:30:23+01:00 reyna via reyna - claude: created
- history: 2026-12-29T20:30:27+01:00 reyna via reyna - claude: approved

## Summary

Released as 2.4.3 on 2026-12-29 for GitHub #87.

- A failed test step is repeated at once in the place that phase run test already holds (DEC-101). Before, it gave the place back and once waited 47 minutes for a test of one second.
- phase waits for a run without neighbours only when a step fails again and another project was beside the run.
- A repeat leaves out tests that always run when they passed in the same run (PHASE_RUN_STARTED_AT).
- Checked: 334 of 334 tests, live check 9 of 9, and the case of #87 with the release build in a small pytest project.
- Lesson: a test that waits for a place in the queue needs its own time limit; without one a wrong setup hung for 9 minutes.
