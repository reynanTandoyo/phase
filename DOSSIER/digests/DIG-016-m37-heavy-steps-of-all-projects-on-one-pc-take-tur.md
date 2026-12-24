<!-- dossier-format: 1 -->
# DIG-016 · M37: heavy steps of all projects on one PC take turns (phase 1.0)

- kind: digest
- status: approved
- created: 2026-12-24T18:49:09+01:00
- author: reyna
- via: reyna - claude
- milestone: T-262
- tasks: T-262, T-263, T-264, T-265, T-266, T-267
- approved: 2026-12-24T18:49:19+01:00 by reyna
- valid-from: 2026-12-24T18:49:19+01:00
- history: 2026-12-24T18:49:09+01:00 reyna via reyna - claude: created
- history: 2026-12-24T18:49:19+01:00 reyna via reyna - claude: approved

## Summary

phase 1.0.0 coordinates all repositories on one PC through a machine-wide queue in %LOCALAPPDATA%\phase\queue (DEC-068). Compute lane: run test, run build, baseline and test-changed, one at a time, at below-normal priority. Live lane: run live-check, one at a time, only while live_check_cmd runs, beside at most one compute job. CODE and hands-on testing never wait. Lanes are OS file locks, so a killed run frees its lane at once; there is no service and no setting.

Also new: phase queue, a Queue line in phase status, --no-wait (exit 3), waited_ms in the journal, and waiting left out of the cycle times. The time after a failed build now counts as CODE (FND-049).

Checked live with two throwaway projects and the release binary: two tests, two builds and two live checks each took turns; a live check ran beside a test; killing the running test started the waiting one within a second.

Learned while testing: the first two TEST runs failed only because of the new tests. Their repositories lacked todo and dossier, and two tests released the lane before the waiter had looked at it. New, never-seen programs sometimes stood still for about 5 seconds at start with no CPU use (probably the virus scanner), so the tests now reuse their fake tools.

Limits: commands started outside phase are not queued, among them cargo check by workers in CODE, and the lower priority does not reduce disk load.
