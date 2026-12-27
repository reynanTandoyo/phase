<!-- dossier-format: 1 -->
# DIG-030 · M53: small test history, fast choice of the tests

- kind: digest
- status: approved
- created: 2026-12-27T06:30:00+01:00
- author: reyna
- via: reyna - claude
- milestone: T-380
- tasks: T-380, T-381, T-382, T-383, T-384, T-396
- approved: 2026-12-27T06:30:00+01:00 by reyna
- valid-from: 2026-12-27T06:30:00+01:00
- history: 2026-12-27T06:30:00+01:00 reyna via reyna - claude: created
- history: 2026-12-27T06:30:00+01:00 reyna via reyna - claude: approved

## Summary

phase itself no longer costs minutes per test run in a project with a long history (#51, #62).

Measured with 200 tests that each read about 5400 files, 1.12.0 against 1.13.0: the history shrank from 233 MB to 0.6 MB, choosing the tests from 16 s to 1.2 s, and the peak memory of a full run from 1137 MB to 433 MB. Both versions picked the same tests.

- The history stores each path and digest once. Finished tests are added to a second file, passes.added.jsonl, and the main file is written at the end of a run. A stopped run keeps its passes.
- Paths that [test_select] ignore matches are not stored. Removing such an entry runs the tests it had left something out of.
- Every path outside git is looked up once per run, on several threads.
- Starting phase from a script or by hand in the same shell makes no difference (T-396). PATH still counts, so PowerShell and Git Bash still differ.

What to know: after the update every test runs once, because tests now start without the variables of the shell.
