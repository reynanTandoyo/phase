<!-- dossier-format: 1 -->
# FND-005 · Orca 1.4.310 worker-start rejects gemini-4-neon at effort xhigh although orca agent models lists it

- kind: finding
- status: approved
- created: 2026-12-15T06:34:22+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T06:34:22+01:00 by reyna
- valid-from: 2026-12-15T06:34:22+01:00
- task: T-047
- software: orca,antigravity,phase
- topic: hooks
- history: 2026-12-15T06:34:22+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T06:34:22+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

orca orchestration worker-start refuses --agent antigravity --model gemini-4-neon --effort xhigh with invalid_argument, while orca agent models advertises xhigh for that model. phase dispatch recorded the failed attempt and fell back to claude-fable-5-2 high as DEC-016 says, so a level-4 task never runs on Antigravity with the DEC-016 defaults.

## Evidence

phase dispatch T-002 --runner antigravity in phase-live: launch exit 1 'invalid_argument: Agent antigravity model gemini-4-neon does not support effort xhigh'; a direct orca orchestration worker-start with neon xhigh gave the same error; orca agent models --agent antigravity lists low, medium, high, xhigh (Extra) for gemini-4-neon.
