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
