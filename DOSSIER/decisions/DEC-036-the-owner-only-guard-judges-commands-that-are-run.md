<!-- dossier-format: 1 -->
# DEC-036 · The owner-only guard judges commands that are run, also through wrappers, not text in other arguments

- kind: decision
- status: approved
- created: 2026-12-16T11:33:25+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T11:33:25+01:00 by reyna
- valid-from: 2026-12-16T11:33:25+01:00
- task: T-085
- tags: guard,owner,false-positive
- topic: hooks
- code: src/guard/protect.rs
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: approved

## Decision

The guard refuses an owner-only phase command (off, set --force, repair, config accept, hooks uninstall) only where the command line runs it: at a command start, or inside the argument of a command that runs another one (cmd /c and /k, sh -c, bash -c, pwsh and powershell -Command or -c, Start-Process, wsl, env, the & call operator, orca terminal send). Text inside an argument of any other program, such as a todo add description or a commit message, is allowed.

## Reason

GitHub issue #3 point 6: a todo add whose description mentioned phase config accept was refused as owner-only. The guard is not the owner boundary: owner-only commands also need an interactive terminal (DEC-015), so the guard only has to catch real attempts, and false positives cost agents a detour.

## Rejected

Matching the text anywhere (before): refuses descriptions and commit messages. Judging only command starts without wrappers: cmd /c 'phase off' would pass.
