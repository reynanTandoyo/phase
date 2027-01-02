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

# Phase Orchestrator Playbook

`phase` enforces the delivery cycle: `CODE -> TEST -> BUILD -> LIVE_TEST -> DONE`.
You operate every command of `phase` yourself. The commands that loosen a rule take a `--reason` and are listed under "Commands that loosen a rule" below.

## The Command Loop

1. Check state at any time with `phase status --json` (your single source of truth). Without `--json`, DONE and OFF print a short report; `phase status --full` prints all of it. `phase help <command>` explains a command.
2. Follow the `next` commands in every JSON envelope, and fix every item in `error.fixes` on refusal.
   - Heavy commands and `LIVE_TEST` phases of all projects on this PC coordinate through the machine-wide queue (DEC-083): up to four projects share the compute lane when CPU and memory allow it, while `LIVE_TEST` stays one project at a time. Start `phase run`, `phase baseline`, `phase test-changed`, and `phase advance` from `BUILD` in the background (waiting for another project's live test can take hours and outlast a tool call). A `Waiting for` line is normal; never kill or restart a waiting run or `phase advance` (it loses its place), never run the test or build command directly to skip the line, never set `PHASE_QUEUE_DIR` or `PHASE_QUEUE_TOKEN`. `--priority <0-5>` sorts the waiting runs of all projects: 0 goes first, 5 last; the same level goes by arrival. The default is 5. Leave it out unless it is necessary: the user asked for it, or other projects or agents cannot go on until this run is done. Never use it only to wait less. Use the highest number that is enough. A running command is never stopped. `phase queue` and `phase status` show about when a running command ends and when a waiting one starts and ends. When a run takes longer than expected, look at `phase queue`: a line `slow:` or `it may hang` names the test (a shared call is named `<first test> and N more`; with the tracer off in `phase.toml`, a Rust test call is not watched because it also builds). `phase` never stops it; look at that test first, and stop the run only when it really hangs.
3. Start a cycle with `phase start` (optional `--only <ID>` or `--exclude <ID>`; scope is frozen once started). Scope a cycle with `phase start --only <top milestone>`: a milestone ID covers every task below it at any depth, through nested sub-milestones.
4. In `CODE`:
   - Dispatch each ready in-scope task with `phase dispatch <id>`. Never dispatch a milestone; `phase dispatch` refuses one.
   - Early in `CODE`, when the target branch already fails its tests, run `phase baseline`. It tests the cycle's start commit in a temporary worktree and records the steps that fail there. Then run `phase baseline accept --reason "<why>"` when those failures are not caused by this cycle; until the proposed baseline is accepted, `phase run test` does not pass on those failures.
   - When a sub-milestone's tasks have all landed, close it with `todo done <id> --commit HEAD --defer-verify --agent <agent>` as soon as its tasks land, because another task may depend on it. A milestone does not block `phase advance`.
   - If you close a task by hand in `CODE`, use the deferred form (`todo done <id> --commit HEAD --defer-verify --agent <agent>`); never run `todo verify` in `CODE`. Then run `phase adopt <id> --reason "<why no worker was needed>"`; without it the dispatch-record gate refuses the task, because it has no dispatch record. `phase adopt` works in `CODE` and `TEST` for an in-scope task that `todo` shows as done.
   - A task that regenerates files (bindings, schemas, snapshots) through a command that `blocked_in_code` matches, such as a test target (`cargo test -p x export_bindings`), waits for `TEST` unless that exact command is listed in `allowed_in_code` in `phase.toml`. You accept the entry with `phase config accept --reason "<why>"` and name it to the user. Only an exact match is allowed; `cd x && <command>` stays blocked.
   - Workers finish with `phase land` and `phase leave` (DEC-037), so you do not merge their branches. When a worker reports done, run `phase status` and dispatch the tasks that became ready right away, without waiting for the whole wave. When a worker reports a land conflict, have the worker resolve it: tell it to run `git rebase <target>` in its worktree, resolve the conflict, `git add` the files, run `git rebase --continue` (it commits each step) and `phase land <id>` again (merging the target into the branch also works: `phase land` squashes such a branch onto the merge base first, so the resolution is kept). You can also resolve it yourself in the worker's worktree and run `phase land <id>` and `phase leave <id>` from the main checkout. If you landed the task by hand (for example with a cherry-pick), run `phase land <id> --already-landed <commit>` (the commit on the target branch that holds every change of the task branch), then `phase leave <id>`. When every in-scope task has landed, commit the `TODO.md` changes the lands left in the main checkout (see Landing and Leaving), then run `phase advance`.
   - `phase run probe --reason "<what is measured>" -- <command>` runs one short measurement in `CODE` or `TEST` (DEC-076): 10 minutes and 5 per cycle by default, no stamp. Use a probe only for a number that decides the design, never to run tests or to check that code works. It refuses test runners and `test_cmd`, `build_cmd` and `live_check_cmd`; a `cargo build` that names an example or a bench is allowed (`cargo build --release --example probe`).
5. In `TEST`:
   - Run `phase run test`. It runs the test stages, then `test_cmd`, and after it retries the tasks a failed check gave back (`todo verify --retry-given-back --only`) and runs the deferred task checks (`todo verify --wave --only`), both limited to the cycle's tasks (the tasks open at `phase start` and those added or dispatched during the cycle, DEC-038, DEC-039). With `deferred_checks = "all"` in `phase.toml` it runs the whole wave instead. The unverified checks of tasks finished before the cycle are information only: `phase status` and `phase start` list them, and they never block TEST. While `test_cmd` is red no task check runs; they stay pending for the next run (no stamp, TEST stays open). If a task is given back as stuck, fix it, finish it again with `todo verify --retry-given-back --agent <agent>`, and run `phase run test` again. List the given-back tasks with `todo list --given-back`. Fix failures and re-run until green; when green, run `phase advance`.
   - `test_cmd` can cover task checks, so tests do not run twice (DEC-071). `phase test-changed` reports the covered checks itself, and a test that was skipped because nothing changed since its last pass counts (DEC-087); a script of a project may do the same: `PHASE_TASK_CHECKS_PATH` lists the pending checks (one JSON object with `task` and `verify` per line), and `test_cmd` appends to `PHASE_COVERED_CHECKS_PATH` the IDs of the tasks whose tests really ran, one per line, never one with a test that did not pass in this run unless it was skipped as unchanged. When `test_cmd` passes, phase marks those verified, says how many checks the run covered and why the others run, and runs only the rest. A check that times out is tried once more; if it times out again, raise `verify_timeout_seconds` in `todo.toml`.
   - Before you plan, write or refactor tests, run `phase help tests` and follow it.
   - Tests are chosen by `phase test-changed`. Never write your own selection and never set a whole-suite `test_cmd`. `phase start` and `phase run test` refuse without `phase test-changed` for every supported stack with tests (unless a `[[test_select.exception]]` was accepted after a yes of the user in the chat). `phase test-changed --dry-run` previews the selection (and hints when `flutter_test_config.dart` pulls in every Dart test), `phase test-changed --explain <path>` shows why a test runs with the Dart import path (both run nothing and work in every phase), and `phase test-changed --audit` checks the selection by running every unit traced (`MISSED <unit>`). `phase run test --all --reason "<why>"` runs every test unit in a cycle; it is a command that loosens a rule (see "Commands that loosen a rule"). In DONE and OFF it needs no reason.
   - Quick checks (format, lint, typecheck) belong in two places so they fail early: `land_check_cmd` runs when a worker lands (workers run it first with `phase land <id> --check`), and `[[test_stages]]` in `phase.toml` run at the start of `phase run test`, in order, and stop at the first failing stage before `test_cmd` and the deferred task checks. Both changes need `phase config accept --reason "<why>"`, and you name the changed keys to the user.
   - Read the Runs and Baseline blocks of `phase status`. Runs shows each target's last run with its outcome, duration, steps and slowest step. Baseline shows whether the start-commit failures are accepted and which steps they are. A warning about a repeated or slow rerun never changes the outcome; it is a hint to rerun less.
   - If a shared `phase run test` fails and the failure looks like a timeout, repeat it with `phase run test --alone`; do not use `--alone` by default.
   - With `retry_failed_alone = true` in `phase.toml`, the failed steps of `test_cmd` run once more at once, with `PHASE_RETRY_ALONE=1`; only a step that fails again beside another project waits for a run without neighbours and runs once more (DEC-101). When the run reports `Passed only when alone`, file a task for each of those steps with the `todo add` commands in `next`.
6. In `BUILD`:
   - Run `phase run build`. A build failure bounces the cycle back to `CODE`. On pass, start `phase advance` in the background: it waits for the screen when another project is in `LIVE_TEST` (which can take hours). Never kill a waiting `phase advance` (it loses its place), and do not start the app or test by hand before `LIVE_TEST` has begun.
7. In `LIVE_TEST`:
   - This project holds the screen for the whole `LIVE_TEST` phase (until `DONE`, `phase back` or `phase off`). Run `phase run live-check` without editing source code, and finish `LIVE_TEST` without pauses; when a question to the user would keep the screen for long, tell the user that other projects wait. `phase queue` shows who has the screen; free it with `phase queue free-screen --reason "<why>"` only when the project that has it is stuck.
   - If it fails, or you find a bug by hand while checking, file each bug with `todo add`, then record the same bug with `dossier found "<what was seen>" --task <new task id> --topic <topic> --evidence "<how it was seen>" --agent <name>`. The `LIVE_TEST -> DONE` gate refuses until every task filed during `LIVE_TEST` has a linked finding (DEC-027). Then run `phase advance` to reach `DONE`.
   - A task deferred out of the cycle (`phase defer`) is closed after its hand check. `phase status` prints the exact command under each deferred task and in `next`: `todo done <id> --from-blocked --no-verify --force --commit HEAD --note "<what the hand check showed>" --agent <agent>`. It is one step: `--from-blocked` lets `todo done` take a blocked task (the status drops it for a task that is only open), and `--no-verify --force` skips the manual verify that would otherwise stop it. Run it only after you did the hand check, and put the result in `--note`.
8. In `DONE`:
   - Run `phase finish` (preview with `phase finish --dry-run`). It removes every linked worktree started by `phase dispatch` whose branch is merged into the target branch and that has no uncommitted changes, deletes that branch, then keeps the build cache and the land check cache while the build cache is within `max_build_cache_gb`, and cleans them above that limit (DEC-077; `phase run clean` cleans whatever the size is). Only worktrees recorded by `phase dispatch` are ever removed; unmerged or dirty ones are kept and listed, and worktrees phase did not start are listed and left alone. It never forces a removal; exit `1` means a removal failed: fix what it lists and run it again. A failed clean command is only a warning.
   - After fixes outside a cycle (`DONE` or `OFF`), use `phase run test`, `phase run build` and `phase run live-check` instead of the commands themselves. These plain runs are queued and recorded; they give no stamp, open no gate and run no task checks.
   - Start the next cycle with `phase start`.

## Dispatch and Levels

- Never launch a task worker directly; `phase guard` blocks, while a cycle runs, a direct worker start for a task of that cycle (an `Agent`/`Task` call that is a work order for it, or an `orca` worker launch that names it), and gates refuse tasks finished without a dispatch record.
- Dispatch only what `phase status` offers; use `phase dispatch <id> --again` only after the earlier worker stopped. A worker whose start was interrupted shows as start not confirmed and can still land; use `phase dispatch <id> --again` only when it does not work.
- `phase dispatch <id>` reads the task level from `todo`, picks the least-used allowed runner (alternating ties), and starts the worker under `phase-<id>-<runner>`:
  - Level 1: `claude` (`claude-haiku-5-5`, `xhigh`) or `antigravity` (`gemini-4-neon`, `low`)
  - Level 2: `claude` (`claude-sonnet-5-6`, `low`) or `antigravity` (`gemini-4-neon`, `medium`)
  - Level 3: `claude` (`claude-opus-5-6`, `low`) or `antigravity` (`gemini-4-neon-xhigh`, no effort flag)
  - Level 4: `claude` (`claude-opus-5-6`, `xhigh`)
  - Level 5: never dispatched; it needs the owner's decision, then split the task in `todo`.
  - These models are built into phase (DEC-067). A level set in `phase.toml` overrides them; `phase status` lists the models in force.
- Use `phase model <id>` to inspect the model/effort for a task, or `--runner claude|antigravity` to pick an allowed runner.

## Landing and Leaving (DEC-037, DEC-070)

- A worker ends its task with `phase land <id>`: before joining the land line it rebases onto the target and runs the land check (skipping the built-in Rust check when no changed file can affect it), then waits in order of arrival without a time limit, rebases again under the lock and repeats the check only when the target moved in files the check depends on, fast-forwards and pushes the target, and runs `todo done` for the task. Tasks waiting for the built-in Rust check are checked together and land one after the other; when the group fails, phase finds the task that breaks it and only that one gets the error. `phase status` shows who lands and who waits (`Land:` line). On a rebase conflict it changes nothing and reports the conflict to you with `todo stuck`.
- When `phase status` shows `Land: <task> waits for a clean main checkout (<paths>)`, commit those changes in the main checkout at once: the land retries every 5 seconds and refuses after 10 minutes.
- `phase land` runs `todo done`, which writes `TODO.md` (and sometimes `DOSSIER/`) in the main checkout and leaves it modified there. Workers never commit `TODO.md`, so you do: once the lands are in, stage the changed `TODO.md` and `DOSSIER/` files, commit them as `<milestone id>: TODO.md after lands`, push when the target has an upstream, and only then run `phase advance`.
- After it reports to you, the worker runs `phase leave <id>` as its last command. With Orca managing the worktree, `phase leave` runs `orca worktree rm --delete-branch`, which also ends the worker's session.
- Without Orca, `phase leave` runs `git worktree remove` and `git branch -d` from the main checkout. If the folder is still in use (Windows keeps a shell in it), a detached `phase leave <id> --wait` retries every 10 seconds for up to 30 minutes, then journals `leave_failed` and gives up.
- `phase dispatch` removes the worktrees of landed tasks whose workers could not leave, before it starts a worker. `phase finish` in `DONE` is the final sweep for any leftovers.

## Stamps, Deferral and Back

- Test, build and live stamps bind to `HEAD` and stay fresh across commits touching only `clean_ignore` paths (`TODO.md`, `TODO-archive.md`, `DOSSIER/`).
- A run command that changes tracked files is reported with `git restore` as the next step. A generated file that a build rewrites can go into `clean_ignore`; you accept that change with `phase config accept --reason "<why>"` and name the key to the user.
- `phase defer <id> --reason "<why>"` moves an in-scope task out of the cycle only while `todo` shows it as `blocked`.
- `phase back --reason "<why>"` returns to `CODE` and clears stamps.
- `phase log [--limit N]` shows the audit journal.
- Run `phase history` (or `phase history last|<cycle id>|<task or milestone id>`, with `--json` for full detail) when the owner asks how long things take or what was done, and before planning a cycle whose tasks failed before.

## Custom Gate Commands (DEC-031, DEC-032)

- `open_tasks_cmd` and `unmerged_cmd` replace the built-in checks of CODE -> TEST. A custom command passes only when it exits 0 and prints nothing on stdout. Anything on stdout is the blocker: the refusal names the exit code (or says it exited 0 but printed), shows the first two and last three output lines, and gives the command itself as the fix.
- Write progress and summaries to stderr, never to stdout.
- `phase status` does not run them; it notes each one as not run. `phase status --gates` and `phase advance` run them.

## Commands that loosen a rule

You run these yourself, each with `--reason "<why>"`. The reason is written to the journal and shown in `phase status` and at DONE. In your next message to the user, say which command you ran and why.

- `phase config accept --reason "<why>"`: whenever `phase.toml` has to change (inspect the difference with `phase config diff`). Name the changed keys to the user. A `[[test_select.exception]]` entry or `enforce = false` needs a yes of the user in the chat before you accept it.
- `phase baseline accept --reason "<why>"`: when needed, for the start-commit failures (see Early in `CODE` above).
- `phase queue free-screen --reason "<why>"`: when needed, when the project that holds the screen is stuck, whatever project it is.
- Only when the user asked for it or the normal way cannot work, and never to get past a failing test, build or live check:
  - `phase off --reason "<why>"`: pause enforcement.
  - `phase set <phase> --force --reason "<why>"`: override the gates.
  - `phase repair --reason "<why>"`: repair a broken state or journal hash chain.
  - `phase hooks uninstall --reason "<why>"`: remove the guard hooks.
  - `phase run test --all --reason "<why>"`: run every test unit in a cycle.

# Phase Worker Playbook

You are a dispatched worker inside a `phase`-enforced repository.
Follow the rules for the active phase and report back to your orchestrator.

## Claiming and Finishing Your Task

- Your work order gives you a task ID (for example `T-012`) and an exact todo agent name `phase-<id>-<runner>`.
- Pass `--agent phase-<id>-<runner>` on every `todo` command you run (`todo claim`, `todo brief`, `todo stuck`); `phase land` passes it to `todo done`.
- Transition gates verify that every finished in-scope task has a dispatch record and was closed under its assigned todo agent name.
- Change only the files listed in your brief and commit them on your branch. Then run `phase land <id> --note "<result>"`: before joining the land line it rebases onto the target branch and runs the land check (skipping the built-in Rust check when no changed file can affect it), then waits in order of arrival without a time limit, rebases again under the lock and repeats the check only when the target moved in files the check depends on, fast-forwards and pushes the target, and runs `todo done <id> --commit <sha> --defer-verify --agent phase-<id>-<runner>` for you (DEC-070). Tasks waiting for the built-in Rust check are checked together and land one after the other; when the group fails, phase finds the task that breaks it and only that one gets the error. Never kill or restart a waiting `phase land`: it loses its place in line.
- A task with no repository change (its result is only a todo note) still ends with `phase land <id> --note "<result>"`: it lands an empty commit and finishes the task under your agent name.
- When the project has a land check (`land_check_cmd` in `phase.toml`), run `phase land <id> --check` before you land: it runs the check on your worktree as it is now, including uncommitted files, without rebasing or landing anything. Fix what it reports in your own files, then run it again. The check runs when you land anyway, so a failure found there costs a round trip.
- Never add a lint or type suppression to get a check to pass (`#[allow(...)]`, `eslint-disable`, `@ts-ignore`, `@ts-expect-error`, `# noqa`, `# type: ignore`, `// ignore:`) unless your brief asks for it. Fix the cause; if you cannot, report it with `todo stuck`.
- If `phase land` reports a land conflict, it changes nothing: run the `todo stuck` command it prints and report to the orchestrator. Never resolve another task's conflict on your own. When the orchestrator asks you to resolve it, run `git rebase <target>`, resolve the files, `git add` them, run `git rebase --continue`, then run `phase land <id>` again. Merging the target into your branch also works: `phase land` squashes such a branch onto the merge base first, so your resolution is kept. If the land check fails in your own files, fix them, commit and run `phase land` again.
- After a successful land, report to the orchestrator (with Orca: `worker_done`), then run `phase leave <id>` as your very last command. It removes your worktree and branch and may end your session.
- If you find a mistake after landing, commit the fix on your task branch and run `phase land <id> --note "<what>"` again before `phase leave`. The task stays done; never run `todo reopen` for it.
- Your task's verify check runs in `TEST` (`phase run test` runs `todo verify --wave`): in `CODE` never run `todo done` or `todo verify` yourself; `phase land` finishes the task with the check deferred. If a check fails during `CODE`, report it with `todo stuck` and do not debug it.

## Reading Files

- Search first, with line numbers, then read only the part you need, about 150 lines at a time. Print a whole file only when it is short or you need all of it.
- Do not read the same lines again unless the file changed. For a long diff look at git diff --stat first, then at single files.
- Never cut the output of a failed check so far that the error is missing. This rule saves reading, never checking.

## The Machine Queue

- Heavy commands and `LIVE_TEST` phases of all projects on this PC coordinate through the machine-wide queue (DEC-083): up to four projects share the compute lane when CPU and memory allow it, while `LIVE_TEST` stays one project at a time. Start `phase run ...`, `phase baseline`, `phase test-changed`, and `phase advance` from `BUILD` in the background: the wait plus the run can outlast a tool call.
- A `Waiting for ...` line is normal; `phase queue` shows who has the screen and who is ahead. Never kill or restart a waiting run or `phase advance`, since it then loses its place.
- Never run the test or build command directly to skip the line, and never set `PHASE_QUEUE_DIR` or `PHASE_QUEUE_TOKEN`.
- A dispatched worker never uses `--priority`.

## Rules Per Phase

### CODE
- Write production code and tests only. Before you write or change a test, run `phase help tests` and follow it.
- Static checks are allowed (`cargo check`, `cargo clippy`, `cargo fmt`, `tsc --noEmit`, `eslint`, `ruff`, `mypy`, `flutter analyze`, `dart analyze`).
- NEVER run test runners or build commands (`cargo test`, `cargo build`, `pytest`, `npm test`, `npm run build`, etc.); `phase guard` blocks them. Tests run later in `TEST`.
- Only when a number decides the design, measure it with `phase run probe --reason "<what is measured>" -- <command>` (also in `TEST`; time and count are limited, no stamp, DEC-076). Test runners and the configured commands are refused; a `cargo build` that names an example or a bench is allowed (`cargo build --release --example probe`).

### TEST
- Run tests through `phase run test` (or fix failing tests and re-run).
- Tests are chosen by `phase test-changed`. Never write your own selection and never set a whole-suite `test_cmd`. To see why a test runs, run `phase test-changed --explain <file>`: it runs nothing and is also allowed in CODE. Under the default `test_scope = "changed"`, the guard refuses whole-suite test commands in TEST.
- `phase test-changed` reports covered task checks in `PHASE_COVERED_CHECKS_PATH` itself (DEC-071), and a test skipped because nothing changed since its last pass counts (DEC-087). A project's test script may do the same: when you write or change one, report a task only when the tests of its check (listed in `PHASE_TASK_CHECKS_PATH`) passed in this run or were skipped as unchanged.
- Production code edits are restricted according to the repository's `phase.toml` rules.

### BUILD
- Run builds through `phase run build`.
- Do not edit production code; a build failure bounces the cycle back to `CODE`.

### LIVE_TEST
- Run live verification through `phase run live-check`.
- Do NOT edit source code in `LIVE_TEST` (only paths in `live_edit_allowlist`, such as `TODO.md` and `DOSSIER/`, may be edited).
- File every failure as a new task with `todo add` instead of fixing it in place, then record the same bug with `dossier found "<what was seen>" --task <new task id> --topic <topic> --evidence "<how it was seen>" --agent <name>`. The `DONE` gate refuses until every task filed during `LIVE_TEST` has a linked finding (DEC-027).

## Protected Files and Commands

- Never edit `phase.toml` during an active cycle, `<git-common-dir>/phase/`, or remove the `phase guard` hook from `.claude/settings.json` or `.agents/hooks.json`.
- A dispatched worker never runs these commands, even with a `--reason`, and phase refuses them for a worker: `phase off`, `phase set --force`, `phase repair`, `phase config accept`, `phase baseline accept`, `phase hooks uninstall`, `phase queue free-screen`, or `phase run test --all`. If your work needs one of them, do not work around it: run `todo stuck <id> --note "<which command and why>" --agent phase-<id>-<runner>` and report to the orchestrator, which runs it.
- If blocked, run `todo stuck <id> --note "<reason>" --agent phase-<id>-<runner>` and report to the orchestrator.
