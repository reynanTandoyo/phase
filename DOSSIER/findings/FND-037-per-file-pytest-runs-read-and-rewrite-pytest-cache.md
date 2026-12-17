<!-- dossier-format: 1 -->
# FND-037 · Per-file pytest runs read and rewrite .pytest_cache/v/cache/lastfailed and nodei

- kind: finding
- status: approved
- created: 2026-12-17T02:50:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T02:50:58+01:00 by reyna
- valid-from: 2026-12-17T02:50:58+01:00
- task: T-225
- topic: testing
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: created
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: approved

## Observation

Per-file pytest runs read and rewrite .pytest_cache/v/cache/lastfailed and nodeids, so after a full traced run every Python unit was selected again as changed (MusicDownloader: 179 of 179 Python units).

## Evidence

phase test-changed --explain src/music_dl/backup.py in the clone after the traced run: every python unit 'selected: changed: .pytest_cache/v/cache/lastfailed, .pytest_cache/v/cache/nodeids'.
