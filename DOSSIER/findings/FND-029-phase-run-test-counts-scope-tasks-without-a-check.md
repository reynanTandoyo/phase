<!-- dossier-format: 1 -->
# FND-029 · phase run test counts 'scope tasks without a check' as scope size minus pending

- kind: finding
- status: approved
- created: 2026-12-16T23:37:13+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:37:13+01:00 by reyna
- valid-from: 2026-12-16T23:37:13+01:00
- task: T-213
- tags: deferred-checks,run-test
- topic: cli
- code: src/cmd/run.rs
- history: 2026-12-16T23:37:13+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:37:13+01:00 reyna via reyna - claude: approved

## Observation

phase run test counts 'scope tasks without a check' as scope size minus pending deferred checks, so a scope task whose check was already verified is also counted there; the label must say 'with no pending check'

## Evidence

src/cmd/run.rs pending_in_scope/without_check after T-213 (11fdabb0): with_check = pending.max(checked)
