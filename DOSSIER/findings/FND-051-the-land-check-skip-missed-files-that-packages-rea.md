<!-- dossier-format: 1 -->
# FND-051 · The land check skip missed files that packages read from outside

- kind: finding
- status: approved
- created: 2026-12-25T09:39:56+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-25T09:39:56+01:00 by reyna
- valid-from: 2026-12-25T09:39:56+01:00
- task: T-276
- tags: land,cargo
- topic: concurrency
- code: src/presets.rs
- history: 2026-12-25T09:39:56+01:00 reyna via reyna - claude: created
- history: 2026-12-25T09:39:56+01:00 reyna via reyna - claude: approved

## Observation

The skip rule of the built-in Rust land check looked only at whether a changed file lies inside a Cargo package. Rust code can read files from outside its package (include_str!, #[path], build scripts), so deleting such a file would have landed without a check. Found in review before the release; phase now also runs the check when a Rust file that can leave its package names the changed file or one of its folders.

## Evidence

read in src/presets.rs at 1a379057; test rust_land_check_depends_on_files_that_packages_read_from_outside
