<!-- dossier-format: 1 -->
# DEC-047 · Releases publish only the Windows exe (phase-vX-x86_64-pc-windows-msvc.exe with

- kind: decision
- status: approved
- created: 2026-12-16T23:35:40+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-16T23:35:40+01:00 by reyna
- valid-from: 2026-12-16T23:35:40+01:00
- tags: release,windows
- topic: architecture
- history: 2026-12-16T23:35:40+01:00 reyna via reyna - claude: created
- history: 2026-12-16T23:35:40+01:00 reyna via reyna - claude: approved

## Decision

Releases publish only the Windows exe (phase-vX-x86_64-pc-windows-msvc.exe with its .sha256); no Linux musl binary and no WSL build step.

## Reason

phase targets Windows only for now and the owner uses only Windows (owner, 2026-12-16).
