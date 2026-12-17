<!-- dossier-format: 1 -->
# DEC-052 · Guard block patterns ignore case on Windows

- kind: decision
- status: approved
- created: 2026-12-17T07:55:00+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T07:55:00+01:00 by reyna
- valid-from: 2026-12-17T07:55:00+01:00
- tags: guard,windows
- topic: hooks
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:55:00+01:00 reyna via reyna - claude: approved

## Decision

On Windows the blocked_in_code and blocked_in_test patterns, from presets and phase.toml, match without regard to case; allowed_in_code entries still need an exact, case-sensitive match.

## Reason

cmd and PowerShell run cargo for CARGO TEST or Cargo Build, so case-sensitive patterns let a test run or build pass the CODE guard (FND-045). Keeping allowed_in_code exact means a case variant of an allowed command is blocked. The owner asked Claude to decide the open questions and approved the choices in advance (2026-12-17).

## Rejected

Lower-casing the command before matching: it would also change what a custom pattern with capitals means.
