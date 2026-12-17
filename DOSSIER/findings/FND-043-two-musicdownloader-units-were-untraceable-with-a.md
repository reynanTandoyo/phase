<!-- dossier-format: 1 -->
# FND-043 · Two MusicDownloader units were untraceable with a bare 'unresolved path' line on

- kind: finding
- status: approved
- created: 2026-12-17T03:50:42+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T03:50:42+01:00 by reyna
- valid-from: 2026-12-17T03:50:42+01:00
- task: T-230
- topic: testing
- history: 2026-12-17T03:50:42+01:00 reyna via reyna - claude: created
- history: 2026-12-17T03:50:42+01:00 reyna via reyna - claude: approved

## Observation

Two MusicDownloader units were untraceable with a bare 'unresolved path' line once; a traced rerun of tests/test_config.py had no such line, and the line does not say which path failed.

## Evidence

A dry run after the full run showed python:tests/test_config.py as 'always runs: unresolved path'; uv run pytest tests/test_config.py under phase_trace_launch.exe gave J=13 P=11 and no U line.
