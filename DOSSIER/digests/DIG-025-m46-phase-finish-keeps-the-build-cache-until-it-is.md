<!-- dossier-format: 1 -->
# DIG-025 · M46: phase finish keeps the build cache until it is over the limit (phase 1.8.0)

- kind: digest
- status: approved
- created: 2026-12-26T20:14:54+01:00
- author: reyna
- via: reyna - claude
- milestone: T-322
- tasks: T-322, T-323, T-324, T-325
- approved: 2026-12-26T20:22:44+01:00 by reyna
- valid-from: 2026-12-26T20:22:44+01:00
- history: 2026-12-26T20:14:54+01:00 reyna via reyna - claude: created
- history: 2026-12-26T20:22:44+01:00 reyna via reyna - claude: approved

## Summary

phase 1.8.0 does what DEC-077 decided, for GitHub #42 and #43.

phase finish removes merged worktrees and target/phase-land-check every time, then measures the build cache fresh. It runs the clean command only when the size is above max_build_cache_gb (default 20) and says why it kept or cleaned the cache, also with --dry-run and in the JSON. phase run clean always cleans.

DEC-077 left two cases open; they follow the suggestions of #43. With max_build_cache_gb = 0, and in projects without a build-cache folder (python, node), the clean command runs every time as before.

Found on the way: the size was measured only in the top folder, so a Rust workspace in a subfolder (crates/ in MusicDownloader) counted as 0 GB and would never have been cleaned. The measurement now covers Cargo folders one or two levels down. A target folder moved with CARGO_TARGET_DIR is not measured; the README says so.

Not built: clean_below_free_gb from #42, because DEC-077 uses the size limit.

Checked: 1925 tests passed, and 21 live checks with the release binary in seven small projects.

Not known yet: how much time the kept cache saves per cycle in the real projects.
