<!-- dossier-format: 1 -->
# FND-071 · The clash warning names only the file that the most units share, so each next fi

- kind: finding
- status: approved
- created: 2026-12-27T16:18:29+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T16:18:29+01:00 by reyna
- valid-from: 2026-12-27T16:18:29+01:00
- task: T-427
- topic: testing
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:18:29+01:00 reyna via reyna - claude: approved

## Observation

The clash warning names only the file that the most units share, so each next file needs another full run and another config accept.

## Evidence

GitHub #70; detect_clashes in src/cmd/test_changed.rs keeps one path for each unit
