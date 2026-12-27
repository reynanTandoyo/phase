<!-- dossier-format: 1 -->
# FND-067 · One new folder marks all Python tests to run one at a time

- kind: finding
- status: approved
- created: 2026-12-27T08:24:51+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T08:24:51+01:00 by reyna
- valid-from: 2026-12-27T08:24:51+01:00
- task: T-375
- topic: testing
- history: 2026-12-27T08:24:51+01:00 reyna via reyna - claude: created
- history: 2026-12-27T08:24:51+01:00 reyna via reyna - claude: approved

## Observation

A Python test that creates a file or folder in the project folder marks every Python unit of the batch to run one at a time, because pytest itself lists that folder at every start. Safe, but slow; [test_select] shared_files turns it off for a path.

## Evidence

check114.py with 1.14.0 on 2026-12-27, sample py9: 'warning: 10 units run one at a time from now on: they all use out, and at least one unit writes it'
