<!-- dossier-format: 1 -->
# DEC-075 · Opt-in: failed test steps run once more, alone, and count as passed when they pass then

- kind: decision
- status: superseded
- created: 2026-12-26T08:58:25+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T08:58:25+01:00 by reyna
- valid-from: 2026-12-26T08:58:25+01:00
- task: T-316
- standing: yes
- topic: testing,config
- revisit-if: steps that passed only when alone turn out to be real errors, or the list of such steps in phase history keeps growing
- code: src/cmd/run.rs
- valid-until: 2026-12-29T19:28:10+01:00
- superseded-by: DEC-101
- history: 2026-12-26T08:58:25+01:00 reyna via reyna - claude: created
- history: 2026-12-26T08:58:25+01:00 reyna via reyna - claude: approved
- history: 2026-12-29T19:28:10+01:00 reyna via reyna - claude: superseded — by DEC-101

## Decision

A project can set retry_failed_alone = true in phase.toml (off by default; switching it on needs the owner). When test_cmd fails with reported failed steps that no accepted baseline excuses, phase run test runs only those steps once more, without a neighbour in the compute lane. A step that is reported ok in that second run counts as passed only when alone. When every failed step passes alone, the run passes and gives a stamp; the steps are listed, recorded in the journal and phase history, and proposed as todo tasks. A step that fails again, is skipped or is not reported stays a failure. At most one retry for each phase run test, none for a failed test stage. This is the one exception to the rule of DEC-074 that a shared failure stays a failure; without the key that rule holds.

## Reason

GitHub #35: six tests failed only because the PC was busy, and finding that out took a look by hand, a rerun by hand and a second full run. The owner agreed on 2026-12-26.

## Rejected

On by default: DEC-074 rejected an automatic repeat because it hides real failures and costs time. Keeping TEST open after the second pass: it needs another full run and tells nothing new.
