<!-- dossier-format: 1 -->
# FND-053 · The first phase start of a repository accepts any phase.toml unread, so [test_se

- kind: finding
- status: approved
- created: 2026-12-26T23:00:37+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T23:00:37+01:00 by reyna
- valid-from: 2026-12-26T23:00:37+01:00
- task: T-341
- topic: cli
- code: src/accepted.rs
- history: 2026-12-26T23:00:37+01:00 reyna via reyna - claude: created
- history: 2026-12-26T23:00:37+01:00 reyna via reyna - claude: approved

## Observation

The first phase start of a repository accepts any phase.toml unread, so [test_select] enforce = false or an exception gets in without the owner, against DEC-079

## Evidence

accept_for_start in src/accepted.rs at 2dc20832 writes the first file without classifying it
