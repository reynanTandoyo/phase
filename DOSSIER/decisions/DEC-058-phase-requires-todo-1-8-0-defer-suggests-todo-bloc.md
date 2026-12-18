<!-- dossier-format: 1 -->
# DEC-058 · phase requires todo 1.8.0; defer suggests todo block --release

- kind: decision
- status: approved
- created: 2026-12-18T08:46:17+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T08:46:17+01:00 by reyna
- valid-from: 2026-12-18T08:46:17+01:00
- task: T-244
- topic: architecture
- code: src/prereq.rs, src/cmd/defer.rs
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: created
- history: 2026-12-18T08:46:17+01:00 reyna via reyna - claude: approved

## Decision

phase refuses todo older than 1.8.0 (was 1.6.0, DEC-038). phase defer's fix for a task that is not blocked is todo block <id> --note <why> --release --agent <agent>.

## Reason

todo 1.8.0 adds block --release, so a deferred task no longer holds its files. Owner approved the M31 plan on 2026-12-18.
