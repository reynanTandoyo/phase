<!-- dossier-format: 1 -->
# DEC-063 · Quick checks before TEST run in the owner-configured land check, which gets the changed files; phase land --check runs it early

- kind: decision
- status: approved
- created: 2026-12-18T21:11:58+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T21:11:58+01:00 by reyna
- valid-from: 2026-12-18T21:11:58+01:00
- task: T-252
- topic: testing,config
- revisit-if: workers need to run the quick checks repeatedly in a loop faster than phase land --check allows
- code: src/cmd/land.rs
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: created
- history: 2026-12-18T21:11:58+01:00 reyna via reyna - claude: approved

## Decision

land_check_cmd runs with PHASE_TASK and PHASE_CHANGED_FILES (and _PATH, _TRUNCATED) for the branch's changes against the target. phase land <id> --check runs the same check in the worktree without rebasing, landing or recording anything. Unit tests stay blocked for agents in CODE.

## Reason

GitHub #25: mistakes found in TEST cost a 30 to 45 minute run. The land check runs inside phase, configured by the owner, so it can run fmt, clippy and the changed crates' unit tests without opening the guard to agents. PHASE_TASK and PHASE_CHANGED_FILES let it stay scoped to what the task changed.

## Rejected

Placeholder allow-lists in the guard such as cargo test -p {crate} (opens test runs to agents in CODE and is hard to match safely); keeping cargo check as the only land-time check.
