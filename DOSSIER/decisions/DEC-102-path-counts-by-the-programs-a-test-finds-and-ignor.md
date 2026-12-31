<!-- dossier-format: 1 -->
# DEC-102 · PATH counts by the programs a test finds, and ignore_env names variables that do not count

- kind: decision
- status: approved
- created: 2026-12-31T14:19:28+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-31T14:19:28+01:00 by reyna
- valid-from: 2026-12-31T14:19:28+01:00
- task: T-493
- topic: testing
- code: src/select
- history: 2026-12-31T14:19:28+01:00 reyna via reyna - claude: created
- history: 2026-12-31T14:19:28+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed compares PATH by result, not by text: when PATH is the only changed variable, a unit counts as unchanged when every program name it looked for in the PATH folders resolves to the same file, or to nothing, in the old and in the new list. When that is not certain the unit runs. A test whose result depends on the text of PATH itself is no longer selected when only that text changes. A project may name further variables in [test_select] ignore_env; they are taken out of the environment of every test, like the built-in session variables. Everything else of DEC-044 stays.

## Reason

Each terminal has its own PATH and its own variables. A terminal update selected 478 of 478 tests, although every program stayed the same (GitHub #89). The trace already names what a test looked for. Leaving variables out of the environment of the tests keeps the selection right, because no test can read them.

## Rejected

Leaving PATH out completely: a test that finds another program would be skipped wrongly. Only a longer built-in list: each new tool needs a new phase version.
