<!-- dossier-format: 1 -->
# DIG-041 · M64: a new terminal, PATH or phase update runs only the tests it can change

- kind: digest
- status: approved
- created: 2026-12-31T15:03:04+01:00
- author: reyna
- via: reyna - claude
- milestone: T-493
- tasks: T-493, T-494, T-495, T-496, T-497, T-498, T-499, T-500, T-501
- approved: 2026-12-31T15:03:04+01:00 by reyna
- valid-from: 2026-12-31T15:03:04+01:00
- history: 2026-12-31T15:03:04+01:00 reyna via reyna - claude: created
- history: 2026-12-31T15:03:04+01:00 reyna via reyna - claude: approved

## Summary

Released as 2.5.0 on 2026-12-31 for GitHub #88 and #89.

- PATH is compared by the programs and files a test looked for there, not by its text (DEC-102). phase keeps the text of PATH in its test history for that; every other value stays hashed.
- Variables of coding agents (AGY_* and four more) are left out, and [test_select] ignore_env names others. The tests do not see them, so none is skipped wrongly.
- where.exe lists every PATH folder completely and Flutter calls it. The tracer now logs only the names it looks for.
- Pub's version lists in the shared cache are no input (FND-080). Before, each online flutter pub get selected all Flutter tests of every project.
- A reason that all tests share is said once, with the changed PATH folders.
- Checked: 339 of 339 tests, live check 11 of 11. The new live/environment.py fails in 9 cases with 2.4.3 and passes with 2.5.0.
- phase leaves out everything below the temp folder, so a trial of PATH folders needs a folder outside it.
