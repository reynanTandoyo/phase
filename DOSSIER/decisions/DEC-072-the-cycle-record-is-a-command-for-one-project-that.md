<!-- dossier-format: 1 -->
# DEC-072 · The cycle record is a command for one project that an LLM can read, computed from the journal

- kind: decision
- status: approved
- created: 2026-12-25T12:30:06+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-25T12:30:06+01:00 by reyna
- valid-from: 2026-12-25T12:30:06+01:00
- task: T-288
- standing: yes
- tags: history,cycle-time,journal
- topic: cli
- history: 2026-12-25T12:30:06+01:00 reyna via reyna - claude: created
- history: 2026-12-25T12:30:06+01:00 reyna via reyna - claude: approved

## Decision

phase history gives the record of all cycles of one project, made for an LLM to read: compact text and JSON, computed from the journal on every call. No HTML page, no view over several projects, no second record and no file in the repository.

## Reason

The owner wants to know how long cycles took and what ran, and asked for one record per project, not as HTML, just something an LLM can read (2026-12-25). The journal already holds the cycles from the first one on, and a second record could disagree with it.

## Rejected

An HTML overview over all projects: the owner does not want it. A summary file written at phase finish and pushed with the code: not asked for, and it would be public in a public repository.
