<!-- dossier-format: 1 -->
# FND-045 · The blocked_in_code and blocked_in_test preset patterns are case-sensitive, so o

- kind: finding
- status: approved
- created: 2026-12-17T07:29:39+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T07:29:39+01:00 by reyna
- valid-from: 2026-12-17T07:29:39+01:00
- task: T-235
- topic: hooks
- history: 2026-12-17T07:29:39+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:29:39+01:00 reyna via reyna - claude: approved

## Observation

The blocked_in_code and blocked_in_test preset patterns are case-sensitive, so on Windows CARGO TEST or Cargo Build pass the CODE guard although cmd and PowerShell run cargo for them.

## Evidence

M29 TEST: guard_rules_tests asserted that GENERATOR.to_uppercase() is blocked in CODE and it was allowed; presets.rs patterns have no (?i)
