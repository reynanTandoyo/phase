<!-- dossier-format: 1 -->
# DIG-002 · Digest of T-177: [M23] phase test-changed: deterministic test selection for Rust, Python, JS/TS and Dart/Flutter

- kind: digest
- status: approved
- created: 2026-12-16T23:41:06+01:00
- author: reyna
- via: reyna - claude
- milestone: T-177
- tasks: T-177, T-178, T-179, T-180, T-181, T-182, T-183, T-184, T-185, T-186, T-187, T-188, T-189, T-190, T-192
- approved: 2026-12-17T00:23:27+01:00 by reyna
- valid-from: 2026-12-17T00:23:27+01:00
- history: 2026-12-16T23:41:06+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:23:27+01:00 reyna via reyna - claude: approved

## Summary

M23 (done 2026-12-16) added phase test-changed for Rust, Python, JS/TS and Dart/Flutter: units, runners, a pass store, --dry-run, --explain and --all.
Its selection rule DEC-043 (inputs from the import graph) is replaced by DEC-044: the import graph missed tests that reach files without importing them (FND-026, ruff over src in MusicDownloader), so selection moves to traced observations (M25).
Found: other languages' files and files outside the project were not inputs at first (FND-022, fixed by T-192).
Found on the live test: relative-import parsing (T-182), dot-files as JS tests (T-183) and in_dir for a project at the folder itself (T-192) were wrong and fixed before the build.
Found: phase run test leaked its PHASE_CHANGED_* variables into nested runs; it now clears them first.
Precision on a real project was poor: one Python file selected 243-367 of 367 units because other-language files were inputs of every unit and 46 tests depended on everything through a computed import.
