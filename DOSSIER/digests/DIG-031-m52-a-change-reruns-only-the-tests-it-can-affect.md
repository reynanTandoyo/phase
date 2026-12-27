<!-- dossier-format: 1 -->
# DIG-031 · M52: A change reruns only the tests it can affect

- kind: digest
- status: approved
- created: 2026-12-27T08:24:58+01:00
- author: reyna
- via: reyna - claude
- milestone: T-369
- tasks: T-369, T-370, T-371, T-372, T-373, T-374, T-377, T-378, T-379, T-394, T-395, T-397, T-399
- approved: 2026-12-27T08:24:58+01:00 by reyna
- valid-from: 2026-12-27T08:24:58+01:00
- history: 2026-12-27T08:24:58+01:00 reyna via reyna - claude: created
- history: 2026-12-27T08:24:58+01:00 reyna via reyna - claude: approved

## Summary

A change reruns only the tests it can affect (#52, #59 first part, #60, #61, #63, #65, #66).

- pytest: only the test files that were asked for are looked at. A change in README.md, TODO.md or another test file no longer selects every Python test (#59). A new test file still does; that comes with 1.16.0.
- PATH: a search for a program depends only on the names it asked for. Installing or updating a program in a PATH folder selects nothing (#65).
- A program that a test ends at once no longer makes the test run always. A program that really ran unwatched still does (#63).
- Flutter: two processes with the same id are told apart, and a call that cannot be split still uses the imports (#61).
- Tests run one at a time only when they really disturb each other; the run names the file. shared_files names files that may be written at the same time (#52, #60).
- A test that cannot be started fails alone, and a run that ends early says what has no result (#66).
- Fixed: a change of a file that a Rust build script reads (rerun-if-changed) or of .cargo/config.toml selected no test. Every version since tracing began had this gap; it was found while preparing the live checks.

What to know: every Rust test runs once after the update. A Python test that creates a new folder in the project folder still marks the others to run one at a time (T-375, 1.16.0); shared_files turns that off.
