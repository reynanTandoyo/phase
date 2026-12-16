<!-- dossier-format: 1 -->
# DIG-003 · Digest of T-193: [M24] phase test-changed follow-ups from the M23 live test

- kind: digest
- status: approved
- created: 2026-12-16T23:41:06+01:00
- author: reyna
- via: reyna - claude
- milestone: T-193
- tasks: T-193, T-194, T-195, T-196
- approved: 2026-12-17T00:23:27+01:00 by reyna
- valid-from: 2026-12-17T00:23:27+01:00
- history: 2026-12-16T23:41:06+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:23:27+01:00 reyna via reyna - claude: approved

## Summary

M24 (done 2026-12-16) fixed three problems found in the M23 live test.
Found and fixed: untracked __pycache__ .pyc files were inputs of every Python unit, so each run reselected everything (FND-023, T-194; PEP 3147 makes the source the real input).
Found and fixed: a unit that failed showed reason 'new'; the pass store now keeps a failed set and shows 'failed last run' (FND-024, T-195).
Found and fixed: phase's own tests echoed fixture PHASE-STEP lines past libtest's capture and the outer phase run test counted them as steps; Ctx.quiet silences in-process runs (FND-025, T-196).
