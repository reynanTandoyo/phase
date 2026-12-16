<!-- dossier-format: 1 -->
# FND-023 · Untracked __pycache__/*.pyc files are test-select inputs of every Python unit; e

- kind: finding
- status: approved
- created: 2026-12-16T22:21:07+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T22:21:07+01:00 by reyna
- valid-from: 2026-12-16T22:21:07+01:00
- task: T-194
- topic: testing
- history: 2026-12-16T22:21:07+01:00 reyna via reyna - claude: created
- history: 2026-12-16T22:21:07+01:00 reyna via reyna - claude: approved

## Observation

Untracked __pycache__/*.pyc files are test-select inputs of every Python unit; each run recompiles edited modules, so the next run reselects all units

## Evidence

scratch Python repo without .gitignore: after editing pkg/a.py and running, the next dry run selected 3 of 3 with reason pkg/__pycache__/a.cpython-313.pyc
