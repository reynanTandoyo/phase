<!-- dossier-format: 1 -->
# DEC-077 · phase finish removes merged worktrees every time, but cleans the build cache only above max_build_cache_gb

- kind: decision
- status: approved
- created: 2026-12-26T19:29:44+01:00
- author: reyna
- via: reyna - claude opus 5.6
- approved: 2026-12-26T19:29:44+01:00 by reyna
- valid-from: 2026-12-26T19:29:44+01:00
- topic: cli
- supersedes: DEC-024
- code: src/cmd/finish.rs, src/config.rs, src/cmd/status.rs
- history: 2026-12-26T19:29:44+01:00 reyna via reyna - claude opus 5.6: created
- history: 2026-12-26T19:29:44+01:00 reyna via reyna - claude opus 5.6: approved

## Decision

phase finish runs in DONE only: it removes linked worktrees whose branch is merged into target_branch, through orca worktree rm when Orca manages the worktree and git worktree remove plus git branch -d otherwise; never forced, unmerged or dirty worktrees are kept and listed; --dry-run lists only. After the removals it measures the build cache as phase status does and runs the effective clean_cmd only when the size is above max_build_cache_gb; below the limit it keeps the cache and says so with the size and the limit. phase run clean still cleans whenever it is called, only in DONE or OFF. clean_cmd stays an optional phase.toml key with preset defaults (rust: cargo clean --profile dev, keeping the release build; flutter: flutter clean). phase status still sums the preset build-cache folders of the repository and its linked worktrees and warns above max_build_cache_gb (default 20, 0 turns the warning off) with next phase finish. Agents may run phase finish and phase run clean. The order CODE, TEST, BUILD, LIVE_TEST does not change.

## Reason

The clean after every cycle makes the next TEST compile the test cache from zero: 1.5 to 2 minutes per cycle in a measured Rust and web project. The reason for DEC-024 was the target folders of the worker worktrees, and those are removed with the worktrees. Cargo rebuilds what changed, so a kept cache does not change results.

## Rejected

Keep cleaning after every cycle: costs a full compile each time. Never clean: the cache grows without a limit. Running BUILD beside TEST to save time: the owner wants the steps to stay one after the other.
