<!-- dossier-format: 1 -->
# FND-080 · Each online flutter pub get rewrites the files <pub cache>/hosted/<server>/.cach

- kind: finding
- status: approved
- created: 2026-12-31T14:30:16+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-31T14:30:16+01:00 by reyna
- valid-from: 2026-12-31T14:30:16+01:00
- task: T-501
- topic: testing
- history: 2026-12-31T14:30:16+01:00 reyna via reyna - claude: created
- history: 2026-12-31T14:30:16+01:00 reyna via reyna - claude: approved

## Observation

Each online flutter pub get rewrites the files <pub cache>/hosted/<server>/.cache/<package>-versions.json (_fetchedAt). They are read by the flutter call of every Flutter test, so all of them are selected in every project of the PC. A changed version line in pubspec.yaml selects only the tests that read that file themselves, so the second point of GitHub #88 needs no change.

## Evidence

Copy of a real app with 291 Dart tests, phase 2.4.3, 2026-12-31: 150 passed; then only the version line was changed: 147 named 30 version lists only, 3 one more file.
