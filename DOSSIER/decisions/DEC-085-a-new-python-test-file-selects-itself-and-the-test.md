<!-- dossier-format: 1 -->
# DEC-085 · A new Python test file selects itself and the tests that look through folders

- kind: decision
- status: approved
- created: 2026-12-27T06:55:21+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T06:55:21+01:00 by reyna
- valid-from: 2026-12-27T06:55:21+01:00
- task: T-375
- topic: testing
- code: src/select/python.rs, src/cmd/test_changed.rs
- history: 2026-12-27T06:55:21+01:00 reyna via reyna - claude: created
- history: 2026-12-27T06:55:21+01:00 reyna via reyna - claude: approved

## Decision

When a new Python test file is added, phase test-changed selects that file and only those Python tests whose own code could look through its folder: a test, a conftest.py above it or an imported repository file that uses listdir, scandir, iterdir, glob, rglob, walk, fwalk, iter_modules or walk_packages, an import that cannot be resolved, or a program the test starts that lists the folder. For every other Python test the names of other test files in a folder that only pytest itself listed are no input. A new conftest.py or a new normal module still selects all. Everything else of DEC-044 stays.

## Reason

pytest and the import system list the tests folder, so each new test file ran every Python test (GitHub #59). The listing by pytest itself says nothing about the test. The owner approved it on 2026-12-27.

## Rejected

Leaving folder listings of Python tests out completely: a test that globs its folder would be skipped wrongly.
