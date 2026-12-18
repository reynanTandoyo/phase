<!-- dossier-format: 1 -->
# FND-048 · The CODE -> TEST dispatch-record gate does not see a task created during the cyc

- kind: finding
- status: approved
- created: 2026-12-18T21:36:18+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T21:36:18+01:00 by reyna
- valid-from: 2026-12-18T21:36:18+01:00
- task: T-256
- topic: state-machine
- history: 2026-12-18T21:36:18+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:36:18+01:00 reyna via reyna - claude: approved

## Observation

The CODE -> TEST dispatch-record gate does not see a task created during the cycle and closed by hand without a dispatch, so it passes unchecked

## Evidence

M33 live test in a scratch repo with phase 0.9.0-dev: T-003 added after phase start, claimed and closed with todo done --commit HEAD --defer-verify, never dispatched; phase status listed no blocker for it and phase advance named only T-002. TodoCli does not override TodoInspector::finished_this_cycle (default empty), and check_dispatched_completions looks up only dispatched, scope_only and open_at_start IDs.
