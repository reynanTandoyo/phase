<!-- dossier-format: 1 -->
# DEC-067 · Worker models per level are built into phase.exe; phase.toml only overrides them

- kind: decision
- status: approved
- created: 2026-12-24T15:21:35+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-24T15:21:35+01:00 by reyna
- valid-from: 2026-12-24T15:21:35+01:00
- standing: yes
- tags: agents,models,dispatch
- topic: config,cli
- supersedes: DEC-023
- revisit-if: Antigravity gets a model at Fable level (add it to level 4), or Orca accepts gemini-4-neon with --effort xhigh
- code: src/levels.rs
- history: 2026-12-24T15:21:35+01:00 reyna via reyna - claude: created
- history: 2026-12-24T15:21:35+01:00 reyna via reyna - claude: approved

## Decision

The models live in src/levels.rs: level 1 = claude claude-haiku-5-5 xhigh or antigravity gemini-4-neon low; level 2 = claude claude-sonnet-5-6 low or antigravity gemini-4-neon medium; level 3 = claude claude-opus-5-6 low or antigravity gemini-4-neon at xhigh; level 4 = claude claude-opus-5-6 xhigh only; level 5 is never dispatched and needs the owner. This replaces the default list of DEC-016; the rest of DEC-016 stays. gemini-4-neon at xhigh is launched as --model gemini-4-neon-xhigh without --effort, because Orca 1.4.321 still refuses gemini-4-neon with --effort xhigh; an entry may leave out effort. A level set in phase.toml overrides the built-in list of that level and needs phase config accept. A level that holds exactly the defaults an older phase init wrote counts as not set. A running cycle keeps the list in force at phase start.

## Reason

The owner wants a model change to reach every project with the next phase update. Up to 0.10.0 each phase.toml held its own copy, so a change meant editing and accepting five files.

## Rejected

A global settings file in the user folder: a second place to look, and nothing versions it. Editing the copies in every project: needs an owner accept per project and touches repositories other sessions work in.
