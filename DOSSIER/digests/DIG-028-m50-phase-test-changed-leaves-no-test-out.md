<!-- dossier-format: 1 -->
# DIG-028 · M50: phase test-changed leaves no test out

- kind: digest
- status: approved
- created: 2026-12-27T02:23:25+01:00
- author: reyna
- via: reyna - claude
- milestone: T-351
- tasks: T-351, T-352, T-353, T-354, T-355, T-356, T-367
- approved: 2026-12-27T02:23:25+01:00 by reyna
- valid-from: 2026-12-27T02:23:25+01:00
- history: 2026-12-27T02:23:25+01:00 reyna via reyna - claude: created
- history: 2026-12-27T02:23:25+01:00 reyna via reyna - claude: approved

## Summary

What changed:

`phase test-changed` no longer leaves a test out silently (GitHub #49, FND-057, DEC-081).

- Rust: each library with `test = true` has the rest unit `rust:<pkg>:lib`. It runs every unit test that belongs to no module unit, for example in a module that a macro declares. The run names those tests.
- Rust: every program, example and bench with `test = true` has a unit. A target whose required features are off has none, as in `cargo test`.
- Rust: a source file that no target reaches counts for every unit without a trace (T-367, found in the review of T-353).
- JS/TS and Python: Vitest, Jest and pytest are asked which files they run as tests, always with `--all` and `--audit`, else when something the answer depends on changed. The answer is kept in the pass store.
- When a runner cannot list its files, every run says so, and `--all` and `--audit` say that it is not proven that every test file was found.

What to know:

- Projects may get more units, and tests that never ran before may fail. Run `phase test-changed --all` once per project after the update.
- A `js_runner` script of a project must pass on `list --filesOnly --json` (Vitest) or `--listTests --json` (Jest). The one of Zephium accepts one test file only, so runs there show the warning until it is changed.
- A pytest plugin of the project's own that changes which files are collected does not make phase ask again by itself; `--all` and `--audit` always ask.
