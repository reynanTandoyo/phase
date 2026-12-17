<!-- dossier-format: 1 -->
# FND-034 · The Windows tracer missed os.stat and os.path.exists in Python 3.12+: they call

- kind: finding
- status: approved
- created: 2026-12-17T01:29:06+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T01:29:06+01:00 by reyna
- valid-from: 2026-12-17T01:29:06+01:00
- task: T-220
- topic: testing
- history: 2026-12-17T01:29:06+01:00 reyna via reyna - claude: created
- history: 2026-12-17T01:29:06+01:00 reyna via reyna - claude: approved

## Observation

The Windows tracer missed os.stat and os.path.exists in Python 3.12+: they call GetFileInformationByName (NtQueryInformationByName), which opens no handle and was not hooked, so a stat of an existing file and a lookup of a missing one left no line. Rename and hard-link destinations were not recorded as written either.

## Evidence

Manual trace of python -c "import os; os.path.exists('missing.txt'); os.stat('x.txt')" under phase_trace_launch.exe wrote only P, E, C and J lines; select_completeness_tests failed with 'the trace does not contain the unit itself' for pytest units. After hooking NtQueryInformationByName and NtSetInformationFile all 14 tracer tests and 8 completeness tests pass (commit a9323c6).
