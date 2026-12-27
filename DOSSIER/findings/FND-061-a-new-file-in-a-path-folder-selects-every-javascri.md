<!-- dossier-format: 1 -->
# FND-061 · A new file in a PATH folder selects every JavaScript test

- kind: finding
- status: approved
- created: 2026-12-27T02:39:09+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T02:39:09+01:00 by reyna
- valid-from: 2026-12-27T02:39:09+01:00
- task: T-394
- topic: testing
- code: tracer/windows/hook.cpp, src/select/trace.rs
- history: 2026-12-27T02:39:09+01:00 reyna via reyna - claude: created
- history: 2026-12-27T02:39:09+01:00 reyna via reyna - claude: approved

## Observation

A program search through PATH makes the whole PATH folder an input of a test. A new file name in such a folder, for example phase.old.exe next to phase.exe after an update, selected all 817 JavaScript test files of a project.

## Evidence

GitHub #65; names_digest in src/select/trace.rs compares only the names, handle_directory_query in tracer/windows/hook.cpp drops the search pattern.
