<!-- dossier-format: 1 -->
# DEC-090 · A Rust test whose built program is the same is skipped

- kind: decision
- status: approved
- created: 2026-12-27T08:37:27+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T08:37:27+01:00 by reyna
- valid-from: 2026-12-27T08:37:27+01:00
- topic: testing
- history: 2026-12-27T08:37:27+01:00 reyna via reyna - claude: created
- history: 2026-12-27T08:37:27+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed may skip a Rust test unit when its test program, built from the current sources, is the same as at its last pass and everything it observed while it ran is unchanged.

## Reason

Every Rust test program holds the whole library, so a change of one source file selects nearly all of them (86 of 91 on 2026-12-27). The owner said OK on 2026-12-27. Built only if a measurement shows that it works.
