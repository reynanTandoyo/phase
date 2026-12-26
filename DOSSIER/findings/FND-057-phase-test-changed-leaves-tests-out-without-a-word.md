<!-- dossier-format: 1 -->
# FND-057 · phase test-changed leaves tests out without a word: Rust tests in modules declar

- kind: finding
- status: approved
- created: 2026-12-27T00:46:22+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T00:46:22+01:00 by reyna
- valid-from: 2026-12-27T00:46:22+01:00
- task: T-352
- topic: testing
- code: src/select/rust.rs, src/select/rust_run.rs, src/select/js.rs, src/select/python.rs
- history: 2026-12-27T00:46:22+01:00 reyna via reyna - claude: created
- history: 2026-12-27T00:46:22+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed leaves tests out without a word: Rust tests in modules declared by a macro (GitHub #49), a plain #[test] beside a test module or in a normal inline module, bins whose tests are behind a macro, examples and benches with test = true; JS files that only the project's own test.include names; Python doctests

## Evidence

Small repositories on phase 1.10.0: cargo test ran 4 tests where --all --dry-run had only the doc unit; 6 tests where it had doc and one module; vitest.config.js with checks/**/*.js had no unit for checks/a.js; pytest --collect-only listed m.py::m.f and phase did not
