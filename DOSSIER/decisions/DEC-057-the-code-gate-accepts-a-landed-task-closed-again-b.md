<!-- dossier-format: 1 -->
# DEC-057 · The CODE gate accepts a landed task closed again by a retry

- kind: decision
- status: approved
- created: 2026-12-18T08:46:17+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T08:46:17+01:00 by reyna
- valid-from: 2026-12-18T08:46:17+01:00
- task: T-243
- topic: architecture
- code: src/gates.rs
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: created
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: approved

## Decision

A done in-scope task whose finisher differs from its latest dispatch's agent passes the CODE gate when the cycle has a land record for it no earlier than that dispatch. Without such a land the DEC-016 check is unchanged.

## Reason

GitHub #20: todo verify --retry-given-back closes tasks as agent phase, and the gate refused them after a build bounce. Owner approved the M31 plan on 2026-12-18.

## Rejected

Running the retry under each worker's agent name: the workers have left; their names would be faked.
