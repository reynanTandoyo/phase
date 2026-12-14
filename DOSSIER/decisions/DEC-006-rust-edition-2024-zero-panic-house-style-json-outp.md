<!-- dossier-format: 1 -->
# DEC-006 · Rust Edition 2024 zero-panic house style, JSON output, and 0/1/2/3 exit codes

- kind: decision
- status: approved
- created: 2026-12-15T00:05:20+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:20+01:00 by reyna
- valid-from: 2026-12-15T00:05:20+01:00
- standing: yes
- tags: rust,cli,json,exit-codes,clippy
- topic: cli
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: approved

## Decision

Follow the exact Rust engineering standards of sibling tools todo and dossier: Rust Edition 2024 (rust-version 1.89), MIT license, clippy lints denying unwrap_used, expect_used, and panic in production code, LTO + strip + panic=abort release profile, --json machine-readable output on every command, and standard exit codes (0 = ok/allow, 1 = gate refused or rule blocked, 2 = invalid args/config, 3 = lock busy).

## Reason

Keeps todo, dossier, and phase completely consistent in build quality, CLI ergonomics, and sub-10ms hook speed.

## Rejected

Python implementation (slower ~200ms hook startup per tool call) or relaxed unwrap/panic rules.
