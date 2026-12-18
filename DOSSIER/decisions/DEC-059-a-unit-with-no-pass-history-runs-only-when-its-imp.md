<!-- dossier-format: 1 -->
# DEC-059 · A unit with no pass history runs only when its import-graph inputs changed since the cycle's start commit

- kind: decision
- status: approved
- created: 2026-12-18T08:50:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T08:50:58+01:00 by reyna
- valid-from: 2026-12-18T08:50:58+01:00
- task: T-240
- topic: testing
- supersedes: DEC-054
- revisit-if: a test without history that reaches files without importing them (like a ruff run over src, FND-026) is skipped while it should have run
- code: src/select/engine.rs, src/cmd/test_changed.rs
- history: 2026-12-18T08:50:58+01:00 reyna via reyna - claude: created
- history: 2026-12-18T08:50:58+01:00 reyna via reyna - claude: approved

## Decision

phase test-changed with no pass record for a unit (no history): during a cycle, the unit runs when one of its static import-graph inputs (DEC-043 rules: unresolvable means the whole project, plus manifests, lock and config files) changed between the cycle's start commit and the working tree; otherwise it is skipped with the reason 'no history, unchanged since <short sha>' and gets no pass record. Outside a cycle the base is the merge-base of HEAD and target_branch; on the target branch itself (merge-base equals HEAD), or without a base, every unit without history runs as before. Once such a unit runs it gets a normal pass record (with its trace), and from then on DEC-044 decides. --dry-run and the run report count the units without history (run and skipped). Failed units always run.

## Reason

GitHub #17: the first test-changed run on a repo selected all 2059 units (whole suite, including old known failures). The owner asked for the method that needs no owner action (2026-12-18). The cycle's start commit is the trusted baseline, as for DEC-041 and DEC-042. Replaces DEC-054 only to add the target-branch case found in T-240: there no change is measured, so skipping would leave the history empty forever.

## Rejected

Owner-only seed command: needs the owner each time a repo starts. Keep the full first run: the problem of #17. Project-level fallback: a one-crate repo still runs everything.
