<!-- dossier-format: 1 -->
# FND-041 · After M28's fixes a second traced selection on MusicDownloader still reran every

- kind: finding
- status: approved
- created: 2026-12-17T03:50:33+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T03:50:33+01:00 by reyna
- valid-from: 2026-12-17T03:50:33+01:00
- task: T-228
- topic: testing
- history: 2026-12-17T03:50:33+01:00 reyna via reyna - claude: created
- history: 2026-12-17T03:50:33+01:00 reyna via reyna - claude: approved

## Observation

After M28's fixes a second traced selection on MusicDownloader still reran every Dart unit and five Python units, only because of files the units themselves write on every run (Flutter telemetry log, PowerShell startup profile data, Flutter's cache lockfile, ~/.cargo/.global-cache, .venv/.lock, cargo build locks, the app's log).

## Evidence

phase test-changed --dry-run --json in C:/tmp/md-live after a full run: 213 of 367 skipped; changed paths counted: 144 dart-flutter-telemetry.log, 143 StartupProfileData-NonInteractive, 101 flutter bin/cache/lockfile, 22 .cargo/.global-cache, 10 flutter-app.log, 6 .venv/.lock.
