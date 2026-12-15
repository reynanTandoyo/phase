<!-- dossier-format: 1 -->
# FND-010 · Custom-launcher worktree not recorded unless its folder is named exactly after the task

- kind: finding
- status: approved
- created: 2026-12-15T21:54:23+01:00
- author: reyna
- via: reyna - claude opus 5.5
- approved: 2026-12-15T21:54:23+01:00 by reyna
- valid-from: 2026-12-15T21:54:23+01:00
- task: T-066
- software: phase
- topic: cli
- code: src/cmd/dispatch.rs
- history: 2026-12-15T21:54:23+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T21:54:23+01:00 reyna via reyna - claude opus 5.5: approved

## Observation

A custom launcher that creates ../wt-{id_lower} on branch feat/{id_lower} left the DispatchRecord without worktree_path and branch, because the fallback only matched a folder named exactly {id_lower}; phase finish would never remove that worktree.

## Evidence

M12 LIVE_TEST scratch repo, phase dispatch T-001 --json record had no worktree_path
