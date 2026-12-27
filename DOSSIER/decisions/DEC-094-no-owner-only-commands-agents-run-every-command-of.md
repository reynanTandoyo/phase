<!-- dossier-format: 1 -->
# DEC-094 · No owner-only commands: agents run every command of phase with a recorded reason

- kind: decision
- status: approved
- created: 2026-12-27T16:21:38+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T16:21:38+01:00 by reyna
- valid-from: 2026-12-27T16:21:38+01:00
- task: T-433
- standing: yes
- topic: architecture
- supersedes: DEC-015
- history: 2026-12-27T16:21:38+01:00 reyna via reyna - claude: created
- history: 2026-12-27T16:21:38+01:00 reyna via reyna - claude: approved

## Decision

There are no owner-only commands any more. The orchestrating agent runs every command of phase itself. phase off, phase set --force, phase repair, phase config accept, phase baseline accept, phase hooks uninstall, phase queue free-screen and phase run test --all in a cycle need --reason "<why>" in place of a terminal. The reason is written to the journal and shown in phase status and at DONE. The orchestrator uses off, set --force, repair, hooks uninstall and run test --all only when the user asked for it or the normal way cannot work, never to get past a failing test, build or live check. An exception for a stack from phase test-changed, or enforce = false, still needs a yes of the user in the chat. A dispatched worker is refused all of these commands. The rest of DEC-015 stays: every command of a normal cycle is open to agents, --json answers name the next commands, each refusal lists each unmet condition with its fix, phase status --json is the single source of truth, phase help orchestrator and phase help worker print the playbooks, and phase defer moves a task out of the cycle only while todo shows it blocked. This also ends the terminal rule named in DEC-017, DEC-036, DEC-042, DEC-048, DEC-074 and DEC-079.

## Reason

The owner finds typing these commands in a terminal annoying.

## Rejected

Only phase config accept without a terminal: the other commands would stay annoying. No reason and no record: nobody would see that a rule was loosened.
