<!-- dossier-format: 1 -->
# FND-038 · Git-ignored and outside files are digested by len and mtime only, so files a too

- kind: finding
- status: approved
- created: 2026-12-17T02:50:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T02:50:58+01:00 by reyna
- valid-from: 2026-12-17T02:50:58+01:00
- task: T-226
- topic: testing
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: created
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: approved

## Observation

Git-ignored and outside files are digested by len and mtime only, so files a tool rewrites with identical content on every run (Flutter's build/unit_test_assets) change the digest and reselect every unit that read them.

## Evidence

Read src/select/trace.rs digest (len:<bytes>:mtime:<ns>); flutter test rewrites build/unit_test_assets on each run (seen in the clone's build folder after the traced run).
