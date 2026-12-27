<!-- dossier-format: 1 -->
# FND-060 · Rust tests lost when a dependency turns on their required feature

- kind: finding
- status: approved
- created: 2026-12-27T02:39:09+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T02:39:09+01:00 by reyna
- valid-from: 2026-12-27T02:39:09+01:00
- task: T-393
- topic: testing
- code: src/select/rust.rs
- history: 2026-12-27T02:39:09+01:00 reyna via reyna - claude: created
- history: 2026-12-27T02:39:09+01:00 reyna via reyna - claude: approved

## Observation

A Rust test target with required-features got no unit in 1.11.0 when the feature is turned on by a dev-dependency on the package itself or by another package in reach. phase computed features only from default features and rust_args, and did not name the target.

## Evidence

GitHub #64. Measured with cargo check --tests on a sample workspace with resolver 1 and 2: cargo counts features from every package in reach of -p; cargo tree -p <package> --depth 0 --format {f} printed the same set in 0.08 s.
