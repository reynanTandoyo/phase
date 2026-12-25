<!-- dossier-format: 1 -->
# DIG-017 · Digest of T-269: [M38] Only one project at a time is in LIVE_TEST

- kind: digest
- status: approved
- created: 2026-12-25T09:14:08+01:00
- author: reyna
- via: reyna - claude
- milestone: T-269
- tasks: T-269, T-270, T-271, T-272, T-273
- approved: 2026-12-25T09:14:08+01:00 by reyna
- valid-from: 2026-12-25T09:14:08+01:00
- history: 2026-12-25T09:14:08+01:00 reyna via reyna - claude: created
- history: 2026-12-25T09:14:08+01:00 reyna via reyna - claude: approved

## Summary

phase 1.1.0: only one project on the PC is in LIVE_TEST at a time, because hands-on testing needs the one monitor, mouse and keyboard (DEC-069, replaces DEC-068). The rest of the queue is unchanged: one test or build at a time, beside at most one live test; CODE never waits.

A project takes the screen when phase advance enters LIVE_TEST and keeps it until DONE, back or off. The next project stays in BUILD and advances by itself, first come first served. phase advance has --no-wait (exit 3), and the wait does not count as BUILD time.

The screen is a small record, live.hold.json in the queue folder, that counts only while the project's own phase state says LIVE_TEST in the same cycle. So nothing has to release it, also not after a crash. The project that has the screen skips the line for its own live check; otherwise it would wait for a project that waits for it.

There is no time limit. phase queue shows who has the screen and since when; the owner can free it with phase queue free-screen.

Checked live with three throwaway projects and the release binary: waiting, order, a killed waiter, a live check beside waiters, phase back, and the refusal of free-screen without a terminal. Freeing the screen from a real terminal is covered only by the automatic tests of its parts.

Limit: a hands-on test that runs phase itself in throwaway projects waits for the screen like any other project.
