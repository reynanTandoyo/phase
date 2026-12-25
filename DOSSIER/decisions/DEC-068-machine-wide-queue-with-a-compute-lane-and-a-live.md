<!-- dossier-format: 1 -->
# DEC-068 · Machine-wide queue with a compute lane and a live lane; compute runs at below-normal priority

- kind: decision
- status: superseded
- created: 2026-12-24T17:40:08+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-24T17:40:08+01:00 by reyna
- valid-from: 2026-12-24T17:40:08+01:00
- task: T-262
- standing: yes
- topic: concurrency
- revisit-if: live checks fail or time out while another project builds, or disk load turns out to be the bottleneck
- code: src/queue.rs
- valid-until: 2026-12-25T08:40:47+01:00
- superseded-by: DEC-069
- history: 2026-12-24T17:40:08+01:00 reyna via reyna - claude: created
- history: 2026-12-24T17:40:08+01:00 reyna via reyna - claude: approved
- history: 2026-12-25T08:40:47+01:00 reyna via reyna - claude: superseded — by DEC-069

## Decision

phase coordinates heavy commands of all repositories on one PC through a machine-wide queue in the user's local app data, with two lanes. Compute lane: run test, run build, baseline and test-changed, one at a time on the whole PC. Live lane: run live-check, one at a time on the whole PC, only while live_check_cmd runs; it may run beside one compute job. CODE, hands-on testing in LIVE_TEST and all other commands never wait. Each lane is first come first served, and waiting is automatic. Compute work runs at below-normal Windows priority, so a live check and the owner's own apps go first. Lanes are held by OS file locks: no background service and no phase.toml setting. The queue extends DEC-003 and changes nothing about the state in the git common directory.

## Reason

Tests and builds of two projects at once overload the CPU. A live check mostly waits (starts an app, sleeps, reads a log), so queueing it behind a long test wastes time; two live checks still compete for windows, ports and the installed app. Lower priority keeps a busy CPU from making a live check time out. The owner agreed on 2026-12-24.

## Rejected

One lane for everything: a live check would wait for a long test although it needs little CPU. Holding the lane for the whole LIVE_TEST phase: hands-on testing can take an hour and would block every project. A background service: one more thing to install and to fail. Limiting the CPU cores per run: slower when only one project works.
