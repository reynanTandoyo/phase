<!-- dossier-format: 1 -->
# DEC-005 · Fast PreToolUse phase guard hook enforcing per-phase command and edit blocks

- kind: decision
- status: superseded
- created: 2026-12-15T00:05:20+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:20+01:00 by reyna
- valid-from: 2026-12-15T00:05:20+01:00
- standing: yes
- tags: hooks,guard,claude,antigravity,determinism
- topic: hooks
- valid-until: 2026-12-15T00:13:03+01:00
- superseded-by: DEC-009
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: approved
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: superseded — by DEC-009

## Decision

phase guard runs as a fast PreToolUse hook reading tool-call JSON on stdin and exiting in single-digit milliseconds. In CODE phase it blocks shell commands matching blocked_in_code (tests and builds); in TEST phase it allows tests and code fixes but blocks blocked_in_test (builds) until TEST is stamped green on current HEAD; in BUILD phase it blocks builds if HEAD or dirty state invalidates the test stamp; in LIVE_TEST phase it blocks source-file edits (Edit, Write, MultiEdit, edit_file, write_file) while allowing task/dossier/temp outputs so agents finish all live tests and file bugs instead of fixing mid-run. When inactive (OFF/DONE or no phase.toml), phase guard fails open.

## Reason

Deterministically blocks rule violations before execution across Claude Code, Antigravity, and subagents while adding negligible latency.

## Rejected

Relying solely on prose instructions or skills, which LLMs can violate under long context.
