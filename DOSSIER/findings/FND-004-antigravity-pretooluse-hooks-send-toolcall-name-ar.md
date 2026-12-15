<!-- dossier-format: 1 -->
# FND-004 · Antigravity PreToolUse hooks send toolCall.name/args and only honor decision deny; phase guard failed open on every call

- kind: finding
- status: approved
- created: 2026-12-15T06:34:22+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T06:34:22+01:00 by reyna
- valid-from: 2026-12-15T06:34:22+01:00
- task: T-047
- software: antigravity,phase
- topic: hooks
- code: src/guard/parse.rs, src/cmd/guard.rs
- history: 2026-12-15T06:34:22+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T06:34:22+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

Antigravity runs workspace hooks from .agents/hooks.json via cmd /c with the hook's cwd set to .agents/. PreToolUse stdin is {conversationId, workspacePaths, hookEventName, cwd, toolCall:{id, name, args:{CommandLine, Cwd, ...}}, stepIdx}; to block, the hook exits 0 and prints {"decision":"deny","reason":...}; output is parsed strictly (protojson) and any hook error fails open. phase guard expected tool_name/tool_input and answered decision block, so every Antigravity call was allowed. Workspace hooks load only for trusted folders. Fix filed as T-048.

## Evidence

Scratch repo phase-live, cycle in CODE, hooks installed; Antigravity worker T-003 (gemini-4-neon medium, dispatched by phase) ran cargo test and cargo build --release (exit 0) and edit_file on phase.toml succeeded (probe-neon.md). Feeding the documented payload to phase guard --harness antigravity printed 'cannot read the hook input as a tool call; allowing'. Contract from Antigravity's built-in hooks guide in agy.exe.
