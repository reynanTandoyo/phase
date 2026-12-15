<!-- dossier-format: 1 -->
# DEC-025 · Pluggable worker launcher: Orca is the default, not a requirement

- kind: decision
- status: approved
- created: 2026-12-15T09:19:32+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T09:19:32+01:00 by reyna
- valid-from: 2026-12-15T09:19:32+01:00
- topic: config
- history: 2026-12-15T09:19:32+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T09:19:32+01:00 reyna via reyna - claude opus 5.5: approved

## Decision

Extends DEC-016. Each runner's launcher is its launch template plus an optional installed check. With the default Orca template phase checks orca agent installed as today. A runner with a custom launch template ([runners.<name>] launch) uses its own installed_check command when set (exit 0 means installed) and is treated as installed when none is set; phase then never calls orca for that runner. Supporting another agent workspace is a launch template, not a code change.

## Reason

phase dispatch refused without Orca even with a custom template, so users without Orca could not dispatch and the dispatch gate blocked their cycles unless enforce was turned off.

## Rejected

Keep Orca required: ties phase to one workspace app. Turning enforce off for non-Orca users: loses the model-per-level rule.
