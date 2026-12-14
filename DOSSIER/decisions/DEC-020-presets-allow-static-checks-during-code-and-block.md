<!-- dossier-format: 1 -->
# DEC-020 · Presets allow static checks during CODE and block only tests and builds

- kind: decision
- status: approved
- created: 2026-12-15T00:37:36+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: presets,code,static-checks
- topic: config
- approved: 2026-12-15T00:39:12+01:00 by reyna
- valid-from: 2026-12-15T00:39:12+01:00
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: accepted

## Decision

Built-in presets block test runners and build or package commands during CODE (pytest, cargo test, cargo build, flutter test, flutter build, npm test, vitest, jest, npm run build, plus project wrappers listed in blocked_in_code) but allow static checks: cargo check, cargo clippy, cargo fmt, flutter analyze, dart analyze, tsc --noEmit, eslint, ruff and mypy. A repository can still block them through blocked_in_code.

## Reason

Without compile and lint feedback during CODE, workers hand over code that does not compile and TEST turns into a compile-fix loop. Static checks produce no test or build result and cannot create a stamp.

## Rejected

Blocking cargo clippy, cargo build-as-check and analyzers in CODE (earlier T-007 plan).
