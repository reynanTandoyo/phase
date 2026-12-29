<!-- dossier-format: 1 -->
# DIG-038 · M62: guard sees through tkr and rtk, shorter reads, complete retries, 2.4.1

- kind: digest
- status: approved
- created: 2026-12-29T16:55:11+01:00
- author: reyna
- via: reyna - claude
- milestone: T-476
- tasks: T-476, T-477, T-478, T-483, T-484
- approved: 2026-12-29T16:55:11+01:00 by reyna
- valid-from: 2026-12-29T16:55:11+01:00
- history: 2026-12-29T16:55:11+01:00 reyna via reyna - claude: created
- history: 2026-12-29T16:55:11+01:00 reyna via reyna - claude: approved

## Summary

Released as 2.4.1 on 2026-12-29.
- phase guard skips tkr and rtk like other wrappers. Neither program is installed on this PC; the change is a precaution. Tried with the finished program in a project in CODE: 2.4.0 allows tkr cargo test, 2.4.1 blocks it.
- cycle_check_ids_among also takes blocked tasks that were created in the cycle, so a task done by hand is retried after a failed check. No gate changed, because a failed retry fails the run.
- phase help worker has a section Reading Files.
- TEST was green on its first run (331 units, 17 min with a cold build and Zephium building beside it).
- M61 (measure tests that start during the build) is still open and needs 2.4.0 or newer in the measured project.
