<!-- dossier-format: 1 -->
# FND-008 · phase status took about 2.2 s because it walked all build-cache folders on every call

- kind: finding
- status: approved
- created: 2026-12-15T21:54:23+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T21:54:23+01:00 by reyna
- valid-from: 2026-12-15T21:54:23+01:00
- task: T-063
- software: phase
- topic: cli
- code: src/cmd/status.rs
- history: 2026-12-15T21:54:23+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T21:54:23+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

phase status walked every build-cache folder on each call: about 2.2 s in the phase repo with 4.3 GB of target folders across the main checkout and 7 worktrees.

## Evidence

M11 LIVE_TEST, cycle-20261215T082137Z, timed phase status --json
