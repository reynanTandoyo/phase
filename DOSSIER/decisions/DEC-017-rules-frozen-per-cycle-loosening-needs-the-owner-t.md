<!-- dossier-format: 1 -->
# DEC-017 · Rules frozen per cycle, loosening needs the owner, tamper-evident state, hooks required for every gate

- kind: decision
- status: approved
- created: 2026-12-15T00:37:36+01:00
- author: reyna
- via: reyna - claude opus 5.5
- tags: config,tamper,integrity,hooks,guard,fail-closed
- topic: config
- approved: 2026-12-15T00:39:12+01:00 by reyna
- valid-from: 2026-12-15T00:39:12+01:00
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T00:37:36+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: accepted

## Decision

Replaces the DEC-014 draft. Config: phase start copies phase.toml to <git-common-dir>/phase/config.accepted.toml; every command and the guard use only this copy, so editing, deleting or branch-switching phase.toml has no effect during the cycle, and the guard denies edit-tool changes to phase.toml while a cycle is active. Between cycles, a changed phase.toml is accepted automatically at the next phase start only if every change is stricter or neutral: blocked patterns or presets added, clean_ignore or live_edit_allowlist entries removed, a check turned on, target_branch or launch template changed. A loosening change (test_cmd, build_cmd or live_check_cmd changed; blocked patterns or presets removed; ignore or allowlist entries added; a check turned off; [agents] entries changed) refuses phase start until the owner runs phase config accept in a terminal. The first config in a repository is accepted at the first phase start and journaled. State: the guard denies edit-tool changes to <git-common-dir>/phase/ and shell commands that name it. Every journal entry stores the hash of the previous entry and of the resulting state, and state.json stores the head hash. If state or journal are corrupt or do not match, the guard still fails open (DEC-009) but every gate refuses until the owner runs phase repair: the guard fails open, the gates fail closed. Hooks: every gate refuses unless the phase guard hook is installed in .claude/settings.json and, when [agents] uses antigravity, in .agents/hooks.json. The guard denies an Edit or Write to those files that would remove the phase guard entry; other edits to them stay allowed. Known limits: an agent running as the same OS user can still forge state with a recomputed hash chain or obfuscate a command past the text checks; the gates and the journal bound what that achieves.

## Reason

Agents run phase, so they must not be able to weaken phase.toml, edit the state file or remove the guard hook, while harmless changes need no owner. Text checks in the guard are bypassable (DEC-009), so each protection also has a check in the gates that does not depend on command text.

## Rejected

Owner acceptance of every config change: needs the owner for harmless changes. Reading phase.toml live on every call: an agent edit or branch switch silently weakens the rules. Blocking all edits to the harness settings files: breaks unrelated permission and hook changes. Signed state: the key would be readable by the same OS user.
