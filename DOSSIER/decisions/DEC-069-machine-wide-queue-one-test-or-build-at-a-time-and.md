<!-- dossier-format: 1 -->
# DEC-069 · Machine-wide queue: one test or build at a time, and one project at a time in LIVE_TEST

- kind: decision
- status: superseded
- created: 2026-12-25T08:40:47+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-25T08:40:47+01:00 by reyna
- valid-from: 2026-12-25T08:40:47+01:00
- task: T-269
- standing: yes
- tags: queue,live-test,monitor,screen
- topic: concurrency
- supersedes: DEC-068
- revisit-if: a project often keeps the screen for hours while others wait, or most projects no longer need the monitor in LIVE_TEST
- code: src/queue.rs
- valid-until: 2026-12-25T17:05:45+01:00
- superseded-by: DEC-073
- history: 2026-12-25T08:40:47+01:00 reyna via reyna - claude: created
- history: 2026-12-25T08:40:47+01:00 reyna via reyna - claude: approved
- history: 2026-12-25T17:05:45+01:00 reyna via reyna - claude: superseded — by DEC-073

## Decision

phase coordinates heavy commands of all repositories on one PC through a machine-wide queue in the user's local app data, with two lanes. Compute lane: run test, run build, baseline and test-changed, one at a time on the whole PC, at below-normal Windows priority. Live lane: the whole LIVE_TEST phase, one project at a time on the whole PC. A project takes the screen when phase advance enters LIVE_TEST and keeps it through run live-check and the hands-on testing, until it is in DONE, back in CODE or OFF. The next project waits in BUILD and advances by itself. The Live lane may run beside one compute job; CODE never waits. Each lane is first come first served, but the project that has the screen never waits behind others for its own live check. There is no time limit: phase queue names the project that has the screen, and the owner can free it with an owner-only command. Running commands hold their lane by OS file lock; the screen is a small record that counts only while that project's own phase state says LIVE_TEST. No background service and no phase.toml setting. The queue extends DEC-003.

## Reason

Hands-on testing in LIVE_TEST needs the monitor, mouse and keyboard, and the PC has one of each, so two projects in LIVE_TEST would disturb each other. A record checked against the project's own phase state cannot go stale after a crash, finish, back or off. Everything else of DEC-068 stays. The owner agreed on 2026-12-25.

## Rejected

Holding the lane only while live_check_cmd runs (DEC-068): two projects could still test by hand at the same time. Freeing the screen after a time limit: it could interrupt a real test. A setting per project that says it needs no screen: one more thing to set up, and such live tests are short.
