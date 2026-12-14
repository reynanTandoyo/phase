<!-- dossier-format: 1 -->
# DEC-014 · Owner-only commands need a terminal; phase uses an accepted copy of phase.toml; tampering freezes the gates

- kind: decision
- status: declined
- created: 2026-12-15T00:30:58+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: owner,tty,guard,config,tamper,state,security
- topic: hooks
- declined-reason: Replaced by DEC-015 and DEC-017: agents operate phase, so the owner-only boundary is narrowed, per the owner's instruction in chat on 2026-12-15.
- history: 2026-12-15T00:30:58+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:30:58+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:37:48+01:00 reyna via reyna - claude opus 5.5: declined — Replaced by DEC-015 and DEC-017: agents operate phase, so the owner-only boundary is narrowed, per the owner's instruction in chat on 2026-12-15.

## Decision

1) Owner-only commands: phase off, phase set --force, phase exclude, phase start --exclude/--only, phase config accept, phase repair and phase hooks uninstall run only from an interactive terminal: stdin must be a console/TTY and the owner types a confirmation word. Agent shell tools have no TTY, so they are refused whatever wrapper is used. phase guard additionally denies these commands in agent tool calls with a clear reason. phase start, advance, back, run, status, log and model stay open to agents. 2) Accepted config: phase config accept (owner-only) copies phase.toml to <git-common-dir>/phase/config.accepted.toml, shared by all worktrees. Every phase command and the guard use only the accepted copy, so editing, deleting or branching phase.toml has no effect until the owner accepts it. phase start refuses while phase.toml differs from the accepted copy; mid-cycle, status warns about the difference. The guard also denies Edit/Write-type edits to phase.toml. 3) State integrity: the guard denies Edit/Write-type edits to <git-common-dir>/phase/ and shell commands that name it. Every journal entry stores the hash of the previous entry and of the resulting state, and state.json stores the head hash. If state.json or the journal is corrupt or does not match, the guard still fails open (DEC-009), but advance and run refuse until the owner runs phase repair; the guard fails open, the gates fail closed. 4) Hook configs: the guard denies Edit/Write-type edits to .claude/settings.json, .claude/settings.local.json and .agents/hooks.json, so an agent cannot remove the phase hooks. Known limits: a determined agent running as the same OS user can still forge state with a recomputed hash chain, or type into a real terminal through tools such as Orca; the journal records what phase saw.

## Reason

Agents must not be able to switch phase off, force a phase, narrow scope, weaken phase.toml (test_cmd, agents.enforce) or edit the state file, while the owner keeps every escape hatch of DEC-008. Text matching in the guard alone is bypassable (DEC-009), so each gap also needs a check that does not depend on command text.

## Rejected

Guard text blocks only: bypassed by wrappers and shell writes. Committed phase.toml read live on every call: an agent edit or a branch change silently weakens the rules. HMAC-signed state: the key sits on the same machine under the same OS user, so an agent can read it; it adds complexity without real protection. Failing the guard closed on corrupt state: violates DEC-009 and could trap the owner's sessions.
