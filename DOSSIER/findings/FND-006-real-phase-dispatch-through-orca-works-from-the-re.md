<!-- dossier-format: 1 -->
# FND-006 · Real phase dispatch through Orca works from the repository's own Orca workspace

- kind: finding
- status: approved
- created: 2026-12-15T06:34:22+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T06:34:22+01:00 by reyna
- valid-from: 2026-12-15T06:34:22+01:00
- task: T-047
- software: orca,phase,claude
- topic: hooks
- history: 2026-12-15T06:34:22+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T06:34:22+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

The default launch template (worker-start --worktree new-child, no --repo) puts the worker in a child worktree of the caller's Orca workspace. Run from the repository's own workspace it lands in the right repository and the worker runs with the requested model and effort; worker_done goes to the terminal that ran phase dispatch, so the orchestrator should run phase dispatch from its own session in that workspace. Run from a session whose Orca workspace is another repository, new-child would nest under that other repository.

## Evidence

phase-live registered in Orca; phase dispatch T-001 from an Orca terminal in that workspace launched claude-fable-5-2 high (ctx_7c6c73592e67) in workspaces/phase-live/t-001; T-003 launched gemini-4-neon medium (ctx_014a435ef6e6); both wrote a dispatch record, claimed the task as phase-T-<id>-<runner> and finished it. The Fable workers' probes: cargo test denied, cargo check allowed, phase off denied, Edit of phase.toml denied, from the Claude Code PowerShell tool.
