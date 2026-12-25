<!-- dossier-format: 1 -->
# DIG-020 · Digest of T-283: [M41] GitHub #30 and #31: test-changed works with programs under cargo 1.100, and live-check works with bash scripts

- kind: digest
- status: approved
- created: 2026-12-25T12:25:20+01:00
- author: reyna
- via: reyna - claude
- milestone: T-283
- tasks: T-283, T-284, T-285, T-286, T-287
- approved: 2026-12-25T12:25:20+01:00 by reyna
- valid-from: 2026-12-25T12:25:20+01:00
- history: 2026-12-25T12:25:20+01:00 reyna via reyna - claude: created
- history: 2026-12-25T12:25:20+01:00 reyna via reyna - claude: approved

## Summary

phase 1.3.1 fixes GitHub #30 and #31.

#30, test-changed with cargo 1.100: cargo no longer puts a .d file beside a program (target/debug/<name>.exe); it lies in target/debug/build/<package>/<hash>/out. phase now finds it there by the program itself: the same file on disk (hard link), else identical content. When nothing matches, or several matches list different inputs, the inputs stay unknown and the units run. Integration tests started by phase get CARGO_BIN_EXE_<name>, and all units get CARGO, CARGO_MANIFEST_PATH and CARGO_PKG_* as under cargo test, through the environment of the run.

#31, live check with a bash script: the bash of Git for Windows cannot write to a file opened for appending only. The log is now opened for writing. This is safe because stdout, stderr and all children share one handle and one position: 8 processes wrote 4000 lines at once without a loss. A failed live check that printed nothing says so and names the command to run by hand.

Checked live with a real Rust project (cargo 1.100): the test that starts the program passes, unchanged units are skipped, and a change of src/main.rs selects them again. Doc tests always run, as before, because they cannot be traced one by one.

Lesson: a live test in a throwaway project that enters LIVE_TEST must run before phase itself enters LIVE_TEST; otherwise it waits for a screen that phase holds.
