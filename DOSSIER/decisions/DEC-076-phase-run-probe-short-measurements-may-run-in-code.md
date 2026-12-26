<!-- dossier-format: 1 -->
# DEC-076 · phase run probe: short measurements may run in CODE and TEST, within limits

- kind: decision
- status: approved
- created: 2026-12-26T08:58:26+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T08:58:26+01:00 by reyna
- valid-from: 2026-12-26T08:58:26+01:00
- task: T-319
- standing: yes
- topic: config,hooks
- revisit-if: agents use probes to run tests or app builds in CODE, or the limits are often reached
- code: src/cmd/run.rs, src/presets.rs
- history: 2026-12-26T08:58:26+01:00 reyna via reyna - claude: created
- history: 2026-12-26T08:58:26+01:00 reyna via reyna - claude: approved

## Decision

phase run probe --reason <text> -- <command> runs one short measurement in CODE or TEST. It is on by default with a limit of 10 minutes for each probe (probe_minutes, 0 switches it off) and 5 for each cycle (probes_per_cycle); raising a limit in phase.toml needs the owner. Test runners, test_cmd, build_cmd and live_check_cmd stay refused. A probe waits in the compute lane, is written to the journal, and never gives a stamp or opens a gate. The guard still blocks builds and tests that are started directly in CODE.

## Reason

GitHub #34: a fix needed one measured number first, but a small release program could be built neither in CODE nor in TEST, so the value was chosen before it was measured. The owner agreed on 2026-12-26.

## Rejected

allowed_in_code (DEC-048): it needs the exact command and the acceptance of the owner, and every measurement is new. Off by default: every project would first need the owner to switch it on.
