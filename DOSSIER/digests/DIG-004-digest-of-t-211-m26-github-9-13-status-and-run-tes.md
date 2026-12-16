<!-- dossier-format: 1 -->
# DIG-004 · Digest of T-211: [M26] GitHub #9-#13: status and run test say what they mean, live-check keeps the app running

- kind: digest
- status: approved
- created: 2026-12-17T00:15:31+01:00
- author: reyna
- via: reyna - claude
- milestone: T-211
- tasks: T-211, T-212, T-213, T-214, T-215
- approved: 2026-12-17T00:23:27+01:00 by reyna
- valid-from: 2026-12-17T00:23:27+01:00
- history: 2026-12-17T00:15:31+01:00 reyna via reyna - claude: created
- history: 2026-12-17T00:23:27+01:00 reyna via reyna - claude: approved

## Summary

M26 (GitHub #9-#13, done 2026-12-17) made status and run test say what they mean and let live-check leave the app running.
Found: task-id ranges (--before) are unsafe for cycle scoping because cycle task numbers interleave with earlier ones; only an explicit --only list is exact (FND-028).
Found on the live test: the run test count of tasks without a check also counted verified tasks (FND-029, label fixed); a live-check survivor inherited phase's own output handles and wrote into phase's pipe, so a piped caller waited for the app and the app could break on a closed pipe (FND-030, fixed in M27); the status --deferred cycle list showed the whole scope (FND-031, fixed in M27).
