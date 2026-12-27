<!-- dossier-format: 1 -->
# DEC-015 · phase is operated by the orchestrator agent: agent-first CLI contract and a narrow owner-only boundary

- kind: decision
- status: superseded
- created: 2026-12-15T00:37:12+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: agents,orchestrator,json,owner,tty
- topic: cli
- approved: 2026-12-15T00:39:12+01:00 by reyna
- valid-from: 2026-12-15T00:39:12+01:00
- valid-until: 2026-12-27T16:21:38+01:00
- superseded-by: DEC-094
- history: 2026-12-15T00:37:12+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:12+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: accepted
- history: 2026-12-27T16:21:38+01:00 reyna via reyna - claude: superseded — by DEC-094

## Decision

The primary user of phase is the orchestrating AI agent. Every command a normal cycle needs is open to agents: init, hooks/skill/agents install, start (with --only/--exclude to choose the cycle scope, which is frozen once the cycle starts), status, dispatch, run, advance, back, defer, model and log. With --json every answer includes a next field listing the exact commands to run next, and every refusal lists each unmet condition with the command that fixes it. phase status --json is the orchestrator's single source of truth: phase, stamps and their freshness, gate blockers, and in-scope tasks with level and dispatch assignment. phase help orchestrator and phase help worker print the playbooks; the installed skill, the AGENTS.md block and the SessionStart status point to them. Owner-only commands (phase off, phase set --force, phase repair, phase config accept for a loosening change, phase hooks uninstall) need an interactive terminal: stdin must be a console and the owner types a confirmation word. Agent shell tools have no console, and the guard also denies these subcommands anywhere in an agent's shell command text, including inside orca terminal send. When an agent reaches an owner-only step, phase prints the exact command for the owner. phase defer <id> --reason moves an in-scope task out of the cycle only while todo shows it blocked; deferrals are journaled and listed in status and in the DONE summary.

## Reason

Owner states that agents (the orchestrator) run phase, not the owner, and wants every gap closed. Agents follow tools reliably when each answer names the next step; the owner should be needed only to loosen rules or bypass enforcement.

## Rejected

Owner-operated CLI with terminal confirmation on everyday commands (DEC-014 draft): blocks autonomous runs. No owner boundary at all: lets the orchestrator switch enforcement off. Free mid-cycle exclude for agents: lets the orchestrator empty the scope to reach DONE.
