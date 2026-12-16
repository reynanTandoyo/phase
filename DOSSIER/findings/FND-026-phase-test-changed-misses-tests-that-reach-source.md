<!-- dossier-format: 1 -->
# FND-026 · phase test-changed misses tests that reach source files without importing them:

- kind: finding
- status: approved
- created: 2026-12-16T23:14:26+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:14:26+01:00 by reyna
- valid-from: 2026-12-16T23:14:26+01:00
- topic: testing
- history: 2026-12-16T23:14:26+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:14:26+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed misses tests that reach source files without importing them: tests/test_ruff_baseline.py in MusicDownloader runs ruff over src and tests, but a change to src/music_dl/backup.py does not select it

## Evidence

phase test-changed --explain src/music_dl/backup.py does not list test_ruff_baseline.py; in a temp clone, adding 'except Exception:' to backup.py makes that test fail (BLE001 1 found, 0 recorded)
