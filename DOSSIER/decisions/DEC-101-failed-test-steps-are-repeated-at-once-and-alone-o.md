<!-- dossier-format: 1 -->
# DEC-101 · Failed test steps are repeated at once, and alone only when they fail again

- kind: decision
- status: approved
- created: 2026-12-29T19:28:10+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-29T19:28:10+01:00 by reyna
- valid-from: 2026-12-29T19:28:10+01:00
- task: T-488
- topic: testing
- supersedes: DEC-075
- history: 2026-12-29T19:28:10+01:00 reyna via reyna - claude: created
- history: 2026-12-29T19:28:10+01:00 reyna via reyna - claude: approved

## Decision

A project can set retry_failed_alone = true in phase.toml (off by default). When test_cmd fails with reported failed steps that no accepted baseline excuses, phase run test repeats only those steps at once, in the place in the compute lane that it already holds, also when another project runs beside it. Only when a step fails again and another project was beside the run, phase gives the place back, waits for a run without neighbours and repeats the steps that are left once more. A step that is ok in either repeat counts as passed only in a repeat. When every failed step passes, the run passes and gives a stamp; the steps are listed, recorded in the journal and in phase history, and proposed as todo tasks. A step that fails in every repeat, is skipped or is not reported stays a failure. There is no repeat for a failed test stage. A repeat leaves out units that passed earlier in the same run. Without the key the rule of DEC-074 holds.

## Reason

GitHub #87: a test of 1.1 s waited 47 min 25 s for a run without neighbours. A step that passes beside other projects would pass alone too, so waiting first gains nothing. The owner agreed on 2026-12-29.

## Rejected

Always waiting for a run without neighbours (DEC-075): costs up to the whole run of another project for each repeat. Letting a small repeat start between two units of the other run: more complicated, and hardly needed once the repeat keeps its place.
