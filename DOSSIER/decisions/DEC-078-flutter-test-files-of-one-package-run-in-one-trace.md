<!-- dossier-format: 1 -->
# DEC-078 · Flutter test files of one package run in one traced call, recorded per file

- kind: decision
- status: approved
- created: 2026-12-26T21:12:01+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T21:12:01+01:00 by reyna
- valid-from: 2026-12-26T21:12:01+01:00
- topic: cli
- supersedes: DEC-050
- code: src/select/dart_run.rs, src/cmd/test_changed.rs, tracer/windows/hook.cpp
- history: 2026-12-26T21:12:01+01:00 reyna via reyna - claude: created
- history: 2026-12-26T21:12:01+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed runs the selected Flutter test files of one package in one flutter test call, also under the tracer, and still records each file on its own. The tracer reports which flutter_tester process runs which test file (from the listener.dart beside its last argument). What such a process and its children observed belongs to that file; what the shared tool and compiler processes observed belongs to every file of the call, except the Dart sources of the repository, which belong to a file by its import graph. When a test file cannot be matched to its process, every file of the call gets everything the call observed, so no needed test is ever skipped. A file that fails in the shared call runs again alone; a file marked serial never joins one. dart test packages keep one run per file. [test_select] dart_batch = false switches shared calls off. Two calls of one package never run at the same time.

## Reason

GitHub #44: each file started alone costs 6 to 26 s, most of it start and compile time; one call is 3.5 to 12 times faster. Checked on 2026-12-26 with Flutter 3.50.4: each flutter_tester gets its own listener.dart, which imports exactly one test file. The owner asked for #44 to be planned and built. DEC-050 kept one run per file because parallel flutter test processes share the build folder; one call has no such race. DEC-044 stays: selection still rests on what each unit observed.

## Rejected

Giving every file everything the call read (safe, but later selects too many): kept only as the fallback. Untraced runs with traces made later: needs a passed-but-not-traced state.
