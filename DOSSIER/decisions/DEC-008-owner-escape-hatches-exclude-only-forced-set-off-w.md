<!-- dossier-format: 1 -->
# DEC-008 · Owner escape hatches (exclude, only, forced set, off) with append-only audit journal

- kind: decision
- status: approved
- created: 2026-12-15T00:05:20+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:20+01:00 by reyna
- valid-from: 2026-12-15T00:05:20+01:00
- standing: yes
- tags: state-machine,override,safety,journal
- topic: state-machine
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: approved

## Decision

Agents cannot silently bypass a failed gate, but the owner always retains explicit escape hatches: phase start --exclude <ID> or --only <ID> to narrow cycle scope, phase set <phase> --force --reason <why> for manual overrides, phase off to pause enforcement, and an append-only audit journal recording every transition, stamp, bounce-back, and override.

## Reason

Guarantees strict enforcement for agents without ever trapping the owner when an exception is desired.

## Rejected

Un-overridable gates with no way to narrow scope or pause enforcement.
