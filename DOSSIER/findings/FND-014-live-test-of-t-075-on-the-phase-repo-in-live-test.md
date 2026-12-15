<!-- dossier-format: 1 -->
# FND-014 · Live test of T-075 on the phase repo in LIVE_TEST with target/release/phase.exe

- kind: finding
- status: approved
- created: 2026-12-16T00:53:55+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T00:53:55+01:00 by reyna
- valid-from: 2026-12-16T00:53:55+01:00
- task: T-075
- tags: guard,live-test,worktrees
- topic: hooks
- code: src/cmd/guard.rs, src/guard/rules.rs::is_inside
- history: 2026-12-16T00:53:55+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T00:53:55+01:00 reyna via reyna - claude opus 5.5 high: approved

## Observation

Live test of T-075 on the phase repo in LIVE_TEST with target/release/phase.exe guard: Write payloads to files outside the repository (orca chat-scratch, a not-yet-existing TEMP folder) were allowed; src/x.rs was denied as an absolute path, in mixed case with forward slashes, as a relative path, through ..\phase, and inside a temporary linked worktree; TODO.md stayed allowed. The installed phase ran the real todo verify --wave in TEST and verified T-075 and T-076.

## Evidence

8 hook payloads piped to phase guard on 2026-12-16; phase run test output '2 deferred task checks passed'
