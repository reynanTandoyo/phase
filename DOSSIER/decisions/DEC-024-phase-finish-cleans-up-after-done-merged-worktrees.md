<!-- dossier-format: 1 -->
# DEC-024 · phase finish cleans up after DONE: merged worktrees and branches, then clean_cmd; status warns on build cache size

- kind: decision
- status: superseded
- created: 2026-12-15T08:59:58+01:00
- author: reyna
- via: reyna - claude opus 5.5
- topic: cli
- approved: 2026-12-15T09:01:08+01:00 by reyna
- valid-from: 2026-12-15T09:01:08+01:00
- valid-until: 2026-12-26T19:29:44+01:00
- superseded-by: DEC-077
- history: 2026-12-15T08:59:58+01:00 reyna via reyna - claude opus 5.5: created
- history: 2026-12-15T08:59:58+01:00 reyna via reyna - claude opus 5.5: proposed
- history: 2026-12-15T09:01:08+01:00 reyna via reyna - claude opus 5.5: accepted
- history: 2026-12-26T19:29:44+01:00 reyna via reyna - claude opus 5.6: superseded — by DEC-077

## Decision

phase finish runs in DONE only: it removes linked worktrees whose branch is merged into target_branch, through orca worktree rm when Orca manages the worktree and git worktree remove plus git branch -d otherwise; never forced, unmerged or dirty worktrees are kept and listed; --dry-run lists only. It then runs the effective clean_cmd. clean_cmd is an optional phase.toml key with preset defaults (rust: cargo clean --profile dev, keeping the release build; flutter: flutter clean); phase run clean runs it only in DONE or OFF so the LIVE_TEST binary is never deleted. phase status sums the preset build-cache folders (rust target/, flutter build/ and .dart_tool/) of the repository and its linked worktrees and warns above max_build_cache_gb (default 20, 0 turns it off) with next phase finish. Agents may run phase finish and phase run clean.

## Reason

Every cycle leaves one worktree per dispatched worker; Rust gives each its own target folder (about 0.2 GB after cargo check, several GB with tests), so 35 workers in cycle 1 meant tens of GB. Cleanup was manual every cycle. phase already refuses DONE while a worktree branch is unmerged and records every dispatch, so it knows when removal is safe.

## Rejected

A built-in per-language folder deleter: destructive guesses to maintain; each stack has its own clean command. A shared CARGO_TARGET_DIR: Cargo's build lock would serialize parallel workers. Cleaning the global ~/.cargo cache: shared by every project. Blocking work on cache size: wrong trade; warn instead.
