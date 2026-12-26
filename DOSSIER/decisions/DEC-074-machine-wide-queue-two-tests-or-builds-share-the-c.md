<!-- dossier-format: 1 -->
# DEC-074 · Machine-wide queue: two tests or builds share the CPU when the PC has room, one project at a time in LIVE_TEST

- kind: decision
- status: superseded
- created: 2026-12-25T17:22:50+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-25T17:22:50+01:00 by reyna
- valid-from: 2026-12-25T17:22:50+01:00
- task: T-301
- standing: yes
- tags: queue,live-test,monitor,screen,cpu
- topic: concurrency
- supersedes: DEC-073
- revisit-if: shared test runs fail more often than unshared ones in phase history, the PC gets more memory or cores, or runs still wait long while the PC is idle
- code: src/queue.rs
- valid-until: 2026-12-27T00:50:45+01:00
- superseded-by: DEC-083
- history: 2026-12-25T17:22:50+01:00 reyna via reyna - claude: created
- history: 2026-12-25T17:22:50+01:00 reyna via reyna - claude: approved
- history: 2026-12-27T00:50:45+01:00 reyna via reyna - claude: superseded — by DEC-083

## Decision

phase coordinates heavy commands of all repositories on one PC through a machine-wide queue in the user's local app data, with two lanes. Compute lane: run test, run build, baseline and test-changed, at most two at a time on the whole PC, at the same below-normal Windows priority, so Windows shares the cores and no core is reserved. A second run starts beside a running one only when it is first in line, belongs to another repository, neither run asked to be alone, the average CPU use of the last 15 seconds is at most 50 percent, and the free memory covers the usual peak of the waiting run, what the running one still needs up to its usual peak (its peak minus the free memory that is gone since it started), and 2 GB (4 GB count for a run without a known peak). Anything unknown means wait. Nobody overtakes. phase run test --alone and phase baseline run without a neighbour. A shared run is recorded on both sides, a shared failure names its neighbour and stays a failure. Live lane, unchanged: the whole LIVE_TEST phase, one project at a time on the whole PC. A project takes the screen when phase advance enters LIVE_TEST and keeps it through run live-check and the hands-on testing, until it is in DONE, back in CODE or OFF; the next project waits in BUILD and advances by itself, and the project that has the screen never waits behind others for its own live check. There is no time limit; the owner can free the screen with an owner-only command. The Live lane may run beside compute runs; CODE never waits. Running commands hold their place by OS file lock; the screen is a small record that counts only while that project's own phase state says LIVE_TEST. No background service and no phase.toml setting. The queue extends DEC-003.

## Reason

On 2026-12-25 projects waited about 165 minutes for the compute lane, while a Zephium build that held it used 1 of 16 logical processors with 14 GB of memory free, because its main crate compiles as one unit. The owner asked for sharing the CPU cores and started M43 on 2026-12-25. The memory the running project already uses is no longer counted twice; with about 14 GB free, two larger builds would hardly ever have shared the PC. The owner agreed on 2026-12-25.

## Rejected

A fixed split such as 8 and 8 cores: a run on one core would leave its other seven idle. A lower priority for the second run: it could starve and its tests time out. Three or more at once: too little memory when all become heavy. Repeating a shared failure by itself: it hides real failures and costs time. The whole usual peak of both runs as free memory (DEC-073): it counts the memory of the running one twice.
