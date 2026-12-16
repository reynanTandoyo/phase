<!-- dossier-format: 1 -->
# DEC-041 · Changed files are measured from the cycle's start commit; the guard refuses whole-suite tests in TEST

- kind: decision
- status: approved
- created: 2026-12-16T20:25:45+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T20:25:45+01:00 by reyna
- valid-from: 2026-12-16T20:25:45+01:00
- task: T-160
- tags: presets,git,guard
- topic: testing,hooks,config
- code: src/cmd/run.rs, src/guard/whole_suite.rs, src/guard/rules.rs, src/config.rs
- history: 2026-12-16T20:25:45+01:00 reyna via reyna - claude: created
- history: 2026-12-16T20:25:45+01:00 reyna via reyna - claude: approved

## Decision

phase start records the HEAD it started from (start_sha). phase run test gives test_cmd the files changed since start_sha and since the last test run, as PHASE_CHANGED_FILES / PHASE_CHANGED_SINCE_LAST_RUN (space-separated, empty with a _TRUNCATED=1 flag above 8000 characters) and as complete one-path-per-line files named by the _PATH variables; clean_ignore paths are left out. A new phase.toml key test_scope = "changed" (default) | "all" makes the guard refuse whole-suite test commands of the configured presets in TEST (plain cargo test or nextest without a target or filter, vitest/jest/npm test without files, pytest without a path or -k, flutter test without a path); changing it to all needs the owner. phase start and status warn when test_cmd itself is a whole-suite command.

## Reason

GitHub #8. Workers land on target_branch during a cycle, so a diff against target_branch is empty; the start commit is the target branch before the cycle. The owner wants targeted tests enforced, not suggested.

## Rejected

Diff against target_branch: empty during a cycle. Warning instead of refusal for whole-suite commands: the issue's goal is to stop them.
