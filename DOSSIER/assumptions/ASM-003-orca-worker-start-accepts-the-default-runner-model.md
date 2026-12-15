<!-- dossier-format: 1 -->
# ASM-003 · Orca worker-start accepts the default runner, model and effort pairs of phase dispatch

- kind: assumption
- status: approved
- created: 2026-12-15T00:37:36+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T00:37:36+01:00 by reyna
- valid-from: 2026-12-15T00:37:36+01:00
- state: wrong
- tags: orca,antigravity,claude,dispatch,effort
- topic: hooks
- settle-by: Live phase dispatch smoke test of every default level and runner during M6.
- refuted: 2026-12-15T07:32:53+01:00 by reyna
- valid-until: 2026-12-15T07:32:53+01:00
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: approved
- history: 2026-12-15T07:32:53+01:00 reyna via reyna - claude opus 5.5: refuted

## Assumption

orca orchestration worker-start accepts --agent antigravity --model gemini-4-neon with --effort low, medium and xhigh, and --agent claude with claude-haiku-5-5 xhigh, claude-sonnet-5-5 high, claude-opus-5-5 high and claude-fable-5-2 high, and the worker runs with that model and effort.

## Reason

orca agent models lists gemini-4-neon for antigravity and claude-haiku-5-5, claude-sonnet-5-5, claude-opus-5-5, claude-fable-5-2 for claude, but which effort values each model accepts (low, medium, xhigh for Neon; xhigh for Haiku) is not verified.

## Affects

phase dispatch defaults in phase init

## Confirmation

live check T-047 (FND-005, FND-006): Orca 1.4.310 worker-start rejects gemini-4-neon xhigh; claude-fable-5-2 high, neon high and the cycle 1 pairs launch
