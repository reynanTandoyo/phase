<!-- dossier-format: 1 -->
# DIG-037 · M60: fewer needless tests, one Rust build, safe and fast landings, 2.4.0

- kind: digest
- status: approved
- created: 2026-12-29T15:26:42+01:00
- author: reyna
- via: reyna - claude
- milestone: T-448
- tasks: T-448, T-449, T-450, T-451, T-452, T-453, T-454, T-455, T-456, T-457, T-458, T-459, T-460, T-461, T-462, T-463, T-464, T-465, T-466, T-467, T-468, T-469, T-470, T-471, T-472, T-473, T-479, T-480, T-482
- approved: 2026-12-29T15:27:13+01:00 by reyna
- valid-from: 2026-12-29T15:27:13+01:00
- history: 2026-12-29T15:26:42+01:00 reyna via reyna - claude: created
- history: 2026-12-29T15:27:13+01:00 reyna via reyna - claude: approved

## Summary

Released as 2.4.0 on 2026-12-29; GitHub #74 to #86 are fixed.
- One cargo call builds all selected test programs of a workspace; doc tests still build per package (idea T-481).
- The built-in Rust land check runs in one fixed folder that git keeps at the commit to check. This also fixes #85: with 2.3.2 broken code could land, because cargo took over a package of another worktree. The live check proves both directions.
- Waiting tasks are checked together (DEC-099); a red test_cmd starts no task checks (DEC-097); the pytest plugin tells who lists a folder (DEC-098).
- FND-078: pub writes package_graph.json in another order each time. Only the run with real Flutter showed it; the unit tests with made-up files had passed.
- The new live scripts were tried during TEST with the test build. That found this bug and three mistakes in the scripts before BUILD.
- #86 came in during TEST and was fixed in the same cycle.
- T-479 (adopted) was not retried after its failed check: older bug, filed as its own task.
- Five new tests failed on their first run; all five were mistakes in the tests. Workers cannot run tests in CODE.
- Time: CODE 1 h 15 min, TEST 53 min, BUILD 2 min, LIVE_TEST 14 min, and over 2 h of waiting for other projects.
