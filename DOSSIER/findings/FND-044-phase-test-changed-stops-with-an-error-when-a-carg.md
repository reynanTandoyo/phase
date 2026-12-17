<!-- dossier-format: 1 -->
# FND-044 · phase test-changed stops with an error when a Cargo.toml inside a workspace belo

- kind: finding
- status: approved
- created: 2026-12-17T06:47:22+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T06:47:22+01:00 by reyna
- valid-from: 2026-12-17T06:47:22+01:00
- task: T-232
- topic: testing
- history: 2026-12-17T06:47:22+01:00 reyna via reyna - claude: created
- history: 2026-12-17T06:47:22+01:00 reyna via reyna - claude: approved

## Observation

phase test-changed stops with an error when a Cargo.toml inside a workspace belongs to a crate that is neither a member nor excluded (Zephium's vendor/async-imap, patched in from the root): cargo metadata --manifest-path on that manifest fails, and discover calls it for every Cargo.toml it finds.

## Evidence

GitHub #14; Zephium root Cargo.toml has members crates/*, desktop, xtask and async-imap = { path = vendor/async-imap }
