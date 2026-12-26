<!-- dossier-format: 1 -->
# FND-054 · phase test-changed passes PHASE_TEST_ALL and PHASE_TEST_SELECTION_PATH on to the

- kind: finding
- status: approved
- created: 2026-12-26T23:14:05+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-26T23:14:05+01:00 by reyna
- valid-from: 2026-12-26T23:14:05+01:00
- task: T-342
- topic: cli
- code: src/select/trace.rs
- history: 2026-12-26T23:14:05+01:00 reyna via reyna - claude: created
- history: 2026-12-26T23:14:05+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed passes PHASE_TEST_ALL and PHASE_TEST_SELECTION_PATH on to the tests it starts, so tests that run phase themselves pick every unit

## Evidence

trace::strip_session_env_options in src/select/trace.rs at 7656af4c keeps every PHASE_* variable
