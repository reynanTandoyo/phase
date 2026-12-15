<!-- dossier-format: 1 -->
# ASM-004 · Agent shell tools run without a console on stdin in Claude Code and Antigravity

- kind: assumption
- status: approved
- created: 2026-12-15T00:37:36+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T00:37:36+01:00 by reyna
- valid-from: 2026-12-15T00:37:36+01:00
- state: confirmed
- tags: tty,owner,antigravity,claude
- topic: hooks
- settle-by: Run the phase TTY probe from a Claude Code PowerShell tool and an Antigravity run_command call during M6; the Claude Code Bash tool was already checked on 2026-12-15 and has no TTY.
- confirmed: 2026-12-15T07:32:53+01:00 by reyna
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: approved
- history: 2026-12-15T07:32:53+01:00 reyna via reyna - claude opus 5.5: confirmed — live check T-047 (FND-001, docs/live-checks.md): phase off refuses with owner_required from the Claude Code Bash and PowerShell tools and from Antigravity run_command

## Assumption

Commands started by agent shell tools (Claude Code Bash and PowerShell, Antigravity run_command, Orca workers' tools) have no console on stdin, so a console check separates the owner from agents.

## Reason

The owner-only boundary relies on agents having no interactive console; checked for the Claude Code Bash tool, not yet for Antigravity.

## Affects

owner-only command check

## Confirmation

live check T-047 (FND-001, docs/live-checks.md): phase off refuses with owner_required from the Claude Code Bash and PowerShell tools and from Antigravity run_command
