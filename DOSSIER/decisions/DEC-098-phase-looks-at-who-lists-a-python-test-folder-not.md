<!-- dossier-format: 1 -->
# DEC-098 · phase looks at who lists a Python test folder, not at words in the code

- kind: decision
- status: approved
- created: 2026-12-29T10:50:57+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-29T10:50:57+01:00 by reyna
- valid-from: 2026-12-29T10:50:57+01:00
- task: T-454
- topic: testing
- history: 2026-12-29T10:50:57+01:00 reyna via reyna - claude: created
- history: 2026-12-29T10:50:57+01:00 reyna via reyna - claude: approved

## Decision

phase looks at who lists a Python test folder, not at words in the code

## Reason

The word rule of DEC-085 finds glob or walk in nearly every imported module of a real project, so one new test file ran 103 of 107 tests (GitHub #78). The pytest plugin of phase sees which code lists a folder. The owner agreed on 2026-12-29. This refines DEC-085: the words decide only when the plugin gave no notes or the test loaded compiled code of the repository; everything else of DEC-085 stays.

## Rejected

Leaving out every listing by the pytest process: a test that globs its folder would be skipped wrongly.
