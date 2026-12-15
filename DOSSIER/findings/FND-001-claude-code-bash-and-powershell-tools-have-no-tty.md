<!-- dossier-format: 1 -->
# FND-001 · Claude Code Bash and PowerShell tools have no TTY: phase off refuses with owner_required

- kind: finding
- status: approved
- created: 2026-12-15T02:09:35+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T02:09:35+01:00 by reyna
- valid-from: 2026-12-15T02:09:35+01:00
- task: T-030
- tags: tty,owner,claude
- topic: hooks
- history: 2026-12-15T02:09:35+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T02:09:35+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

Commands run by the Claude Code Bash and PowerShell tools have no console on stdin, so phase's owner-only terminal check refuses them; this settles the Claude Code half of ASM-004. Antigravity run_command is still unchecked (T-047).

## Evidence

Cycle 1 LIVE_TEST on 2026-12-15: release phase.exe 0.1.0, phase off and phase set done --force from the Claude Code Bash tool and from the PowerShell tool both returned owner_required (exit 1).
