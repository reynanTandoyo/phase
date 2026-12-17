<!-- dossier-format: 1 -->
# FND-033 · phase test-changed --audit exits 0 with ok true when a selected unit fails; only

- kind: finding
- status: approved
- created: 2026-12-17T01:06:08+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T01:06:08+01:00 by reyna
- valid-from: 2026-12-17T01:06:08+01:00
- task: T-221
- topic: testing
- history: 2026-12-17T01:06:08+01:00 reyna via reyna - claude: created
- history: 2026-12-17T01:06:08+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed --audit exits 0 with ok true when a selected unit fails; only a failing skipped unit (MISSED) fails the audit, so --audit as test_cmd would pass the TEST gate with failing tests.

## Evidence

Read audit_report in src/cmd/test_changed.rs at 5fa77e66: with_failure is called only when missed is non-empty; the T-208 worker reported that a selected failing unit alone does not exit 1.
