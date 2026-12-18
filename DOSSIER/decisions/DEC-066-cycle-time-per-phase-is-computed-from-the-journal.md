<!-- dossier-format: 1 -->
# DEC-066 · Cycle time per phase is computed from the journal and shown in status, at DONE, in finish and in phase log --cycles

- kind: decision
- status: approved
- created: 2026-12-18T22:09:01+01:00
- author: reyna
- via: reyna - claude
- approved: 2026-12-18T22:09:01+01:00 by reyna
- valid-from: 2026-12-18T22:09:01+01:00
- task: T-258
- topic: state-machine,cli
- revisit-if: the journal is pruned or rotated so that old start entries are lost, or the owner wants time per task instead of per phase
- code: src/timing.rs, src/cmd/status.rs, src/cmd/lifecycle.rs, src/cmd/finish.rs
- history: 2026-12-18T22:09:01+01:00 reyna via reyna - claude: created
- history: 2026-12-18T22:09:01+01:00 reyna via reyna - claude: approved

## Decision

A start opens a cycle in CODE; advance, back and set move it to details.to and add the elapsed time to the phase left, so returning to a phase adds to its total; reaching DONE or OFF ends the cycle; a new start ends an open cycle; an open cycle counts until now. phase status shows the running cycle's Time line, reaching DONE and phase finish print the Cycle time, and phase log --cycles lists cycles with phase times, total and test/build/live run counts (human and --json).

## Reason

The owner wants to see how long CODE, TEST, BUILD and LIVE_TEST take. Every start and transition is already journaled with its time and from/to phase, so the durations follow without new state and include all past cycles.

## Rejected

New timing fields in CycleState (duplicates the journal and leaves past cycles out); counting the time between DONE and phase finish (that is waiting, not cycle work).
