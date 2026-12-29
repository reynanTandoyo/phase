<!-- dossier-format: 1 -->
# FND-078 · pub writes package_graph.json in a random order

- kind: finding
- status: approved
- created: 2026-12-29T12:46:47+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-29T12:46:47+01:00 by reyna
- valid-from: 2026-12-29T12:46:47+01:00
- task: T-450
- topic: testing
- history: 2026-12-29T12:46:47+01:00 reyna via reyna - claude: created
- history: 2026-12-29T12:46:47+01:00 reyna via reyna - claude: approved

## Observation

flutter pub get writes the packages of .dart_tool/package_graph.json in another order each time, although nothing changed; .flutter-plugins-dependencies follows the dependency lists and keeps its order

## Evidence

Two flutter pub get --offline runs of one sample project: equal only when the packages are sorted by name (2026-12-29)
