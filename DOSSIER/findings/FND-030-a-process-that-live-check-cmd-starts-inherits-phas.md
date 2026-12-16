<!-- dossier-format: 1 -->
# FND-030 · A process that live_check_cmd starts inherits phase's own stdout/stderr handles

- kind: finding
- status: approved
- created: 2026-12-17T00:00:18+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-17T00:00:18+01:00 by reyna
- valid-from: 2026-12-17T00:00:18+01:00
- task: T-218
- tags: live-check,windows,runner
- topic: concurrency
- code: src/runner.rs
- history: 2026-12-17T00:00:18+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:00:18+01:00 reyna via reyna - claude: approved

## Observation

A process that live_check_cmd starts inherits phase's own stdout/stderr handles on Windows (Rust spawns with bInheritHandles and the standard handles phase received are inheritable), so a caller that reads phase through a pipe waits until that process exits; it also writes into phase's capture pipe, which breaks when phase exits

## Evidence

scratch repo, live_check_cmd starting ping -n 120: output to a real file returned after 2 s with ping alive; through a bash pipe or PowerShell redirection phase returned after 120 s when ping ended
