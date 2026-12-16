<!-- dossier-format: 1 -->
# DEC-031 · Custom gate commands pass on exit 0 with empty stdout; their refusals explain themselves

- kind: decision
- status: approved
- created: 2026-12-16T11:33:25+01:00
- author: reyna
- via: reyna - claude opus 5.5 high
- approved: 2026-12-16T11:33:25+01:00 by reyna
- valid-from: 2026-12-16T11:33:25+01:00
- task: T-078
- tags: gates,config,custom-commands
- topic: state-machine
- code: src/gates.rs
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: created
- history: 2026-12-16T11:33:25+01:00 reyna via reyna - claude opus 5.5 high: approved

## Decision

A custom gate command (unmerged_cmd, open_tasks_cmd) passes only when it exits 0 and prints nothing on stdout; anything on stdout is shown as the blocker, and summaries belong on stderr. Before running one, phase writes 'Running <name> (<cmd>)...' to stderr. A refusal names the exit code, says when the command exited 0 but printed on stdout, shows the first 2 and last 3 output lines, and gives the command itself as the fix. The contract is written in the README, the phase.toml template and the orchestrator playbook.

## Reason

GitHub issue #2: an audit that passed (exit 0, 'audit ok' on its last line) blocked CODE to TEST because it printed info lines; the refusal showed only the first 5 lines, no exit code, and suggested git merge, so the agent blamed a timeout and then the todo lock. A 5-minute command inside a 2-minute agent tool call looked like a hang.

## Rejected

Exit code only: existing commands that report blockers on stdout with exit 0 would start passing silently, a loosening. A configurable pass mode: one more setting for a rule a clear message already explains. phase advance --verbose with the full output: a long dump costs the agent context; the command itself can be run to see it.
