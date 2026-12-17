<!-- dossier-format: 1 -->
# DIG-007 · M28: traced selection works on MusicDownloader

- kind: digest
- status: approved
- created: 2026-12-17T04:44:01+01:00
- author: reyna
- via: reyna - claude
- milestone: T-222
- tasks: T-222, T-223, T-224, T-225, T-226, T-227, T-228, T-229, T-230
- approved: 2026-12-17T07:56:29+01:00 by reyna
- valid-from: 2026-12-17T07:56:29+01:00
- history: 2026-12-17T04:44:01+01:00 reyna via reyna - claude: created
- history: 2026-12-17T07:56:29+01:00 reyna via reyna - claude: approved

## Summary

The first real-project runs of traced selection on a MusicDownloader clone found and fixed: conhost.exe of console children counted as untraced (now recognised by image path), killed flutter_tester made Dart units untraceable (a process without an end line keeps its trace, because each hook logs before it returns; a failed log write deletes the log instead), pytest's cache made every Python unit changed (pytest runs with -p no:cacheprovider), ignored files rewritten with the same content reselected units (content hash when len or mtime differ), parallel flutter test runs corrupted build/ (Dart units of one package run one at a time), files a unit writes counted as inputs (they are outputs now), children with their own environment block were not traced (settings go as a Detours payload), traced commands were parsed by cmd twice (the command goes to the launcher in a file), and unresolved paths are named. Result on the clone: a full traced run of 367 units (32 min, Flutter one file at a time), then an unchanged rerun skips 362; the 5 that run are an existing failing test, two Rust doc tests and two units that open \??\PhysicalDrive0. Changing src/music_dl/backup.py selects 17 Python tests including tests/test_ruff_baseline.py (FND-026).
