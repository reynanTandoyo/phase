<!-- dossier-format: 1 -->
# DIG-026 · M47: shared Flutter calls and cargo options for phase test-changed (phase 1.9.0)

- kind: digest
- status: approved
- created: 2026-12-26T22:20:49+01:00
- author: reyna
- via: reyna - claude
- milestone: T-326
- tasks: T-326, T-327, T-328, T-329, T-330, T-331, T-339
- approved: 2026-12-26T22:20:49+01:00 by reyna
- valid-from: 2026-12-26T22:20:49+01:00
- history: 2026-12-26T22:20:49+01:00 reyna via reyna - claude: created
- history: 2026-12-26T22:20:49+01:00 reyna via reyna - claude: approved

## Summary

phase 1.9.0 makes phase test-changed fast for Flutter and usable for Rust projects with features (GitHub #44 and #45), so that it can be enforced next (#46).

The selected test files of a Flutter package run in one traced flutter test call (DEC-078, replaces DEC-050). The tracer reads which flutter_tester process runs which test file, so each file keeps its own result, trace and pass record. When that cannot be told, every file gets everything the call observed. A file that fails runs again alone. [test_select] dart_batch = false switches it off; dart test packages stay one file per call.

[test_select] rust_args passes cargo options such as --all-features to every cargo call. Options that change which tests run or where the output goes are refused. A changed rust_args makes the old records invalid.

--explain names the import path to a Dart file, and --dry-run points to flutter_test_config.dart when it makes one file select all tests.

Found on the way: 1.8.0 marked Flutter files as serial because every call writes build/test_cache; those marks are dropped once. A leftover dep-info file of a build with other features could hide an input of a Rust test. The environment digest counts variables that only name the session, so another shell runs everything again (FND-052, T-340 in M48).

Checked: 1976 tests; the real Flutter trace test; 40 real Flutter files in one call in 11 s (before: 20 s for 3 files), with fixtures, imports, a broken file and an audit; a crate with a feature; all 165 units of a copy of the todo repository in 113 s.

Not known yet: how it behaves with the 161 files of the project in #44. Rust doc tests and tests that start programs phase cannot follow run every time.
