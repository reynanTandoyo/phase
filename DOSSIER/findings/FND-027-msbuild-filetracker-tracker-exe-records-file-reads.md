<!-- dossier-format: 1 -->
# FND-027 · MSBuild FileTracker (Tracker.exe) records file reads of a whole process tree on

- kind: finding
- status: approved
- created: 2026-12-16T23:14:27+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:14:27+01:00 by reyna
- valid-from: 2026-12-16T23:14:27+01:00
- topic: testing
- history: 2026-12-16T23:14:27+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:14:27+01:00 reyna via reyna - claude: approved

## Observation

MSBuild FileTracker (Tracker.exe) records file reads of a whole process tree on Windows without admin rights, but not folder listings and not failed lookups of missing files

## Evidence

probe.py under Tracker.exe /e /m /o: src/a.txt (python) and src/b.txt (child cmd) logged; os.listdir('src') and os.path.exists('src/missing.txt') not logged
