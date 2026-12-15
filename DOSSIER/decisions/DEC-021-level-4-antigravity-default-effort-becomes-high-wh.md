<!-- dossier-format: 1 -->
# DEC-021 · Level-4 Antigravity default effort becomes high while Orca refuses gemini-4-neon xhigh

- kind: decision
- status: superseded
- created: 2026-12-15T06:43:01+01:00
- author: reyna
- via: reyna - claude opus 5.5
- task: T-047
- software: orca,antigravity,phase
- tags: dispatch,effort
- topic: hooks
- revisit-if: orca orchestration worker-start accepts gemini-4-neon at xhigh
- approved: 2026-12-15T07:32:53+01:00 by reyna
- valid-from: 2026-12-15T07:32:53+01:00
- valid-until: 2026-12-15T08:38:27+01:00
- superseded-by: DEC-023
- history: 2026-12-15T06:43:01+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T06:43:01+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T07:32:53+01:00 reyna via reyna - claude opus 5.5: accepted
- history: 2026-12-15T08:38:27+01:00 reyna via reyna - claude opus 5.5: superseded — by DEC-023

## Decision

Amend DEC-016: phase init writes level 4 = claude claude-fable-5-2 high or antigravity gemini-4-neon high (instead of xhigh); everything else in DEC-016 stays.

## Reason

Live check T-047 (FND-005): Orca 1.4.310 orchestration worker-start rejects --agent antigravity --model gemini-4-neon --effort xhigh with invalid_argument, though orca agent models lists xhigh. With the DEC-016 default, every level-4 dispatch to Antigravity fails and falls back to claude-fable-5-2, so level 4 never mixes runners. high is the strongest Neon effort worker-start accepts (Orca's own default effort for Neon).

## Rejected

Keep xhigh and rely on the fallback: level 4 silently becomes Claude only. Patch Orca: not ours. Drop Antigravity from level 4: loses the mix the owner asked for.
