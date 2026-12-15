<!-- dossier-format: 1 -->
# FND-007 · Orca-launched Antigravity sessions never load workspace .agents/hooks.json; user-level ~/.gemini/config/hooks.json groups do load

- kind: finding
- status: approved
- created: 2026-12-15T07:34:57+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T07:34:57+01:00 by reyna
- valid-from: 2026-12-15T07:34:57+01:00
- task: T-047
- software: antigravity,orca,phase
- topic: hooks
- history: 2026-12-15T07:34:57+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T07:34:57+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

Orca runs each Antigravity session with its own app-data folder (orca\agy-sessions\<hash>), so workspace trust is empty and workspace hooks are skipped; the hook process runs with cwd ~/.gemini/config, and the payload cwd is the agent's folder. With T-048's parser and the strict deny answer, a user-level phase group blocks Antigravity agents for real (DEC-022).

## Evidence

phase-live: a logging PreToolUse+SessionStart group in .agents/hooks.json logged nothing while an Orca Antigravity worker (neon low, ctx_d97ab88203e9) ran git status there. The same logger plus phase guard as a temporary named group in ~/.gemini/config/hooks.json logged the payload (artifactDirectoryPath under orca\agy-sessions\<hash>, cwd = the repo, toolCall name/args) and the worker's cargo test was denied: 'tool call denied by pre-tool hook: phase guard: CODE blocks test runs and builds ...' (ctx_36c8ad766179). The user file was restored byte for byte.
