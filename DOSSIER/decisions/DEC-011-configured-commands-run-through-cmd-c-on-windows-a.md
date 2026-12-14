<!-- dossier-format: 1 -->
# DEC-011 · Configured commands run through cmd /C on Windows and sh -c on Unix

- kind: decision
- status: approved
- created: 2026-12-15T00:13:03+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T00:13:03+01:00 by reyna
- valid-from: 2026-12-15T00:13:03+01:00
- standing: yes
- tags: runner,windows,shell,cmd
- topic: architecture
- code: src/runner.rs
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:13:03+01:00 reyna via reyna - claude opus 5.5: approved

## Decision

phase runs every phase.toml command (test_cmd, build_cmd, open_tasks_cmd, unmerged_cmd, live_check_cmd) through cmd /C on Windows and sh -c on Unix. A phase.toml author who needs PowerShell writes it explicitly, for example pwsh -NoProfile -Command ... inside the command.

## Reason

cmd.exe is on every Windows machine and starts in milliseconds; pwsh 7 is not installed by default and Windows PowerShell adds hundreds of milliseconds of startup. One fixed shell per platform keeps quoting rules predictable for phase.toml authors.

## Rejected

pwsh or Windows PowerShell as the default runner shell; picking the shell per command at run time.
