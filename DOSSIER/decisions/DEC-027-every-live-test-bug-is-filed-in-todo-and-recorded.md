<!-- dossier-format: 1 -->
# DEC-027 · Every LIVE_TEST bug is filed in todo and recorded as a linked dossier finding; the DONE gate checks it

- kind: decision
- status: approved
- created: 2026-12-15T21:53:45+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T21:53:45+01:00 by reyna
- valid-from: 2026-12-15T21:53:45+01:00
- standing: yes
- software: phase
- topic: state-machine
- code: src/gates.rs, src/next.rs, src/assets
- history: 2026-12-15T21:53:45+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T21:53:45+01:00 reyna via reyna - claude opus 5.5: approved

## Decision

Every bug found in LIVE_TEST goes into both todo and the dossier: a todo task plus a dossier finding linked to it with --task. The LIVE_TEST -> DONE gate refuses while any work task filed since LIVE_TEST started has no linked finding (any status, drafts included). Playbooks and LIVE_TEST next steps name both commands.

## Reason

The owner wants found bugs recorded in both places, and enforced rather than left to the agent's judgment (2026-12-15).

## Rejected

Findings only for bugs that reveal tool or environment behaviour (owner chose every bug); a phase bug wrapper command (would duplicate todo add's required fields).
