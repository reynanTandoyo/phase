<!-- dossier-format: 1 -->
# DEC-045 · The tracer for phase test-changed is phase's own process-level tracer (option B)

- kind: decision
- status: approved
- created: 2026-12-16T23:35:30+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:35:30+01:00 by reyna
- valid-from: 2026-12-16T23:35:30+01:00
- tags: tracing,windows,select
- topic: testing
- code: src/select
- history: 2026-12-16T23:35:30+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:35:30+01:00 reyna via reyna - claude: approved

## Decision

The tracer for phase test-changed is phase's own process-level tracer (option B), built into phase.exe and unpacked on first use to the phase folder: a small DLL loaded at process start with Microsoft Detours (MIT, vendored) that hooks only the Windows calls to open files, query attributes, list folders and start processes, and follows every child process (a 32-bit DLL for 32-bit children). Not in-process language hooks (option A), which cannot see native code or child programs such as ruff. Fail-safe and fast: every hook calls the original first and changes nothing; paths are logged once per process in batches; a unit that fails under the tracer is retried alone, then untraced, and one that passes only untraced always runs with a warning; units run in parallel on all CPUs by default and units whose traces show a clash run one at a time.

## Reason

Option A would have to mark many tests always-run to stay complete (PySide6 UI tests, Rust tests touching files, every test that starts git or ruff). MSBuild FileTracker misses folder listings and missing-file lookups (FND-027). The owner chose B on 2026-12-16 and asked to design out its downsides (risk, speed, 32-bit children).
