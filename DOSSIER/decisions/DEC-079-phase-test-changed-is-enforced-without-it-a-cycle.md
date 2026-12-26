<!-- dossier-format: 1 -->
# DEC-079 · phase test-changed is enforced: without it a cycle gets no test stamp

- kind: decision
- status: approved
- created: 2026-12-26T21:12:01+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T21:12:01+01:00 by reyna
- valid-from: 2026-12-26T21:12:01+01:00
- topic: cli
- code: src/cmd/run.rs, src/cmd/lifecycle.rs, src/config.rs, src/accepted.rs
- history: 2026-12-26T21:12:01+01:00 reyna via reyna - claude: created
- history: 2026-12-26T21:12:01+01:00 reyna via reyna - claude: approved

## Decision

phase enforces phase test-changed ([test_select] enforce = true by default). In a cycle, a passing phase run test gives a test stamp only when phase test-changed ran for every supported stack (Rust, Python, JS/TS, Dart/Flutter) that has tests in the repository; phase judges what ran, not how the command is written. phase start and phase run test refuse a test_cmd that visibly does not use it. Only the owner accepts enforce = false or a [[test_select.exception]] with a stack, a reason and an end (phase version or date); an expired exception stops the next phase start. A whole run stays possible with phase run test --all: by the owner in a cycle, by anyone in DONE and OFF. The rule applies to cycles started by a phase version that has it; a cycle that is already running keeps its old rules.

## Reason

GitHub #46: none of the six repositories on this PC used phase test-changed in its cycle; the rule was only text and a warning that agents ignored. The owner asked for #46 to be planned and built, after #44 and #45.

## Rejected

A better warning only: agents ignored it. Judging the text of test_cmd alone: a script hides a whole-suite run.
