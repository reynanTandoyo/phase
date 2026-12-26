<!-- dossier-format: 1 -->
# DEC-080 · The planner splits every task down to level 1 where the work is simple enough; l

- kind: decision
- status: approved
- created: 2026-12-26T23:02:35+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T23:02:35+01:00 by reyna
- valid-from: 2026-12-26T23:02:35+01:00
- topic: config
- history: 2026-12-26T23:02:35+01:00 reyna via reyna - claude: created
- history: 2026-12-26T23:02:35+01:00 reyna via reyna - claude: approved

## Decision

The planner splits every task down to level 1 where the work is simple enough; level 2 is not the floor. A complex task stays level 2, 3 or 4, kept with todo set --final and a reason, never forced down

## Reason

Owner, 2026-12-26: weekly usage was 58% after about two days, mostly Opus and Sonnet, and orchestrators still planned no lower than level 2; level 1 goes to Haiku. 'don't force it, if the task is complex it still can be level 2 or 3 or 4'. Planning itself stays cheap: few planning helpers.

## Rejected

Level 2 as the floor: sends simple work to the more expensive model. Forcing every task to level 1: complex work does not fit it.
