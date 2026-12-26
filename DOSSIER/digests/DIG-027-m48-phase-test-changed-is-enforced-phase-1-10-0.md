<!-- dossier-format: 1 -->
# DIG-027 · M48: phase test-changed is enforced (phase 1.10.0)

- kind: digest
- status: approved
- created: 2026-12-26T23:47:36+01:00
- author: reyna
- via: reyna - claude
- milestone: T-332
- tasks: T-332, T-333, T-334, T-335, T-336, T-337, T-338, T-340, T-341, T-342, T-343
- approved: 2026-12-26T23:47:36+01:00 by reyna
- valid-from: 2026-12-26T23:47:36+01:00
- history: 2026-12-26T23:47:36+01:00 reyna via reyna - claude: created
- history: 2026-12-26T23:47:36+01:00 reyna via reyna - claude: approved

## Summary

phase 1.10.0 enforces phase test-changed (GitHub #46, DEC-079). Before, none of the six repositories on this PC used it in its cycle; the rule was only text and a warning.

phase start and phase run test refuse a test_cmd that visibly does not use phase test-changed. After the tests passed, phase judges what really ran: every phase test-changed leaves a mark, and a supported stack with tests (Rust, Python, JS/TS, Dart/Flutter) without a mark, or run only with --all or --audit, gets no test stamp. Only the owner accepts [test_select] enforce = false or a [[test_select.exception]] with a stack, a reason and an end. An ended exception stops the next phase start. A cycle that an older phase started keeps its old rules.

phase run test --all runs every test: by the owner in a cycle, by anyone in DONE and OFF. phase status and phase history show how many tests were picked. phase status asks for an audit after ten finished cycles without one.

Found on the way: the first phase.toml of a repository was accepted unread, so an agent could switch the rule off without the owner (FND-053, T-341). phase test-changed passed its own switches on to the tests it starts (FND-054, T-342). Session, terminal and agent variables made every test run again in another shell (FND-052, T-340), and so did PROMPT, which cmd.exe adds (FND-055, T-343). All are fixed.

Checked: 2058 tests; 26 live checks in small repositories, with a whole suite, a whole suite hidden in a script, exceptions, an ended exception, a repository without tests and a cycle started by 1.9.0.

Known limit (DEC-054): a test that never ran through phase test-changed is judged by its code only, so a change of only a data file it reads does not select it. One phase test-changed --all per project closes that. Git Bash and PowerShell give tests a different environment, so a change between them runs every test again.
