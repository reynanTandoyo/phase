<!-- dossier-format: 1 -->
# FND-049 · Cycle times count the time after a failed build as BUILD: phase run build journa

- kind: finding
- status: approved
- created: 2026-12-24T17:37:49+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-24T17:37:49+01:00 by reyna
- valid-from: 2026-12-24T17:37:49+01:00
- task: T-266
- topic: state-machine
- history: 2026-12-24T17:37:49+01:00 reyna via reyna - claude: created
- history: 2026-12-24T17:37:49+01:00 reyna via reyna - claude: approved

## Observation

Cycle times count the time after a failed build as BUILD: phase run build journals build_bounce when it returns the cycle to CODE, but cycle_times in src/timing.rs has no case for it

## Evidence

Read in src/timing.rs (cycle_times matches only start, advance, back, set, off and the run entries) and src/cmd/run.rs (run_build writes build_bounce and sets CODE)
