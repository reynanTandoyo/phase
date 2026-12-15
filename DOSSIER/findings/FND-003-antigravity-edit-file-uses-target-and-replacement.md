<!-- dossier-format: 1 -->
# FND-003 · Antigravity edit_file uses Target and Replacement fields

- kind: finding
- status: approved
- created: 2026-12-15T02:09:35+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T02:09:35+01:00 by reyna
- valid-from: 2026-12-15T02:09:35+01:00
- task: T-020
- tags: antigravity,guard,parse
- topic: hooks
- history: 2026-12-15T02:09:35+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T02:09:35+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

An Antigravity worker reported that its edit_file tool carries the old and new text in Target and Replacement (path in TargetFile); guard::parse now accepts them. Whether Antigravity's hooks.json PreToolUse honors phase guard's deny output is still unverified (ASM-001, T-047).

## Evidence

Report of an Antigravity (gemini-4-neon) worker on T-030 in cycle 1, 2026-12-15.
