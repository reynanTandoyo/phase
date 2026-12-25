<!-- dossier-format: 1 -->
# DIG-019 · Digest of T-277: [M40] GitHub #29 and three follow-ups: no test runs twice in phase run test

- kind: digest
- status: approved
- created: 2026-12-25T11:12:32+01:00
- author: reyna
- via: reyna - claude
- milestone: T-277
- tasks: T-277, T-278, T-279, T-280, T-281, T-282
- approved: 2026-12-25T11:12:32+01:00 by reyna
- valid-from: 2026-12-25T11:12:32+01:00
- history: 2026-12-25T11:12:32+01:00 reyna via reyna - claude: created
- history: 2026-12-25T11:12:32+01:00 reyna via reyna - claude: approved

## Summary

phase 1.3.0 answers GitHub #29 (DEC-071): phase run test runs the test stages, then test_cmd, then the given-back retry and the deferred task checks. test_cmd gets the pending checks in PHASE_TASK_CHECKS_PATH and may write the task IDs it covered to PHASE_COVERED_CHECKS_PATH. phase marks them as verified only after exit 0 on the same commit and runs only the rest. Without a report nothing is skipped, so a project gains time only when its test script writes one.

checks_ms records the time of the task checks apart from test_cmd. A check that times out gets one second try before its task stays given back.

Side effects of 1.1.0 and 1.2.0, fixed: land checks run at below-normal priority, because several can run at once since they moved out of the land lock; phase status in LIVE_TEST says when the project does not have the screen (data.queue.has_screen).

Checked live with the release binary: a reported check is not marked after a failed run, a timed-out check passes on its second try, a covered check is verified without running, and an unknown ID is ignored with a warning. The screen line and the priority are covered by automatic tests with the real binary.

Learned while testing: five tests had to be corrected, none of them because of a fault in phase. One older test expected two units to overlap within 150 ms, which fails on a busy PC; such tests now wait for each other instead of the clock.

Seen in use: with five projects on the PC this cycle waited about 20 minutes in line. A live test that itself needs the compute lane keeps the screen while it waits.
