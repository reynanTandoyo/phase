<!-- dossier-format: 1 -->
# FND-047 · After phase dispatch --again, locate_worktree recorded the first worker's worktr

- kind: finding
- status: approved
- created: 2026-12-18T08:52:00+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T08:52:00+01:00 by reyna
- valid-from: 2026-12-18T08:52:00+01:00
- task: T-245
- topic: architecture
- history: 2026-12-18T08:52:00+01:00 reyna via reyna - claude: created
- history: 2026-12-18T08:52:00+01:00 reyna via reyna - claude: approved

## Observation

After phase dispatch --again, locate_worktree recorded the first worker's worktree (folder/branch equal to the task id) instead of Orca's <task>-2, so phase land landed the stale first branch at the target tip and todo refused OUT_OF_SCOPE with the last landed tasks' files (GitHub #21).

## Evidence

Code review of src/cmd/dispatch.rs locate_worktree (matches only id_lower) and src/cmd/land.rs find_worktree (uses the recorded path first) against the GitHub #21 report; T-241's test used a correct record and so passed.
