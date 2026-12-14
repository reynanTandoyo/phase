<!-- dossier-format: 1 -->
# DEC-001 · Standalone delivery-gate CLI separate from todo and dossier

- kind: decision
- status: superseded
- created: 2026-12-15T00:05:08+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:08+01:00 by reyna
- valid-from: 2026-12-15T00:05:08+01:00
- standing: yes
- tags: architecture,scope,rust,separation
- topic: architecture
- valid-until: 2026-12-15T00:39:12+01:00
- superseded-by: DEC-012
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:08+01:00 reyna via reyna - gemini 4 neon high: approved
- history: 2026-12-15T00:39:12+01:00 reyna via reyna - claude opus 5.5: superseded — by DEC-012

## Decision

phase is a standalone Rust CLI that enforces deterministic software-delivery workflow phases across any software repository. It stays strictly decoupled from todo and dossier internals: todo remains a domain-agnostic task manager, dossier remains domain-agnostic project memory, and phase integrates with them only through optional user-configured shell commands in phase.toml.

## Reason

Owner wants todo to stay domain-agnostic (useful outside software development) while reusing the same deterministic 6-step delivery workflow across MusicDownloader and other software projects.

## Rejected

Embedding software build/test phase gates inside todo, or burying them only inside MusicDownloader's Python devtools.
