<!-- dossier-format: 1 -->
# FND-039 · Parallel flutter test processes in one package corrupt its shared build/unit_tes

- kind: finding
- status: approved
- created: 2026-12-17T02:50:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T02:50:58+01:00 by reyna
- valid-from: 2026-12-17T02:50:58+01:00
- task: T-227
- topic: testing
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: created
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: approved

## Observation

Parallel flutter test processes in one package corrupt its shared build/unit_test_assets: in a MusicDownloader clone 55 Flutter test files failed with 'Asset packages/material_ui/shaders/ink_sparkle.frag does not contain appropriate...', even when run alone without phase, until build/ was deleted.

## Evidence

phase test-changed (jobs = CPU count) in C:/tmp/md-live: 55 FAILED Flutter files; flutter test test/track_info_back_test.dart alone failed with the shader exception, passed after rm -rf build; the same test passes in the original repository.
