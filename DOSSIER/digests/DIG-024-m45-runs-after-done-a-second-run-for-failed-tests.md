<!-- dossier-format: 1 -->
# DIG-024 · M45: runs after DONE, a second run for failed tests, short measurements (phase 1.7.0)

- kind: digest
- status: approved
- created: 2026-12-26T11:18:50+01:00
- author: reyna
- via: reyna - claude
- milestone: T-313
- tasks: T-313, T-314, T-315, T-316, T-317, T-318, T-319, T-320
- approved: 2026-12-26T11:18:50+01:00 by reyna
- valid-from: 2026-12-26T11:18:50+01:00
- history: 2026-12-26T11:18:50+01:00 reyna via reyna - claude: created
- history: 2026-12-26T11:18:50+01:00 reyna via reyna - claude: approved

## Summary

phase 1.7.0 adds the three wishes of GitHub #34, #35 and #40.

After DONE and in OFF, phase run test, build and live-check are plain runs: they wait in the machine-wide queue and are recorded, give no stamp, open no gate and leave the finished cycle as it was. phase status shows them as Since the cycle, phase history as later runs, and phase start names a passed test run on the same commit.

With retry_failed_alone = true a project lets the failed steps of test_cmd run once more, alone, in the same phase run test (DEC-075). A step that is skipped or not reported in the second run counts as failed, and the second run does not count when HEAD or a tracked file changed. phase history counts how often a step passed only alone. The key is off by default.

phase run probe runs a short measurement in CODE or TEST, by default at most 10 minutes and five times per cycle, without a stamp (DEC-076). Test runners, test_cmd, build_cmd and live_check_cmd are refused; a cargo build of only an example or a bench is allowed.

Found on the way: the seat has to be given back before a run waits to be alone, or two projects would block each other. Refusing everything that contains build_cmd also refused the example of GitHub #34. One land test of phase itself ran out of its 30 seconds on the busy PC and passed alone.

Checked: 1902 tests passed; 23 live checks for this milestone and the 22 of M44 with the release binary, two projects retrying at the same time among them.

Not known yet: how often the projects will use probes and the second run. phase history counts both.
