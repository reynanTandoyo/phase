<!-- dossier-format: 1 -->
# DEC-009 · Fast PreToolUse phase guard: per-phase blocks, harness-native deny output, fail open on errors

- kind: decision
- status: approved
- created: 2026-12-15T00:13:03+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T00:13:03+01:00 by reyna
- valid-from: 2026-12-15T00:13:03+01:00
- standing: yes
- tags: hooks,guard,exit-codes,fail-open,claude
- topic: hooks
- supersedes: DEC-005
- code: src/cmd/guard.rs, src/guard
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: approved

## Decision

phase guard runs as a fast PreToolUse hook reading tool-call JSON on stdin and exiting in single-digit milliseconds. In CODE it blocks shell commands matching blocked_in_code (tests and builds); in TEST it allows tests and code fixes but blocks blocked_in_test (builds); in BUILD it blocks builds when HEAD or dirty state invalidates the test stamp; in LIVE_TEST it blocks source-file edits (Edit, Write, MultiEdit, NotebookEdit, edit_file, write_file) except live_edit_allowlist paths. phase guard is the one exception to the DEC-006 exit codes: it blocks only in the harness-native way (Claude Code: exit 0 with hookSpecificOutput permissionDecision deny JSON and a reason, or exit 2 with the reason on stderr; Antigravity: its documented blocking response), and allows with exit 0. It fails open (exit 0, one-line warning on stderr) when there is no phase.toml, the phase is OFF or DONE, or anything goes wrong inside the guard itself: invalid phase.toml, unreadable or corrupt state, git errors, malformed stdin. The guard is a guardrail against accidental premature tests, builds and live-test edits; it matches command text and cannot stop deliberate workarounds (wrappers, python -m, shell-based file writes). The HEAD SHA stamps checked by phase advance and phase run are the enforcement.

## Reason

Claude Code treats PreToolUse exit 1 as a non-blocking error (the tool still runs) and exit 2 as a block, so the generic 0/1/2/3 exit codes of DEC-006 would make the guard either ineffective or, on a broken phase.toml, block every tool call. The guard must never trap the owner's sessions because of its own failures.

## Rejected

Reusing DEC-006 exit codes for the guard (exit 1 does not block in Claude Code; exit 2 on config errors would block everything); failing closed on internal errors.
