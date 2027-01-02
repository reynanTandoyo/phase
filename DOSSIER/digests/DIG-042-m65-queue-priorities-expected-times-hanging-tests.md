<!-- dossier-format: 1 -->
# DIG-042 · M65: queue priorities, expected times, hanging tests, faster merges

- kind: digest
- status: approved
- created: 2027-01-02T19:57:30+01:00
- author: reyna
- via: reyna - claude
- milestone: T-503
- tasks: T-503, T-504, T-505, T-506, T-507, T-508, T-509, T-510, T-511, T-512, T-513, T-514, T-515, T-516, T-517, T-518, T-519, T-520, T-521
- approved: 2027-01-02T19:57:40+01:00 by reyna
- valid-from: 2027-01-02T19:57:40+01:00
- history: 2027-01-02T19:57:30+01:00 reyna via reyna - claude: created
- history: 2027-01-02T19:57:40+01:00 reyna via reyna - claude: approved

## Summary

Released as 2.6.0 on 2027-01-02. Live check: 13 of 13 passed, with two new scripts (queue_order.py, land_cache.py).

- The line of the PC is sorted by --priority 0 (first) to 5 (last, the default), then by arrival (DEC-103). Agents use it only when necessary. While an older phase waits in line, only the arrival counts for everybody.
- phase remembers the last five times of each test. phase queue and the waiting run say about when a run starts and ends, and say nothing when it is not known (DEC-104).
- A test that runs at least 2 minutes and more than 3 times as long as usual is named in a warning. phase never stops it.
- phase finish keeps the land check cache while the build cache is within max_build_cache_gb (#90).
- All built-in Rust land checks share one cache and one line, also from a worktree with its own target folder.
- A task that passed but has not landed yet is part of the next shared check. When a shared check becomes void, its tasks are checked again together, at most twice.

What to know: the estimate counts only the selected tests; test stages and task checks come on top. With the tracer off, a hanging Rust test is not named. Building the cache in the background at phase start was left out, because the cache now normally survives.
