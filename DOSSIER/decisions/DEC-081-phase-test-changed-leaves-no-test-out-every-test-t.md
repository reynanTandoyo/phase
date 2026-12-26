<!-- dossier-format: 1 -->
# DEC-081 · phase test-changed leaves no test out: every test that the project's own runner

- kind: decision
- status: approved
- created: 2026-12-27T00:50:44+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T00:50:44+01:00 by reyna
- valid-from: 2026-12-27T00:50:44+01:00
- task: T-351
- topic: testing
- code: src/select/rust.rs, src/select/rust_run.rs, src/select/js_run.rs, src/select/python_run.rs
- history: 2026-12-27T00:50:44+01:00 reyna via reyna - claude: created
- history: 2026-12-27T00:50:44+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed leaves no test out: every test that the project's own runner would run belongs to a unit. Rust: each library with test = true gets one rest unit that runs every test of the built test program that no module unit covers; every bin, example and bench with test = true gets a unit, and targets without their required features are left out as cargo test does. Vitest, Jest and pytest are asked for their test files with --all and --audit and whenever file names, config or toolchain changed. When phase cannot tell, the run says so.

## Reason

GitHub #49 and FND-057: tests were left out without a word, so the test stamp promised more than what ran. The owner approved the plan of M50 on 2026-12-27.

## Rejected

One remembered unit per found module (the proposal of #49): it needs a memory that can be out of date, and --dry-run would miss them before the first run. Only a warning: the tests would still not run.
