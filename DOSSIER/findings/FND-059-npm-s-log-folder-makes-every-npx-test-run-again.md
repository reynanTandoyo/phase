<!-- dossier-format: 1 -->
# FND-059 · npm's log folder makes every npx test run again

- kind: finding
- status: approved
- created: 2026-12-27T02:22:02+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T02:22:02+01:00 by reyna
- valid-from: 2026-12-27T02:22:02+01:00
- task: T-392
- topic: testing
- history: 2026-12-27T02:22:02+01:00 reyna via reyna - claude: created
- history: 2026-12-27T02:22:02+01:00 reyna via reyna - claude: approved

## Observation

npx writes a log file into npm-cache/_logs at each start and lists that folder. The listing is an input of every JS unit that runs through npx, so all of them are selected again after any npm command on the PC.

## Evidence

live check of 1.11.0 in small Vitest 4, Vitest 5 and Jest repositories: --dry-run names abs:...npm-cache/_logs for every unit
