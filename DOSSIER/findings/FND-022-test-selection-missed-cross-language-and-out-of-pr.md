<!-- dossier-format: 1 -->
# FND-022 · Test selection missed cross-language and out-of-project inputs

- kind: finding
- status: approved
- created: 2026-12-16T21:17:54+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T21:17:54+01:00 by reyna
- valid-from: 2026-12-16T21:17:54+01:00
- task: T-192
- tags: select,ffi,git
- topic: testing
- code: src/select/engine.rs
- history: 2026-12-16T21:17:54+01:00 reyna via reyna - claude: created
- history: 2026-12-16T21:17:54+01:00 reyna via reyna - claude: approved

## Observation

In the M23 engine (T-178), project_inputs took only files inside the project folder and dropped the source files of every stack, so cross-language dependencies (Dart tests calling Rust through FFI, Python tests running a Rust binary) were not inputs and a needed test could be skipped, against DEC-043.

## Evidence

review of src/select/engine.rs project_inputs after T-184 landed
