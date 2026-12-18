<!-- dossier-format: 1 -->
# DEC-065 · Generators use allowed_in_code; the CODE refusal and the playbooks point to it

- kind: decision
- status: approved
- created: 2026-12-18T21:11:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T21:11:58+01:00 by reyna
- valid-from: 2026-12-18T21:11:58+01:00
- task: T-254
- topic: hooks,config
- revisit-if: a generator must run in a phase where allowed_in_code does not apply
- code: src/guard/rules.rs, src/assets/orchestrator.md, src/assets/worker.md
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: approved

## Decision

No new generator config: an exact generator command goes in allowed_in_code (owner accepts). The CODE block refusal mentions allowed_in_code, and the orchestrator playbook says generator tasks need it; drift checks belong in the project's land check.

## Reason

GitHub #26 asked for a generator allow-list that already exists as allowed_in_code (DEC-048); it was not found because nothing pointed to it. The drift check fits the land check, which now gets the changed files.

## Rejected

A separate [generators] table (duplicates allowed_in_code); a built-in drift check in phase land (phase cannot know a generator's inputs).
