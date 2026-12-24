<!-- dossier-format: 1 -->
# DEC-023 · Level-4 Antigravity default is gemini-4-neon-xhigh with no effort flag

- kind: decision
- status: superseded
- created: 2026-12-15T08:38:20+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T08:38:20+01:00 by reyna
- valid-from: 2026-12-15T08:38:20+01:00
- task: T-047
- topic: config
- supersedes: DEC-021
- valid-until: 2026-12-24T15:21:35+01:00
- superseded-by: DEC-067
- history: 2026-12-15T08:38:20+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T08:38:20+01:00 reyna via reyna - claude opus 5.5: approved
- history: 2026-12-15T08:38:27+01:00 reyna via reyna - claude opus 5.5: changed — supersedes DEC-021
- history: 2026-12-24T15:21:35+01:00 reyna via reyna - claude: superseded — by DEC-067

## Decision

Replaces DEC-021. An [[agents.levels.N]] entry may leave out effort; phase dispatch then launches without --effort and records the effort as the model default. phase init writes level 4 = claude claude-fable-5-2 high or antigravity gemini-4-neon-xhigh (no effort). Everything else in DEC-016 stays.

## Reason

agy models lists the effort tiers as model IDs (gemini-4-neon-low, -medium, -high, -xhigh). Orca 1.4.310 worker-start refuses gemini-4-neon with --effort xhigh and gemini-4-neon-xhigh with --effort xhigh, but accepts --model gemini-4-neon-xhigh without --effort and runs it as model gemini-4-neon at effort xhigh (ctx_38998eb7dc41). That restores the owner's original level-4 choice.

## Rejected

Keep gemini-4-neon high (DEC-021): weaker than the owner's choice. Always pass --effort: Orca refuses the xhigh model ID with any effort flag.
