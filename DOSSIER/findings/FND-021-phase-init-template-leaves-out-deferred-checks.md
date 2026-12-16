<!-- dossier-format: 1 -->
# FND-021 · phase init template leaves out deferred_checks

- kind: finding
- status: approved
- created: 2026-12-16T16:51:30+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T16:51:30+01:00 by reyna
- valid-from: 2026-12-16T16:51:30+01:00
- task: T-159
- topic: config
- history: 2026-12-16T16:51:30+01:00 reyna via reyna - claude: created
- history: 2026-12-16T16:51:30+01:00 reyna via reyna - claude: approved

## Observation

The phase.toml written by phase init lists the optional keys but not deferred_checks, added in T-148 (DEC-038); a user cannot see the cycle/all switch without reading the README.

## Evidence

M21 live test: phase init in a scratch repo, phase.toml has no deferred_checks line
