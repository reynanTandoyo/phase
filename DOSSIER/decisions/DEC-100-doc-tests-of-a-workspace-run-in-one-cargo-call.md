<!-- dossier-format: 1 -->
# DEC-100 · Doc tests of a workspace run in one cargo call

- kind: decision
- status: approved
- created: 2026-12-29T19:12:49+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-29T19:12:49+01:00 by reyna
- valid-from: 2026-12-29T19:12:49+01:00
- task: T-474
- topic: testing
- history: 2026-12-29T19:12:49+01:00 reyna via reyna - claude: created
- history: 2026-12-29T19:12:49+01:00 reyna via reyna - claude: approved

## Decision

The selected doc tests of a Rust workspace run in one cargo test --workspace --doc call. When its output cannot be given to the units without doubt, they run one by one as before. Test programs still start only after the whole build, and a doc unit still depends on every .rs and .md file of its workspace.

## Reason

FND-079: 95 s instead of 436 s after a change in a shared crate, 80 s instead of 1317 s in the first run after an update.

## Rejected

Starting tests during the build: saves at best 82 s, limit was 3 minutes. Doc units only for packages that use the change: at most 38 s, nothing beside the one call, and a risk to miss a test.
