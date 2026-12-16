<!-- dossier-format: 1 -->
# FND-025 · In-process phase commands in phase's own tests echo fixture PHASE-STEP lines pas

- kind: finding
- status: approved
- created: 2026-12-16T22:21:07+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T22:21:07+01:00 by reyna
- valid-from: 2026-12-16T22:21:07+01:00
- task: T-196
- topic: testing
- history: 2026-12-16T22:21:07+01:00 reyna via reyna - claude: created
- history: 2026-12-16T22:21:07+01:00 reyna via reyna - claude: approved

## Observation

In-process phase commands in phase's own tests echo fixture PHASE-STEP lines past libtest capture; the outer phase run test counts them as real steps

## Evidence

M23 phase run test reported failed steps integration, api from tests/baseline_tests.rs fixtures; phase test-changed output showed PHASE-STEP rust:demo:test:a_test
