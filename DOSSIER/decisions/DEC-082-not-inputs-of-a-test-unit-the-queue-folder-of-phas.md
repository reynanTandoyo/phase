<!-- dossier-format: 1 -->
# DEC-082 · Not inputs of a test unit: the queue folder of phase, the two telemetry files of

- kind: decision
- status: approved
- created: 2026-12-27T00:50:45+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T00:50:45+01:00 by reyna
- valid-from: 2026-12-27T00:50:45+01:00
- task: T-345
- topic: testing
- code: src/select/trace.rs, tracer/windows/hook.cpp, src/select/rust_run.rs
- history: 2026-12-27T00:50:45+01:00 reyna via reyna - claude: created
- history: 2026-12-27T00:50:45+01:00 reyna via reyna - claude: approved

## Decision

Not inputs of a test unit: the queue folder of phase, the two telemetry files of Dart in %APPDATA%\.dart-tool, the Windows device \Device\DfsClient, and opening PhysicalDrive<n> without read or write access. A path below the DFS device, a UNC path and a raw read of a disk still count. A Rust doc unit that ran 0 doc tests is skipped until a file of its workspace, its environment or its toolchain changes; it keeps running every time when its inputs are not certain. Everything else of DEC-044 stays.

## Reason

GitHub #47 and T-345: these say when something ran or name a device, they hold no content a test depends on, and they made 9 of 89 units here and all 99 Vitest files of another project run every time. The owner approved the plan of M49 on 2026-12-27.

## Rejected

Ignoring every unresolved path: could hide a real input.
