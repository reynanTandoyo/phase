<!-- dossier-format: 1 -->
# DIG-006 · M25: traced test selection on Windows

- kind: digest
- status: approved
- created: 2026-12-17T02:51:22+01:00
- author: reyna
- via: reyna - claude
- milestone: T-197
- tasks: T-197, T-198, T-199, T-200, T-201, T-202, T-203, T-204, T-205, T-206, T-207, T-208, T-209, T-210, T-216, T-220, T-221
- approved: 2026-12-17T07:56:29+01:00 by reyna
- valid-from: 2026-12-17T07:56:29+01:00
- history: 2026-12-17T02:51:22+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:56:29+01:00 reyna via reyna - claude: approved

## Summary

phase test-changed now selects a unit by what its last passing run observed: phase builds and embeds its own Windows tracer (Microsoft Detours, MIT; 64-bit and 32-bit DLL plus a launcher) that records files opened, written, listed and looked up by the unit's whole process tree, with a Job object to find every process and NtQueryInformationByName and rename hooks added during TEST (FND-034). Each unit runs alone under the tracer: Python and JS/TS per test file, Dart per file, Rust per test executable with rustc dep-info as compile inputs. Pass store v2 keeps the observations; --explain names what a unit observed, --audit runs everything and fails on any failing unit (FND-033), units run in parallel by default with clash detection and a retry ladder. Without a working tracer every unit runs. The live check on a MusicDownloader clone found five real-project problems (FND-035..039: conhost processes, killed flutter_tester, pytest's cache, rewritten ignored files, parallel Flutter runs corrupting build/), filed as M28 (T-222).
