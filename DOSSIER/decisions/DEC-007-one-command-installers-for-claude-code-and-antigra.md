<!-- dossier-format: 1 -->
# DEC-007 · One-command installers for Claude Code and Antigravity hooks, skills, and AGENTS.md

- kind: decision
- status: approved
- created: 2026-12-15T00:05:20+01:00
- author: reyna
- via: reyna - gemini 4 neon high
- approved: 2026-12-15T00:05:20+01:00 by reyna
- valid-from: 2026-12-15T00:05:20+01:00
- standing: yes
- tags: hooks,skills,claude,antigravity,onboarding
- topic: hooks
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: created
- history: 2026-12-15T00:05:20+01:00 reyna via reyna - gemini 4 neon high: approved

## Decision

Provide phase hooks install|uninstall, phase skill install|uninstall, and phase agents install|check targeting both Claude Code (.claude/settings.json, .claude/skills/phase/SKILL.md) and Antigravity (.agents/hooks.json, .agents/skills/phase/SKILL.md) plus a managed phase block in AGENTS.md, merging safely with existing todo and dossier entries without disturbing unrelated hooks.

## Reason

Makes onboarding any repository take one command across all AI harnesses the owner uses.

## Rejected

Manual JSON editing of hook configs per repo (error-prone and easy to clobber todo/dossier hooks).
