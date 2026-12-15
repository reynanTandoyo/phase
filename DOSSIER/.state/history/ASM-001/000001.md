<!-- dossier-format: 1 -->
# ASM-001 · Antigravity workspace PreToolUse hooks (.agents/hooks.json) accept tool_name and

- kind: assumption
- status: approved
- created: 2026-12-15T00:05:08+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:08+01:00 by reyna
- valid-from: 2026-12-15T00:05:08+01:00
- state: open
- tags: hooks,antigravity,claude,guard
- topic: hooks
- settle-by: Live smoke test of a PreToolUse hook in Antigravity during M5/M6.
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: approved

## Assumption

Antigravity workspace PreToolUse hooks (.agents/hooks.json) accept tool_name and tool_input JSON on stdin and honor blocking responses identically to Claude Code or documented Antigravity hook schemas.

## Reason

Antigravity customization docs confirm hooks.json lifecycle hooks, but exact stdin/stdout fields for Windows run_command/edit_file need live verification before finalizing guard output format.
