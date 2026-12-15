<!-- dossier-format: 1 -->
# FND-011 · In LIVE_TEST, phase guard denied a Write to a scratch file outside the repositor

- kind: finding
- status: approved
- created: 2026-12-16T00:42:22+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T00:42:22+01:00 by reyna
- valid-from: 2026-12-16T00:42:22+01:00
- task: T-075
- tags: guard,live-test,worktrees
- topic: hooks
- code: src/guard/rules.rs::is_live_edit_allowed, src/cmd/guard.rs
- history: 2026-12-16T00:42:22+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T00:42:22+01:00 reyna via reyna - claude opus 5.5 high: approved

## Observation

In LIVE_TEST, phase guard denied a Write to a scratch file outside the repository (C:\Users\...\orca\chat-scratch\...\guard-cases.ps1) with 'LIVE_TEST blocks source edits: ... is not in live_edit_allowlist'. is_live_edit_allowed treats every absolute path outside the repo root as a blocked source edit.

## Evidence

Write tool call refused by the PreToolUse hook during the M13 live test on 2026-12-16; the same content written through the shell worked.
