<!-- dossier-format: 1 -->
# FND-002 · Orca accepted five of the seven default runner, model and effort pairs during cycle 1

- kind: finding
- status: approved
- created: 2026-12-15T02:09:35+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T02:09:35+01:00 by reyna
- valid-from: 2026-12-15T02:09:35+01:00
- task: T-030
- tags: orca,dispatch,antigravity,claude
- topic: hooks
- history: 2026-12-15T02:09:35+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T02:09:35+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

Orca worker-start accepted claude-haiku-5-5 xhigh, claude-sonnet-5-5 high and claude-opus-5-5 high (runtime admitted those exact settings) and antigravity gemini-4-neon low and medium (Antigravity reports only the configured settings, not what ran). claude-fable-5-2 high and gemini-4-neon xhigh were never launched, and phase dispatch itself was not run end to end through real Orca (T-047). Antigravity hit an individual usage limit once and Orca resumed the worker after the reset.

## Evidence

orca orchestration worker-start receipts and worker_done payloads of 40+ workers in cycle 1 on 2026-12-15.
