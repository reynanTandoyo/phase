<!-- dossier-format: 1 -->
# FND-066 · The [env] table of .cargo/config.toml does not reach traced Rust tests

- kind: finding
- status: approved
- created: 2026-12-27T07:17:46+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T07:17:46+01:00 by reyna
- valid-from: 2026-12-27T07:17:46+01:00
- task: T-388
- topic: testing
- history: 2026-12-27T07:17:46+01:00 reyna via reyna - claude: created
- history: 2026-12-27T07:17:46+01:00 reyna via reyna - claude: approved

## Observation

phase starts Rust test programs itself under the tracer and does not set the variables of [env] in .cargo/config.toml or the library folders in PATH that cargo test sets. A test that needs them fails under the tracer and passes in its second try without it, or behaves differently.

## Evidence

src/select/rust_run.rs, unit_command and package_env: only CARGO, CARGO_MANIFEST_*, CARGO_PKG_* and CARGO_BIN_EXE_* are set; .cargo/config.toml of phase itself sets PHASE_QUEUE_DIR for its tests
