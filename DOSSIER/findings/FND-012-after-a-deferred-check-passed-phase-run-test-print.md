<!-- dossier-format: 1 -->
# FND-012 · After a deferred check passed, phase run test printed '1 deferred task checks pa

- kind: finding
- status: approved
- created: 2026-12-16T00:42:22+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T00:42:22+01:00 by reyna
- valid-from: 2026-12-16T00:42:22+01:00
- task: T-076
- tags: cli,json
- topic: cli
- code: src/cmd/run.rs
- history: 2026-12-16T00:42:22+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T00:42:22+01:00 reyna via reyna - claude opus 5.5 high: approved

## Observation

After a deferred check passed, phase run test printed '1 deferred task checks passed' (plural for one check).

## Evidence

Scratch repo phase-live-m13b in TEST: target/release/phase.exe run test after fixing T-002 printed '1 deferred task checks passed'.
