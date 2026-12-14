<!-- dossier-format: 1 -->
# DEC-004 · Declarative phase.toml with built-in stack presets and optional external hooks

- kind: decision
- status: approved
- created: 2026-12-15T00:05:20+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:20+01:00 by reyna
- valid-from: 2026-12-15T00:05:20+01:00
- standing: yes
- tags: config,toml,presets,adapters
- topic: config
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: approved

## Decision

Each repository configures phase via a committed phase.toml at the repo root. It supports combinable built-in stack presets (python, rust, flutter, node) for default blocked command patterns, plus target_branch (default main), test_cmd, build_cmd, optional open_tasks_cmd, optional unmerged_cmd (or built-in git worktree check), optional live_check_cmd, custom blocked_in_code and blocked_in_test regex lists, and block_edits_in_live_test (default true).

## Reason

Lets any software project adopt phase in 5-10 lines of TOML with zero hardcoded MusicDownloader assumptions.

## Rejected

Hardcoding pytest/cargo/flutter/todo commands inside the phase binary.
