<!-- dossier-format: 1 -->
# FND-070 · Every start of cargo build writes .cargo-build-lock, .cargo-artifact-lock and .d

- kind: finding
- status: approved
- created: 2026-12-27T16:18:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T16:18:29+01:00 by reyna
- valid-from: 2026-12-27T16:18:29+01:00
- task: T-426
- topic: testing
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: approved

## Observation

Every start of cargo build writes .cargo-build-lock, .cargo-artifact-lock and .d files in the target folder, and Vite's Svelte plugin writes node_modules/.vite at each start, so phase 2.1.1 marks all units that start one.

## Evidence

GitHub #70 and #71, seen in a private project; Plan::is_harmless has no rule for these files
