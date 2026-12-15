<!-- dossier-format: 1 -->
# DEC-022 · Antigravity guard is also installed in the user-level hooks file

- kind: decision
- status: approved
- created: 2026-12-15T07:33:09+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T07:33:09+01:00 by reyna
- valid-from: 2026-12-15T07:33:09+01:00
- task: T-047
- topic: hooks
- history: 2026-12-15T07:33:09+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T07:33:09+01:00 reyna via reyna - claude opus 5.5: approved

## Decision

Extends DEC-007 and DEC-017. phase hooks install for Antigravity writes .agents/hooks.json as before AND a named group phase in the user-level Antigravity hooks file ~/.gemini/config/hooks.json (PreToolUse with the same matcher running phase guard --harness antigravity), merged next to other groups such as Orca's orca-status without touching them. phase hooks uninstall removes that group, phase hooks status reports both files, and the hooks-installed gate requires both when [agents] uses antigravity. The guard protects the user-level group like the workspace file. Outside a repository with an accepted phase.toml the guard allows every call silently, so the global hook is a no-op there.

## Reason

Live check T-047 (FND-004): Orca starts every Antigravity worker with its own app-data folder, so a new worktree is never trusted and workspace hooks never load; the guard was never called. A temporary user-level phase group made Antigravity block cargo test in CODE.

## Rejected

Workspace file only: Antigravity workers launched by Orca would run unguarded. Asking the owner to trust each worktree: every dispatch creates a new folder.
