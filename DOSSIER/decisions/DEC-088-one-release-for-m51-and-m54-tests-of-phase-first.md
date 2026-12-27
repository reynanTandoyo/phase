<!-- dossier-format: 1 -->
# DEC-088 · One release for M51 and M54, tests of phase first

- kind: decision
- status: superseded
- created: 2026-12-27T08:36:19+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T08:36:19+01:00 by reyna
- valid-from: 2026-12-27T08:36:19+01:00
- task: T-362
- topic: testing
- valid-until: 2026-12-27T10:53:00+01:00
- superseded-by: DEC-092
- history: 2026-12-27T08:36:19+01:00 reyna via reyna - claude: created
- history: 2026-12-27T08:36:19+01:00 reyna via reyna - claude: approved
- history: 2026-12-27T10:53:00+01:00 reyna via reyna - claude: superseded — by DEC-092

## Decision

M51 and M54 are one release, v1.15.0. No new work on it starts until the tests of phase itself are reorganised: no very large test files any more. The layout is decided separately.

## Reason

The owner on 2026-12-27: 'Ok combine both of them' and 'Please stop first and maybe we recreate the test first. No big ass test script.' 25 of 69 test files have over 1,000 lines; a change of a source file runs all 91 steps.
