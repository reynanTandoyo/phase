<!-- dossier-format: 1 -->
# FND-036 · flutter_tester.exe and dartaotruntime.exe are killed by the flutter tool after e

- kind: finding
- status: approved
- created: 2026-12-17T02:50:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T02:50:58+01:00 by reyna
- valid-from: 2026-12-17T02:50:58+01:00
- task: T-224
- topic: testing
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: created
- history: 2026-12-17T02:50:58+01:00 reyna via reyna - claude: approved

## Observation

flutter_tester.exe and dartaotruntime.exe are killed by the flutter tool after every test file, so their logs have no E line and every Dart unit was recorded as untraceable ('process N ended without reporting') and always ran.

## Evidence

Traced flutter test test/widget_test.dart: every process log has an E line except flutter_tester.exe and dartaotruntime.exe; phase test-changed --dry-run in the clone listed Dart units as always runs with 'ended without reporting'.
