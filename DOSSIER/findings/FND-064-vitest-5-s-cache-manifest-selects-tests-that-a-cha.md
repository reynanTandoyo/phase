<!-- dossier-format: 1 -->
# FND-064 · Vitest 5's cache manifest selects tests that a change does not affect

- kind: finding
- status: approved
- created: 2026-12-27T07:11:07+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T07:11:07+01:00 by reyna
- valid-from: 2026-12-27T07:11:07+01:00
- task: T-398
- topic: testing
- history: 2026-12-27T07:11:07+01:00 reyna via reyna - claude: created
- history: 2026-12-27T07:11:07+01:00 reyna via reyna - claude: approved

## Observation

Vitest 5 rewrites node_modules/.vitest-cache/_manifest-*.json whenever a cache key changed. Tests that only read it are selected again after a change of another file. The manifest is never used to decide a test; the cached modules beside it have content-based names.

## Evidence

check115.py with phase 1.13.0 on 2026-12-27: src/a.js changed, lazy and b selected with 'changed: node_modules/.vitest-cache/_manifest-v5-30733348.json'; vitest dist/chunks/cli-api, writeManifest
