<!-- dossier-format: 1 -->
# FND-081 · GitHub #90 has three causes in phase. (1) phase finish removes target/phase-land

- kind: finding
- status: approved
- created: 2027-01-02T16:37:44+01:00
- author: reyna
- via: reyna - claude
- approved: 2027-01-02T16:37:44+01:00 by reyna
- valid-from: 2027-01-02T16:37:44+01:00
- task: T-503
- topic: concurrency
- history: 2027-01-02T16:37:44+01:00 reyna via reyna - claude: created
- history: 2027-01-02T16:37:44+01:00 reyna via reyna - claude: approved

## Observation

GitHub #90 has three causes in phase. (1) phase finish removes target/phase-land-check without looking at max_build_cache_gb. (2) shared_rust_target_dir in src/cmd/land.rs returns None when the worktree has a target folder, for example after cargo clippy, so that task runs a full check of its own beside the shared line and can land first. (3) A task that passed but waits for a clean main checkout is not part of the next group check; when it lands, the result of the whole group is void and each task repeats the check alone under the land lock.

## Evidence

Code of 2.5.0 and the landing record of the reported cycle (phase history --json): the void reason of T-1584 names a file of T-1604, which landed after the group check had begun; 16 of the first 17 checked landings were repeated.
