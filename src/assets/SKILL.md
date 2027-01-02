---
name: phase
description: Run the phase delivery cycle (CODE -> TEST -> BUILD -> LIVE_TEST -> DONE) that gates agent work in this repository. Use when starting or advancing a cycle, dispatching task workers, running test, build or live checks, or acting on a phase refusal or a blocked tool call.
---

# phase

`phase` enforces a five-state delivery cycle in this repository. Work moves
through the states in order, and a gate that is not met refuses the next step.
Run `phase status --json` first: its `next` field lists the exact commands to
run, and every refusal lists the fixes in `error.fixes`.

## When to use phase

- Starting a delivery cycle, or checking which state the repository is in.
- Dispatching task workers, or working as a worker inside a cycle.
- Running the test, build or live-check steps, or moving to the next state.
- Handling a refusal from `phase`, or a tool call blocked by the phase guard hook.
- Checking past cycles with `phase history` when the owner asks how long things take or what was done, or before planning a cycle whose tasks failed before.

## The five states

| State | What happens | Leave with |
| --- | --- | --- |
| CODE | Write production code and tests. No test runners or builds. | `phase advance` once dispatched tasks are merged |
| TEST | `phase run test` (runs `test_cmd`, then `todo verify --wave` for the task checks `test_cmd` did not cover). Fix failures and re-run. | `phase advance` when green |
| BUILD | `phase run build`. A build failure returns the cycle to CODE. | Start `phase advance` in the background when it passes (waits for the screen if another project is in LIVE_TEST) |
| LIVE_TEST | This project holds the screen until DONE, `phase back` or `phase off`. Run `phase run live-check` without editing source and finish without pauses. File each failure with `todo add`, then record it with `dossier found "<what was seen>" --task <new task id> --topic <topic> --evidence "<how it was seen>" --agent <name>`. The DONE gate refuses until every task filed during LIVE_TEST has a linked finding (DEC-027). | `phase advance` to reach DONE |
| DONE | The cycle is complete. | `phase start` opens the next cycle |

## Plain runs and probes

After fixes outside a cycle (DONE or OFF), use `phase run test`, `phase run build`
and `phase run live-check` instead of the commands themselves: they are recorded, give
no stamp and open no gate. When a test run in a cycle reports steps that passed only
when alone (DEC-101), file a task for each with the `todo add` commands in `next`.
`phase run probe --reason "<why>" -- <command>` runs one short measurement in CODE or
TEST with a time limit and no stamp (DEC-076). Use it only for a number that decides
the design. It refuses test runners and the configured commands; a `cargo build` that
names an example or a bench is allowed, such as
`cargo build --release --example probe`.

## The machine queue

Heavy commands and `LIVE_TEST` phases of all projects on this PC coordinate through
a machine-wide queue (DEC-083): up to four projects share the compute lane when CPU
and memory allow it, while `LIVE_TEST` stays one project at a time. Start compute runs
(`phase run`, `phase baseline`, `phase test-changed`) and `phase advance` from `BUILD`
in the background, because waiting for another project's live test can take hours and
outlast a tool call. A `Waiting for ...` line is normal: never kill or restart a
waiting run or `phase advance` (it loses its place), never run the test or build
command directly to skip the line, and do not start the app or test by hand before
`LIVE_TEST` has begun. After a failed shared `phase run test` that looks like a
timeout, repeat it with `phase run test --alone`; do not use `--alone` by default.
Finish `LIVE_TEST` without pauses; when a question to the user would keep the screen
for long, tell the user that other projects wait. `--priority <0-5>` sorts the waiting
runs of all projects: 0 goes first, 5 last; the same level goes by arrival. The default
is 5. Leave it out unless it is necessary: the user asked for it, or other projects or
agents cannot go on until this run is done. Never use it only to wait less. Use the
highest number that is enough. A running command is never stopped. `phase queue` shows
who has the screen, both lanes, expected start/end times, and any `slow:` or `it may
hang` warning; the orchestrator can free the screen with
`phase queue free-screen --reason "<why>"` when the project that has it is stuck.

## Worker commands

- `phase land <id>`: rebases the task branch onto the target, runs `land_check_cmd`, fast-forwards the target and runs `todo done` (DEC-037).
- `phase land <id> --already-landed <commit>`: records a landing the orchestrator made by hand. When `phase status` says a land waits for a clean main checkout, commit the main checkout.
- `phase leave <id>`: removes the task worktree and branch after the land, through Orca or git (DEC-037).

The playbooks below are the complete reference: the orchestrator loop first,
then the worker rules.
