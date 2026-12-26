<!-- dossier-format: 1 -->
# DEC-083 · phase coordinates heavy commands of all repositories on one PC through a machine

- kind: decision
- status: approved
- created: 2026-12-27T00:50:45+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-27T00:50:45+01:00 by reyna
- valid-from: 2026-12-27T00:50:45+01:00
- task: T-358
- topic: concurrency
- supersedes: DEC-074
- code: src/queue.rs
- history: 2026-12-27T00:50:45+01:00 reyna via reyna - claude: created
- history: 2026-12-27T00:50:45+01:00 reyna via reyna - claude: approved

## Decision

phase coordinates heavy commands of all repositories on one PC through a machine-wide queue in the user's local app data, with two lanes. Compute lane: run test, run build, run probe, baseline and test-changed, up to four at a time on the whole PC, all at the same below-normal Windows priority. A further run starts beside the running ones only when it is first in line, belongs to another repository than all of them, neither it nor any of them asked to be alone, each of them has run for at least 15 seconds, the average CPU use of the last 15 seconds is at most 50 percent, and the free memory covers the usual peak of the waiting run, what all running ones together still need up to their usual peaks (the sum of the peaks minus the free memory that is gone since the earliest of them started), and 2 GB (4 GB count for a run without a known peak). Anything unknown means wait. Nobody overtakes. phase run test --alone and phase baseline run without any neighbour. A shared run is recorded on all sides, a shared failure names its neighbours and stays a failure. A run in seat 3 or 4 keeps its place in line until it ends, so an older phase that knows two seats never starts beside it. Live lane, unchanged from DEC-074: the whole LIVE_TEST phase, one project at a time on the whole PC, from phase advance into LIVE_TEST until DONE, CODE or OFF; no time limit; the owner can free the screen with an owner-only command. The Live lane may run beside compute runs; CODE never waits. No background service and no phase.toml setting. The queue extends DEC-003.

## Reason

GitHub #48: with two fixed seats projects waited up to 8 minutes while the PC used 33 to 38 percent of the CPU and had 9 GB of memory free. The owner approved it on 2026-12-27.

## Rejected

A fixed limit of two (DEC-074): it held projects up although there was room. No upper limit: a wrong estimate could fill the PC. Adding up the need of each run on its own: memory taken by a later run would be counted for an earlier one too.
