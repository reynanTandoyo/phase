<!-- dossier-format: 1 -->
# FND-013 · Live test of M13 in a scratch Python-preset repo in CODE: the new phase guard go

- kind: finding
- status: approved
- created: 2026-12-16T00:42:47+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T00:42:47+01:00 by reyna
- valid-from: 2026-12-16T00:42:47+01:00
- task: T-072
- tags: guard,todo,verify,powershell
- topic: hooks
- code: src/guard/rules.rs, src/guard/shell.rs, src/cmd/run.rs
- history: 2026-12-16T00:42:47+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T00:42:47+01:00 reyna via reyna - claude opus 5.5 high: approved

## Observation

Live test of M13 in a scratch Python-preset repo in CODE: the new phase guard got all 15 hook payloads right (todo done/verify denied, --defer-verify and --no-verify allowed, PowerShell todo add with backtick text allowed, real PowerShell pytest runs denied). The 0.2.0 binary failed exactly the 6 cases from GitHub issue #1. In TEST, phase run test refused while one deferred check failed, todo gave that task back as blocked, and after the fix it passed and stamped.

## Evidence

guard-cases.ps1 against target/release/phase.exe and the installed 0.2.0 phase.exe; scratch repos phase-live-m13 and phase-live-m13b on 2026-12-16
