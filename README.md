# phase

`phase` is a small Rust CLI that enforces a deterministic software-delivery cycle in any git repository, so AI coding agents can't skip steps:

```
CODE  ->  TEST  ->  BUILD  ->  LIVE_TEST  ->  DONE
```

- **CODE**: finish the in-scope tasks. Each worker lands its branch with `phase land` (rebase, land check, fast-forward the target, `todo done` with the deferred check) and then leaves its worktree with `phase leave`. Test runners, builds, `todo verify`, and un-deferred `todo done` are blocked.
- **TEST**: `phase run test` runs `test_cmd`, which receives the changed files and the steps to rerun (see [Test runs](#test-runs)). Only when it passed does it retry the tasks a failed check gave back (`todo verify --retry-given-back`, todo 1.5.0) and run the deferred task checks of the cycle's tasks (`todo verify --wave --only`, todo 1.6.0). Fix until green. A pass is stamped with the exact git `HEAD` SHA. Failures that were already there before the cycle can be accepted as a [baseline](#baseline) with `phase baseline accept --reason`.
- **BUILD**: build only when the test stamp is fresh. A failed build bounces back to CODE.
- **LIVE_TEST**: run the project for real without editing source code. File every bug with `todo add` and record it as a linked dossier finding with `dossier found --task <id>`; the `LIVE_TEST -> DONE` gate refuses until every task filed during LIVE_TEST has a linked finding (DEC-027).
- **DONE**: the cycle is complete. `phase start` opens the next one. Tests, builds and the live check after fixes still go through `phase run`, as [plain runs](#plain-runs-in-done-and-off).

State is shared across all linked git worktrees, so parallel agents see the same phase. A fast `PreToolUse` hook (`phase guard`) for Claude Code and Antigravity blocks out-of-phase commands and edits before they run. The gates behind `phase advance` do not depend on the hook: they check stamps, merged branches, open tasks and dispatch records.

### Worker flow

A dispatched worker finishes its task in four steps (DEC-037):

1. Commit the files listed in its brief on its own branch (or run `phase land <id> --check` first to run `land_check_cmd` on the worktree's current state, including uncommitted files, without rebasing or landing).
2. Run `phase land <id> --note "<result>"` in CODE. Before joining the land line, it rebases the branch onto `target_branch` and runs `land_check_cmd` in the worktree (passing `PHASE_TASK`, `PHASE_CHANGED_FILES`, `PHASE_CHANGED_FILES_PATH` and `PHASE_CHANGED_FILES_TRUNCATED`), so other workers never wait for another worker's first check (DEC-070). The built-in Rust check (`cargo check --all-targets`) runs only when a changed file can affect it (see [The land check](#the-land-check)); an owner-configured `land_check_cmd` always runs on the branch itself. Then it waits in line in order of arrival without a time limit (`phase status` shows who lands and who waits), rebases again under the lock if `target_branch` moved, repeats the check only when the incoming commits changed a file the check depends on (outside `clean_ignore` for a configured `land_check_cmd`, or inside a Cargo package/workspace file set for the built-in Rust check), fast-forwards `target_branch` in the main checkout (pushing it when it has an upstream), and runs `todo done` for the task with the deferred check. When a check is skipped or repeated, `phase land` prints one line saying why and records it in JSON (`data.land_check`) and the `land` journal entry. On a rebase conflict it changes nothing and the worker reports the conflict with `todo stuck`; the orchestrator resolves it or asks the worker to (`git rebase <target>`, resolve, `git add`, `git rebase --continue`, then `phase land` again). A branch that merged the target into itself is squashed onto the merge base of `HEAD` and the target first, so the merge resolution is kept and does not conflict again (DEC-061).
3. Report to the orchestrator. With Orca that is `worker_done`.
4. Run `phase leave <id>` as its last command. It removes the worktree and the branch: through `orca worktree rm --delete-branch` when Orca manages the worktree (which also ends the worker's session), and through `git worktree remove` and `git branch -d` without Orca. If the folder is still in use, a detached `phase leave <id> --wait` retries for up to 30 minutes; `phase dispatch` removes what remains, and `phase finish` is the final sweep.

`phase land` and `phase leave` do not need Orca. Only the way the worktree is removed differs. The orchestrator does not merge worker branches: it dispatches each task as soon as its dependencies have landed and resolves the land conflicts that workers report.

Because `land_check_cmd` runs inside `phase` (configured by the owner), the guard does not judge its inner commands. For example, a Rust repository can run formatting, clippy and the unit tests of the changed crates before any task lands:

```toml
land_check_cmd = "pwsh -NoProfile -Command \"cargo fmt --all -- --check; if ($LASTEXITCODE) { exit $LASTEXITCODE }; cargo clippy --all-targets -- -D warnings; if ($LASTEXITCODE) { exit $LASTEXITCODE }; $files = Get-Content $env:PHASE_CHANGED_FILES_PATH; ...\""
```

## Who runs phase

The primary user is the **orchestrator agent**, not the person. The orchestrator starts the cycle, dispatches a worker for every task, runs the tests, build and live check, and advances the phase. Every answer of `phase --json` has a `next` field with the exact commands to run next, and every refusal lists each unmet condition with the command that fixes it. `phase status --json` is the orchestrator's single source of truth.

The person is needed only to set the project up once. The commands that loosen rules or bypass enforcement are run by the orchestrator too, each with `--reason` (see [Commands that loosen a rule](#commands-that-loosen-a-rule)).

Workers are dispatched agents that each finish one task. Run `phase help orchestrator` or `phase help worker` to print the playbook for your role, and `phase help tests` for the rules that make the tests of a project fit phase.

## phase, todo and dossier

`phase` is a sibling of two other tools, and a repository needs all three:

| Tool | What it keeps | Phase uses it for |
| --- | --- | --- |
| `todo` | Tasks in `TODO.md`: who works on what, difficulty levels, milestones. | The in-scope tasks, the open-task gate, the level of each task, filing bugs in LIVE_TEST. |
| `dossier` | Project memory in `DOSSIER/`: decisions, assumptions, findings. | A repository must have one; decisions in force bind agents. |
| `phase` | The delivery cycle: the current phase, stamps, gates, dispatch records. | It enforces the order of the work. |

`phase` never reads the files of the other two tools. It calls their commands (`todo where --json`, `dossier where --json`, `todo list --json`, `todo show --json`) and refuses every command except `version`, `help`, `completions` and `guard` with exit code 2 if either tool is missing or not initialized in the repository. Fix it with `todo init` or `dossier init --code <CODE>`.

phase needs **todo 1.8.0 or newer** (DEC-038). `todo where --json` must report a `running_version` of 1.8.0 or higher; an older todo, or one that reports no version, is refused with `prereq_missing` (exit code 2), which names the installed and the needed version and says to update todo. Older todo lacks `--only` for `todo verify --wave` and `todo block --release` so a deferred task holds no files.

Workers are started through Orca (`orca orchestration worker-start`) by default, or through a custom launch template per runner (see [Custom launchers](#custom-launchers)). `phase dispatch` needs `orca` on `PATH` only for runners using the default Orca template.

## Install

```sh
cargo install --path .
```

This builds the release binary and puts `phase` on `PATH`. Shell completions: `phase completions powershell|bash|zsh|fish|elvish`.

## Quick start

Run these in the repository, which must already have `todo` and `dossier` initialized.

```sh
phase init                    # detect the stack and write phase.toml
# edit phase.toml: set live_check_cmd, test_cmd and build_cmd
phase hooks install           # add the guard and the session status to Claude Code and Antigravity
phase skill install           # install the phase skill for both
phase agents install          # add the phase block to AGENTS.md
phase start                   # start a cycle and freeze its scope
```

Then the orchestrator loops:

```sh
phase status --json           # where are we, what blocks the next step, what to run
phase dispatch T-012          # start the worker of a ready task (repeat per task)
# ...each worker runs phase land and phase leave; the orchestrator resolves the land conflicts it reports...
phase advance                 # CODE -> TEST when the gates pass
phase run test                # stamps HEAD on success; fix and re-run on failure
phase advance                 # TEST -> BUILD
phase run build               # a failed build returns the cycle to CODE
phase advance                 # BUILD -> LIVE_TEST
phase run live-check          # run the project for real; do not edit source
phase advance                 # LIVE_TEST -> DONE
```

`phase init` leaves `live_check_cmd` empty on purpose, and `phase start` refuses until you set it. Every gate also refuses while the phase guard hook is not installed. `phase hooks install` and `phase agents install` are idempotent: they only touch the entries and the block they own. `--harness claude|antigravity|all` (default `all`) limits the hook and skill installers to one harness.

For Antigravity, `phase hooks install` writes `.agents/hooks.json` and also a named `phase` group in the user-level `~/.gemini/config/hooks.json` (DEC-022). Orca starts every Antigravity worker with its own app-data folder, so the worktree is never trusted and Antigravity skips workspace hooks; the user-level file always loads. The group sits next to other groups, such as Orca's `orca-status`, without touching them, and outside a repository with an accepted `phase.toml` the guard allows every call. `PHASE_ANTIGRAVITY_USER_HOOKS` overrides the file path; the tests point it into `target/` through `.cargo/config.toml`.

### The commands

| Command | What it does |
| --- | --- |
| `init [--force]` | Write a commented `phase.toml` with the detected presets and `test_cmd = "phase test-changed"`. |
| `status [--gates] [--full]` | Phase, current cycle's `Time:` line (per-phase and total durations from the journal, with `(now)` on the active phase), `Queue:` and `Land:` lines (who lands and who waits in arrival order, DEC-070), stamps and their freshness, the Runs block (each target's last run with its duration and steps), picked/skipped test counts, open `[[test_select.exception]]` entries, last audit and audit hint in DONE/OFF, the Baseline block, gate blockers, in-scope tasks, deferrals. Custom gate commands run only with `--gates` (DEC-032). In DONE and OFF the report is short; `--full` prints all of it and lists the files that made a stamp stale (otherwise a stamp with several shows only their count). |
| `start [--only ID,..] [--exclude ID,..]` | Open a cycle and freeze its scope and its accepted config. A milestone ID in `--only` covers every task below it at any depth, through nested milestones. Milestones are never dispatched. |
| `dispatch <id> [--runner claude\|antigravity]` | Start the worker of a task with the model and effort its level requires. `phase dispatch` refuses a milestone. |
| `model <id>` | Preview which worker `dispatch` would pick. |
| `land <id> [--note ..] [--check] [--already-landed <commit>]` | A worker's finish in CODE: rebase onto the target and run `land_check_cmd` before joining the arrival-order land line, wait without a time limit, rebase again under the lock and repeat the check only when the target moved in files the check depends on (skipping the built-in Rust check when no changed file can affect it), fast-forward and push the target, and run `todo done` for the task (DEC-037, DEC-070). A second `phase land` of a task that has landed, while its worker has not left, takes a follow-up fix; the task stays done (GitHub #76). With `--check`, run only `land_check_cmd` on the worktree's current state without rebasing, landing or recording anything (DEC-063). With `--already-landed`, record a landing made by hand (see [The land check](#the-land-check)). |
| `adopt <id> --reason <text>` | Adopt an in-scope task that the orchestrator finished by hand (`todo done --defer-verify`), so it passes the dispatch-record gate with the recorded reason instead of being reopened (CODE or TEST, DEC-062). |
| `leave <id>` | After the land, remove the task worktree and branch, through Orca or git (DEC-037). |
| `run test [--alone] [--all] [--priority 0-5]\|build\|live-check` | Run the configured command; `run test` first runs the configured test stages and stops at the first failing one (see [Test stages](#test-stages)), then `test_cmd` records the steps it prints and warns about wasted or slow reruns (see [Test runs](#test-runs)), and only when `test_cmd` passed it retries the given-back tasks and runs the deferred task checks. `--alone` runs `test` without a neighbour in the [machine queue](#machine-queue). `--all` sets `PHASE_TEST_ALL=1` so `phase test-changed` runs every test unit (needs `--reason` in a cycle; in DONE or OFF it needs none). Test and build stamp `HEAD`, live-check records pass or fail and lets processes it starts keep running. A file the command changes is reported. In DONE and OFF each of the three is a [plain run](#plain-runs-in-done-and-off) that gives no stamp. |
| `run clean` | Run `clean_cmd` (or the preset default) in DONE or OFF, whatever the size of the build cache. |
| `run probe --reason <text> -- <command>` | Run one short measurement in CODE or TEST with a time limit and no stamp (see [Probes](#probes)). |
| `test-changed [--all] [--dry-run] [--explain <path>...] [--audit] [--priority 0-5]` | Runs the test units whose observed inputs changed since they last passed and prints a `PHASE-STEP` line per unit. Set it as `test_cmd` (see [Test selection](#test-selection)). `--dry-run` and `--explain` run nothing and work in every phase; `--audit` runs every unit traced and reports any failure the selection would have skipped. |
| `queue` | Show who has the screen, what runs and what waits in the [machine queue](#machine-queue), with the start and end times of each waiter and the expected end of each running command when they are known, and the tests that run far longer than usual. Read-only, works in any folder. JSON: `data.compute` and `data.live` hold `busy`, `holder`, `holders`, `claim` (only while a project has the screen), `waiting` and `reason`; a waiter has `priority` (`null` from an older phase), `starts_in_seconds` and `ends_in_seconds`, and a running command has `ends_in_seconds` and `slow` (a list of `name`, `since`, `usual_seconds` and `elapsed_ms`). Unknown times are `null`. |
| `queue free-screen --reason <why>` | Frees the screen in the machine queue, whatever project has it (see [Machine queue](#machine-queue)). |
| `baseline [--priority 0-5]` | Tests the cycle's start commit in a temporary worktree and records the steps that fail there as a proposed baseline (CODE or TEST). |
| `baseline accept --reason <why>` | Accepts the proposed baseline (see [Baseline](#baseline)). |
| `advance [--no-wait] [--priority 0-5]` | Move to the next phase when every gate passes. `BUILD -> LIVE_TEST` waits for the screen in the [machine queue](#machine-queue) (use `--no-wait` to exit with code 3 instead); reaching DONE prints the `Cycle time:` line. |
| `back [--reason ..]` | Return to CODE and clear the stamps. |
| `defer <id> --reason ..` | Move a task that `todo` shows as blocked out of the cycle. |
| `finish [--dry-run]` | In DONE: remove the merged, clean worktrees started by `phase dispatch` with their branches, keep the build cache and the land check cache while the build cache is within `max_build_cache_gb` (above it, clean them, see [Cleaning up after DONE](#cleaning-up-after-done)), and print the `Cycle time:` line. |
| `log [--limit N] [--cycles]` | Show the audit journal. With `--cycles`, list recent cycles with their per-phase times, total, and test/build/live run counts (computed from the journal, so cycles from before this version are included). |
| `history [last\|<cycle id>\|<task or milestone id>] [--limit N] [--all]` | Show the full record of all cycles computed from the journal: purpose, tasks with model and duration, runs with failure reasons and output tails, waiting time, outcome, and totals (see [Cycle history](#cycle-history)). Read-only, works in every phase. |
| `config diff` / `config accept --reason <why>` | Compare `phase.toml` with the accepted copy / accept it. |
| `hooks install\|uninstall\|status` | Manage the guard and status hooks. |
| `skill install\|uninstall` | Manage the phase skill. |
| `agents install\|check` | Manage the phase block in `AGENTS.md`. |
| `set <phase> --force --reason ..`, `off --reason ..`, `repair --reason ..` | Escape hatches that loosen a rule (see [Commands that loosen a rule](#commands-that-loosen-a-rule)). |
| `help [orchestrator\|worker\|<command>]`, `completions <shell>`, `version` | `help` alone lists the playbooks and all commands; `help <command>` (such as `help run test`) prints what `<command> --help` prints. |

Every command accepts `--json` (one envelope with `ok`, `command`, `data`, `next` and `error`) and `--dir <PATH>` (the repository to work on).

### The land check

The built-in Rust check is skipped when the branch changed no file at all, only `clean_ignore` paths, or only files outside every Cargo package and workspace file set that no Rust code of a package names. A file outside the packages still counts when Rust code of a package names it, such as `include_str!("../../README.md")` or `#[path = "../../shared/mod.rs"]`, also through shared Rust files outside the packages that it reads. Build scripts and macro crates run while cargo compiles, so a path they put together from parts counts too. When phase cannot tell from the manifests or the layout, the check runs. `phase land` prints why:

- `Land check skipped: <reason>.`, where the reason is `no files changed on the branch`, `branch changed only clean_ignore paths (...)` or `branch changes lie outside every Cargo package and workspace file set (...)`;
- `Land check needed: <path> is named by <Rust file>.`

**Shared dependencies.** Every built-in Rust check (with `CARGO_TARGET_DIR` not set) builds in `<main checkout>/target/phase-land-check`, so compiled dependencies are reused, also when the worktree has its own `target/` folder. The check runs on a copy of the commit in `target/phase-land-check/tree` (GitHub #81). This needs git to ignore that folder in the main checkout. Checks that use it run one at a time, so a second worker waits for its turn. `phase finish` keeps the folder while the build cache is within `max_build_cache_gb`.

**Waiting tasks.** The check compiles only the packages that changed and those that use them, and all tasks waiting for the land line share one check (GitHub #84). A task that passed but is still being merged is part of the next shared check. Tasks whose shared check became void are checked again together, for at most 2 rounds; after that the task repeats its check alone under the land lock. A task that passed alone while no other task waits keeps the land lock and repeats its check there.

**A clean main checkout.** When the main checkout has uncommitted changes in files the branch changes, `phase land` does not throw away its passed check: it prints `Waiting for a clean main checkout (<paths>)...`, tries again every 5 seconds for up to 10 minutes, and `phase status` shows `Land: <task> waits for a clean main checkout (<paths>)`. Commit those changes in the main checkout. After 10 minutes it refuses; the passed check is kept for the next `phase land`.

**A landing made by hand.** When the orchestrator landed a task itself (for example with a cherry-pick), run `phase land <id> --already-landed <commit>`. The commit must be on the target branch, newer than the start of the cycle, and hold every change of the task branch. phase moves the task branch to it, records the land and runs `todo done` when the task is not done yet. It merges and pushes nothing and runs no land check. Then `phase leave <id>` works.

### Rules per phase

| Phase | Allowed | Blocked by the guard |
| --- | --- | --- |
| CODE | Writing code and tests, static checks (`cargo check`, `clippy`, `fmt`, `tsc --noEmit`, `ruff`, ...), short measurements with `phase run probe`, landing tasks with `phase land` and removing their worktrees with `phase leave`, closing tasks with `--defer-verify`. | Test runners, builds (`blocked_in_code`), `todo verify`, and `todo done` without `--defer-verify` or `--no-verify`. A command listed in `allowed_in_code` is the exception. |
| TEST | `phase run test` (runs the `[[test_stages]]`, then `test_cmd`; only when it passed, retries given-back tasks and runs `todo verify --wave` for the checks `test_cmd` did not cover), fixing code, `phase run probe`. | Release and app builds (`blocked_in_test`); whole-suite test commands under `test_scope = "changed"` (see [Whole-suite test commands](#whole-suite-test-commands)). |
| BUILD | `phase run build`. | Builds while the test stamp is stale. |
| LIVE_TEST | `phase run live-check`, editing `live_edit_allowlist` paths. | Source edits. File bugs with `todo add` and `dossier found --task <id>`; DONE refuses until each filed task has a linked finding (DEC-027). |
| DONE | Reading, plain runs (`phase run test\|build\|live-check`), `phase finish` to clean up, `phase start` for the next cycle. No cycle runs, so the guard does not block; OFF is the same. | |

### Cleaning up after DONE

Every dispatched worker gets its own worktree and branch, and with Rust each worktree holds its own `target/` folder. A worker removes them itself with `phase leave` after it lands (DEC-037). Run `phase finish` in DONE to clean up whatever is left (DEC-077); `phase finish --dry-run` lists the same result and changes nothing.

- Only worktrees started by `phase dispatch` are ever removed. `phase dispatch` records the worktree path and branch of every worker it starts; a linked worktree that no dispatch record names (one you made by hand, or one another tool made) is listed as not started by phase and left alone. The main checkout is never touched.
- A recorded worktree is removed only when it still has the recorded branch checked out, that branch is fully merged into `target_branch`, and `git status --porcelain` shows nothing (gitignored build output does not count). Unmerged and dirty worktrees are kept and listed with the reason.
- Orca removes the worktrees it manages (`orca worktree rm --delete-branch`); git removes the rest (`git worktree remove`, then `git branch -d`). Nothing is ever forced, and one failure does not stop the others.
- It measures the build cache fresh. At or below `max_build_cache_gb` it keeps everything, the build cache and `<main checkout>/target/phase-land-check`, so the next cycle does not compile everything again. Above the limit it removes `<main checkout>/target/phase-land-check` first when that folder alone is larger than half of the limit; then it runs the effective clean command (the same one `phase run clean` runs) while the cache is still above the limit; and it removes the folder last when that is not enough. When `max_build_cache_gb` is `0` or no preset has a build-cache folder, it removes the folder and runs the clean command every time. The report says why it kept or cleaned the cache, and warns when the cache is still above the limit after the clean.
- `--dry-run` says whether the cache would be kept or cleaned, and why. It leaves what it would remove out of the measurement, and changes and stores nothing.
- A `target` folder moved with `CARGO_TARGET_DIR` or a cargo config is not measured, so `phase finish` does not see its size; run `phase run clean` to clean it.

The JSON `data` holds `removed`, `failed`, `kept`, `not_phase`, `clean`, `land_check_cache` and `cycle_time` (computed from the journal, so cycles from before this version are included). `land_check_cache` holds `kept` (true when the folder stays) and, when they apply, `reason` (`under_limit`, `over_limit` or `no_limit`). `clean` holds `command`, `ran` and `failed`, and when they apply `reason` (`over_limit`, `under_limit`, `no_limit` or `no_cache_folder`), `cache_bytes`, `limit_gb`, `cache_bytes_after`, `exit_code`, `duration_ms` and `error`. The exit code is `0` when every candidate was removed and `1` when a removal failed; a failed clean command is only a warning (`clean.failed`).

A stamp is fresh when the working tree is clean and no file outside `clean_ignore` changed between the stamped SHA and `HEAD`. Committing only `TODO.md`, `TODO-archive.md` or `DOSSIER/` keeps the stamps fresh.

The guard refuses a direct worker start only while a cycle runs, and only for a task of that cycle that has not landed, been deferred or been excluded. A Claude `Agent` or `Task` call is refused when its prompt or description is a work order for such a task (for example `implement <id>`, a `todo claim <id>` command or a `briefs/<id>.md` path); only mentioning it (`review <id>`, `see <id>`) is allowed. `orca orchestration worker-start`, `orca agent launch` and `orca worktree create --agent` are refused when the command names such a task. The refusal shows only the part that matched and, for a shell command, says that nothing in it was run.

The guard is a guardrail against accidental premature tests, builds and edits. It matches command text and cannot stop a determined workaround such as a wrapper script. The `HEAD` stamps and the gates are the real enforcement.

## phase.toml

`phase init` writes the file at the repository root. It is the only configuration. Unknown keys are an error (exit code 2) that names the file and line. `phase start` copies it to `<git-common-dir>/phase/config.accepted.toml`, and from then on every command and the guard use that frozen copy, so editing it mid-cycle changes nothing.

```toml
presets = ["rust"]
target_branch = "main"
test_cmd = "phase test-changed"
build_cmd = "cargo build --release"
live_check_cmd = "target/release/myapp --help"

[agents]
enforce = true
```

| Key | Default | Meaning |
| --- | --- | --- |
| `presets` | `[]` | Stack presets whose blocked patterns are merged in: `python`, `rust`, `flutter`, `node`. |
| `target_branch` | `"main"` | The branch finished work must be merged into. |
| `test_cmd` | unset | The command `phase run test` runs. It gets the changed files and the steps to rerun in environment variables, and should print `PHASE-STEP` lines (see [Test runs](#test-runs)). |
| `[[test_stages]]` | none | Named commands (`name`, `cmd`) that `phase run test` runs one after another before `test_cmd` and the deferred task checks; the first failing stage stops the run (DEC-064). A name uses letters, digits, `-` and `_` and is unique; `cmd` is not empty. `test_cmd` is still required. Any change to the stages needs `phase config accept --reason ..` (see [Test stages](#test-stages)). |
| `build_cmd` | unset | The command `phase run build` runs. |
| `live_check_cmd` | none, **required** | The command `phase run live-check` runs; it must run the project for real. `phase start` refuses while it is empty. Processes started by `live_check_cmd` keep running after the command ends; stop them yourself (or in the next `live_check_cmd`). The command's stdout and stderr go to a log file in the temp folder (`phase-run`), which phase reads until the command ends and no longer reads afterwards: a started process keeps writing there, never blocks the caller's output and never gets a broken pipe when phase exits. phase deletes the log once no started process holds it. |
| `deferred_checks` | `"cycle"` | Which unverified done tasks `phase run test` checks (DEC-038). `"cycle"` checks only the cycle's tasks, the tasks open at `phase start` and those added or dispatched during the cycle (DEC-039), with `todo verify --only`. `"all"` checks the whole wave, every unverified done task. Changing it from `"all"` to `"cycle"` loosens the rules, so it is accepted with `phase config accept --reason ..`. |
| `test_scope` | `"changed"` | `"changed"` makes the guard refuse whole-suite test commands in TEST (see [Whole-suite test commands](#whole-suite-test-commands)). `"all"` allows them. Changing it to `"all"` loosens the rules, so it is accepted with `phase config accept --reason ..` (DEC-041). |
| `retry_failed_alone` | `false` | Whether `phase run test` runs the failed steps of `test_cmd` once more and counts the ones that pass then as passed (see [Failed steps run once more](#failed-steps-run-once-more), DEC-101). Turning it on loosens the rules, so it is accepted with `phase config accept --reason ..`. |
| `probe_minutes` | `10` | Time limit in minutes of each [`phase run probe`](#probes) (DEC-076). `0` switches probes off. Raising it needs `phase config accept --reason ..`. |
| `probes_per_cycle` | `5` | How many probes one cycle allows (DEC-076). `0` allows none. Raising it needs `phase config accept --reason ..`. |
| `max_test_minutes` | unset | `phase run test` warns when a run takes longer than this many minutes. It must be a positive number. The warning never changes the outcome, and changing this key needs no `phase config accept` (DEC-040). |
| `land_check_cmd` | the preset default, else unset | The command `phase land` runs in the worker's worktree after rebasing and before joining the land line (repeating under the lock only when the target moved in files the check depends on, DEC-070; `phase land <id> --check` runs it early on the worktree's current state, DEC-063). It receives `PHASE_TASK`, `PHASE_CHANGED_FILES`, `PHASE_CHANGED_FILES_PATH` (a file under `<git-common-dir>/phase/run/` named for the task) and `PHASE_CHANGED_FILES_TRUNCATED` (set to `1` when the space-joined list exceeds 8000 characters). An owner-configured `land_check_cmd` always runs on the branch itself and repeats under the lock whenever the target moved outside `clean_ignore`. Because it runs inside `phase`, the guard does not judge its inner commands; the owner chooses what it runs (for example `cargo fmt --check`, `cargo clippy` and the unit tests of the changed crates). Presets: `cargo check --all-targets` for Rust (skipped when no changed file can affect it), `flutter analyze` for Flutter. Changing it needs `phase config accept --reason ..` (DEC-037). |
| `clean_cmd` | the preset default: `rust` `cargo clean --profile dev`, `flutter` `flutter clean`, `python` and `node` none | The command `phase run clean` runs, and `phase finish` when the build cache is over `max_build_cache_gb` (see [Cleaning up after DONE](#cleaning-up-after-done)). The `rust` default keeps the release build and, without a `Cargo.toml` at the root, cleans the Cargo folders one or two levels down. Every change needs `phase config accept --reason ..`. |
| `max_build_cache_gb` | `20` | Size limit in GB of the build cache of the main checkout and all linked worktrees. Above it `phase status` warns and `phase finish` runs the clean command; at or below it the cache is kept (DEC-077). `0` turns the warning off, and `phase finish` then cleans every time. Raising it or setting it to `0` needs `phase config accept --reason ..`; `phase start` accepts a lower value. |
| `open_tasks_cmd` | built-in `todo list --json` check | Replaces the open-task check of CODE -> TEST. It passes only when it exits 0 and prints nothing on stdout. Anything on stdout is shown as the blocker, so write progress and summaries to stderr. `phase status` runs it only with `--gates`; `phase advance` always runs it (DEC-031, DEC-032). |
| `unmerged_cmd` | built-in worktree check | Replaces the unmerged-worktree check of CODE -> TEST. The same contract as `open_tasks_cmd`: exit 0 with nothing on stdout passes, and `phase status` runs it only with `--gates`. |
| `blocked_in_code` | `[]` | Extra regexes of shell commands blocked in CODE, added to the presets'. On Windows matched without regard to case. |
| `allowed_in_code` | `[]` | Exact commands that may run in CODE although `blocked_in_code` matches them, such as a generator run through a test target (`cargo test -p zephium-desktop --locked export_typescript_bindings`). A command is allowed only when it equals an entry (outer whitespace trimmed); `cd x && <entry>` stays blocked. Generators are its intended use. Adding an entry needs `phase config accept --reason ..` (DEC-048). |
| `blocked_in_test` | `[]` | Extra regexes of shell commands blocked in TEST, added to the presets'. On Windows matched without regard to case. |
| `block_edits_in_live_test` | `true` | Whether the guard blocks source edits in LIVE_TEST. |
| `live_edit_allowlist` | `["TODO.md", "TODO-archive.md", "DOSSIER/"]` | Paths that may be edited in LIVE_TEST. A trailing `/` names a directory. |
| `clean_ignore` | `["TODO.md", "TODO-archive.md", "DOSSIER/"]` | Paths that do not make a stamp stale. A generated file that a build or test command rewrites can go here, so its change does not stale the stamp; adding an entry loosens the rules, so it is accepted with `phase config accept --reason ..`. |
| `[test_select]` | `enforce = true` | Test selection for `phase test-changed`: `enforce`, `[[test_select.exception]]`, `ignore`, `global`, `separate`, `rust_args`, `python_roots`, `python_runner`, `js_runner`, `dart_integration_tests`, `dart_batch`, `tracer` and `jobs` (see [Test selection](#test-selection)). |
| `[agents] enforce` | `true` | Whether an advance refuses a finished task that has no matching dispatch record. |
| `[[agents.levels.N]]` | built-in list | Replaces the built-in workers of todo difficulty level `N` (1 to 4) in this repository (see [Agent levels](#agent-levels)). |
| `[runners.<name>] launch` | the Orca `worker-start` command | The launch template of a runner (`claude` or `antigravity`). |
| `[runners.<name>] installed_check` | unset | Optional shell command to check whether a custom-launched runner is installed (exit 0 = installed). |

With the default `deferred_checks = "cycle"`, `phase run test` checks only the tasks of the current cycle. Tasks finished before the cycle may still have unverified checks; `phase status` and `phase start` list them as information only, and they never block TEST. To clear those old unverified tasks once, run `todo verify --mark-verified --before <task> --note "..."`; in CODE the guard refuses `todo verify`, so run it outside CODE.

The commands of `phase.toml` run through `cmd /D /S /C` on Windows and `/bin/sh -c` elsewhere. If you need PowerShell, write `pwsh -NoProfile -Command "..."` inside the command. On Windows they share phase's console when phase has one, as from a terminal (stdin is null); only without a console does `phase` start them with `CREATE_NO_WINDOW`, so no window pops up.

### Presets

A preset blocks the test runners and builds of its stack in CODE and its release builds in TEST. It never blocks static checks. Presets are detected from marker files by `phase init`.

| Preset | Detected from | Blocked in CODE | Blocked in TEST |
| --- | --- | --- | --- |
| `rust` | `Cargo.toml` | `cargo test`, `cargo nextest`, `cargo build` | `cargo build --release` |
| `python` | `pyproject.toml` | `pytest`, `uv run pytest` | `python -m build`, `uv build`, `pyinstaller` |
| `node` | `package.json` | `npm test`, `npm run test`, `vitest`, `jest`, `npm run build` | `npm run build` |
| `flutter` | `pubspec.yaml`, `flutter_app/pubspec.yaml` | `flutter test`, `flutter build` | `flutter build` for a release target |

Every preset also blocks `dev check` and `dev build` in CODE.

### Whole-suite test commands

Under `test_scope = "changed"` (the default, DEC-041), the guard refuses a command in TEST that runs a whole test suite instead of targeted tests. It checks the command against the presets of the repository, and `"all"` turns the check off:

| Preset | Refused in TEST | Allowed: targeted tests |
| --- | --- | --- |
| `rust` | `cargo test` or `cargo nextest run` with `--workspace` or `--all`, or with no target flag (`-p`, `--package`, `--test`, `--lib`, `--bin`, `--bins`, `--example`, `--bench`, `--doc`) and no test-name filter | `cargo test -p my-crate`, `cargo test --test api`, `cargo test parser_` |
| `node` | `vitest`, `jest`, `npx vitest`, `npx jest`, `npm test`, `npm run test`, `pnpm test`, `pnpm vitest`, `yarn test` with no file or folder argument | `npx vitest run src/parser.test.ts`, `npm test -- src/parser.test.ts` |
| `python` | `pytest`, `python -m pytest`, `uv run pytest` with no path, node ID or `-k` filter | `pytest tests/test_parser.py`, `pytest -k parser` |
| `flutter` | `flutter test` with no path argument | `flutter test test/parser_test.dart` |

The guard sees only the commands an agent runs. `phase run test` runs `test_cmd` itself, so `phase start` and `phase status` warn when `test_cmd` runs the whole suite and names none of the changed-file variables (`PHASE_CHANGED_FILES`, `PHASE_CHANGED_SINCE_LAST_RUN`, `PHASE_CHANGED_SINCE`, `PHASE_RERUN_STEPS`). The warning only informs; it never refuses.

### Agent levels

For each todo difficulty level, phase has a built-in list of the workers `phase dispatch` may start (DEC-067):

| Level | Runner | Model | Effort |
| --- | --- | --- | --- |
| 1 | `claude` | `claude-haiku-5-5` | `xhigh` |
| 1 | `antigravity` | `gemini-4-neon` | `low` |
| 2 | `claude` | `claude-sonnet-5-6` | `low` |
| 2 | `antigravity` | `gemini-4-neon` | `medium` |
| 3 | `claude` | `claude-opus-5-6` | `low` |
| 3 | `antigravity` | `gemini-4-neon-xhigh` | *(no effort flag)* |
| 4 | `claude` | `claude-opus-5-6` | `xhigh` |

The list is not written into `phase.toml`, so installing a new phase changes the models in every repository at once. A repository that needs other models lists every worker of that level under `[[agents.levels.N]]`; this replaces the built-in list of that level only, and it is accepted with `phase config accept --reason ..`. Up to 0.10.0 `phase init` copied its defaults into `phase.toml`; a level that still holds exactly such a copy counts as not set. A running cycle keeps the workers that were in force at `phase start`. `phase status` lists the models in force and marks the levels `phase.toml` sets.

Level 5 tasks are never dispatched: split them in `todo` first. `effort` is optional and, when set, is one of `low`, `medium`, `high`, `xhigh`, `max`; omitting `effort` launches without `--effort` and records `"default"`. Level 3 Antigravity uses `gemini-4-neon-xhigh` with no effort flag; Orca maps it to `gemini-4-neon` at `xhigh` (DEC-067).

`phase dispatch <id>` reads the task's level from `todo`, picks the least-used runner of that level in the current cycle (ties alternate, so both harnesses get work) or the `--runner` you give if the level allows it, writes the work order, and starts the worker with the launch template. The worker's todo agent name is fixed as `phase-<id>-<runner>`. If a runner is not installed or its launch fails, `phase dispatch` falls back to the level's other worker and journals why. With `enforce = true`, `phase advance` refuses while a task finished in the cycle has no dispatch record, or was finished under a different todo agent name. A task the orchestrator finished by hand needs no worker: `phase adopt <id> --reason "<why no worker was needed>"` records the reason and the gate accepts the task (DEC-062). While a cycle runs, the guard also refuses a direct worker start for a task of that cycle and points to `phase dispatch`.

The default launch template is:

```
orca orchestration worker-start --agent {runner} --model {model} --effort {effort} --spec-file {brief} --task-title "{id}: {title}" --worktree new-child --repo path:{repo} --name {id_lower} --json
```

Override it per runner with `[runners.claude] launch = "..."`. The placeholders are `{runner}`, `{model}`, `{effort}`, `{brief}`, `{repo}`, `{id}`, `{id_lower}` and `{title}`. `{repo}` is the main checkout of the repository `phase dispatch` runs in, so Orca creates the worker there even when the caller sits in another repository.

### Custom launchers

Orca is the default launcher, not a requirement. When a runner sets a custom `[runners.<name>] launch` template, `phase dispatch` never calls `orca` for that runner:

- If `installed_check` is set, `phase dispatch` runs it first (exit 0 means installed; any other exit code records a failed attempt and falls back to the next candidate).
- If `installed_check` is unset, the runner counts as installed.
- `orca_dispatch_id` is optional and stays unset when a custom launcher's output contains no dispatch ID.
- phase records the worker's worktree from a JSON receipt the launcher prints (`worktreePath` and `branch`). Without a receipt, it records a linked worktree whose folder name or branch's last `/` segment is `{id_lower}` (for example `git worktree add ../wt-{id_lower} -b feat/{id_lower}`); the folder name wins when both match. Only recorded worktrees are removed by `phase finish`.

Example non-Orca setup running `claude` directly:

```toml
[runners.claude]
installed_check = "claude --version"
launch = "claude --model {model} --print \"Read and follow {brief}\""
```

### Changing phase.toml

Between cycles, `phase start` accepts a changed `phase.toml` by itself when every change is stricter or neutral (patterns or presets added, ignore or allowlist entries removed, a check turned on). A change that loosens the rules refuses `phase start` until `phase config accept --reason ..` runs: changing `test_cmd`, `[[test_stages]]`, `build_cmd`, `live_check_cmd` or `land_check_cmd`, removing blocked patterns or presets, adding ignore or allowlist entries, turning a check off, turning `retry_failed_alone` on, raising `probe_minutes` or `probes_per_cycle`, reducing features in `[test_select] rust_args`, setting `[test_select] enforce = false`, adding or changing a `[[test_select.exception]]`, or changing the workers of a level. Even the first `phase.toml` of a repository needs `phase config accept --reason ..` when it sets `[test_select] enforce = false` or defines a `[[test_select.exception]]` (T-341). `phase config diff` shows the difference.

## Test runs

`phase run test` records every run: its outcome, the SHA it ran on, its duration and the steps `test_cmd` reported (DEC-040). The time of the task checks (the given-back retry and the deferred checks) is measured apart from `test_cmd`: the report prints a `task checks: N run in <time>` line, and `--json` and the journal carry it as `checks_ms`. `phase run build` and `phase run live-check` record their runs the same way. `phase status` shows the last run of each target in its Runs block, with the slowest step.

### Order of a test run

`phase run test` runs, in this order (DEC-071):

1. the `[[test_stages]]`, stopping at the first failing one;
2. `test_cmd`;
3. the retry of tasks a failed check gave back, then the deferred task checks that `test_cmd` did not cover.

While `test_cmd` is red no task check runs and none is given back; they stay pending for the next run (GitHub #75).

### Failed steps run once more

Some tests fail only when the PC is busy. With `retry_failed_alone = true` (DEC-101, GitHub #35 and #87), when `test_cmd` fails and reports failed steps that no accepted [baseline](#baseline) excuses, `phase run test` runs `test_cmd` again at once, in the place in the [machine queue](#machine-queue) that it already holds. Only when a step fails again and another project was beside the run does it give the place back, wait for a run without neighbours and run the steps that are left once more. This happens only inside a cycle, not for plain runs in DONE and OFF. Failing [test stages](#test-stages) are not run again.

Each repeat gets the variables of the first run, `PHASE_RERUN_STEPS` with the steps to repeat, `PHASE_RETRY_ALONE=1` and `PHASE_RUN_STARTED_AT` with the UTC time (RFC 3339) at which this `phase run test` began. `phase test-changed` acts on them by itself: when `PHASE_RETRY_ALONE` is `1` and `PHASE_RUN_STARTED_AT` can be read, it skips units that always run (`Untraceable`) when they are not in `PHASE_RERUN_STEPS` and already passed since `PHASE_RUN_STARTED_AT` (`passed earlier in this run`), so only the failed steps (and any always-running unit that did not pass in this run) run again. **A custom test script has to act on them too**: when `PHASE_RETRY_ALONE` is `1`, run only the steps named in `PHASE_RERUN_STEPS`, print a `PHASE-STEP` line for each of them, and exit 0 when they pass. For example, in a PowerShell test script:

```powershell
$only = if ($env:PHASE_RETRY_ALONE -eq '1') { $env:PHASE_RERUN_STEPS -split ',' }
$failed = 0
foreach ($name in 'api', 'parser') {
    if ($only -and $name -notin $only) { continue }
    cargo test --test $name
    $result = if ($LASTEXITCODE) { $failed = 1; 'failed' } else { 'ok' }
    Write-Output "PHASE-STEP $name $result 0"
}
exit $failed
```

- A step reported `ok` in either repeat is listed as passed only when alone. When every failed step does, the run counts as passed and can stamp `HEAD`. The report says `Passed only when alone: <steps> (second run: <time>)`, warns that they are sensitive to load, and puts one `todo add` command per step in `next`.
- A step that fails again, is skipped or is not reported counts as failed twice. The run also fails when another step fails only in the second run, when the second run exits non-zero without a failed step, or when `HEAD`, tracked files, the cycle or its accepted `phase.toml` changed since the first run started.
- `phase status` and `phase history` show the steps that passed only when alone.

### Plain runs in DONE and OFF

With no cycle running, `phase run test`, `phase run build` and `phase run live-check` still run the accepted commands and take their turn in the machine queue. Use them after fixes made outside a cycle, instead of the commands themselves, so the result is on record.

- A plain run gives no stamp, opens no gate, runs no task checks, never runs failed steps a second time and never changes the phase. `run test` runs the test stages and `test_cmd`.
- The result is kept in the state and in the journal. `phase status` shows it on a `Since the cycle:` line, `phase history` as `Later runs` of the last cycle, and `phase start` says when a plain test run passed on the commit it starts from.
- A `phase.toml` that differs from the accepted one is not used; the run warns about it, and the next `phase start` accepts the new commands.
- A run that cannot start because a cycle began while it waited is refused.

### Probes

A design choice can hang on a number that only a run gives. `phase run probe` (DEC-076, GitHub #34) runs one short measurement in CODE or TEST:

```sh
phase run probe --reason "time of the parser on a large file" -- cargo build --release --example probe
```

- `--reason` is required. The command is everything after `--` and runs in the folder the probe is started in, also a task worktree.
- Each probe has a time limit of `probe_minutes` (10; waiting in the queue does not count) and a cycle allows `probes_per_cycle` of them (5). A probe that fails or times out counts too; a refused one does not.
- It takes its turn in the compute lane like a test. It never records a stamp or changes the phase. The journal and `phase history` list every probe.
- Refused: test runners of the presets, `phase test-changed`, `phase baseline`, `todo verify`, a nested `phase run`, a command that cannot be split, and commands that contain `test_cmd`, `build_cmd` or `live_check_cmd`. The one exception for `build_cmd` is a `cargo build` that names an example or a bench (`--example` or `--bench`), such as the command above, also when `build_cmd` is `cargo build --release`.
- Use a probe only for a number that decides the design, not to check that code works; tests run in TEST.

### Task checks covered by test_cmd

Often a task's `verify` command runs tests that `test_cmd` has just run. `test_cmd` can say so, and those checks do not run twice:

- `PHASE_TASK_CHECKS_PATH` lists the pending task checks of the run, one JSON object per line: `{"task":"T-012","verify":"cargo test --test api"}`.
- `PHASE_COVERED_CHECKS_PATH` is an empty file. `test_cmd` appends the IDs of the tasks whose check it covered, one per line.

**Report a task check only when its tests really ran in this `test_cmd` run.** Tests that were skipped, filtered out or left out by a test selection did not run, so their checks must not be reported. A wrong report marks a task as verified although nothing tested it.

phase marks the reported checks as verified only when `test_cmd` exits 0 and `HEAD` is still the commit the run started on. When `test_cmd` fails, the reported checks do not run and stay pending. When it passes only through an accepted [baseline](#baseline), or `HEAD` changed during the run, nothing counts as covered and every check runs. IDs that are not pending in this run are ignored with a warning.

For example, a `test.ps1` set as `test_cmd = "pwsh -NoProfile -File test.ps1"`:

```powershell
cargo test --test api --test parser
if ($LASTEXITCODE) { exit $LASTEXITCODE }

# Only the checks whose tests the line above ran.
$ran = 'cargo test --test api', 'cargo test --test parser'
Get-Content $env:PHASE_TASK_CHECKS_PATH | ForEach-Object {
    $check = $_ | ConvertFrom-Json
    if ($check.verify -in $ran) { Add-Content $env:PHASE_COVERED_CHECKS_PATH $check.task }
}
```

### Timed-out checks

A deferred check that times out is reported as timed out, not as failed, and gets one second try right after the other checks. When it passes then, it counts as passed. When it does not, the task stays given back; if it is slow by nature, raise `verify_timeout_seconds` in `todo.toml`.

### Test stages

A one-minute fmt or typecheck failure should not wait behind half an hour of browser suites and deferred task checks (GitHub #27). `[[test_stages]]` tables in `phase.toml` name quick commands that `phase run test` runs first (DEC-064):

```toml
test_cmd = "scripts/test-all.cmd"   # the long suites: component and browser tests

[[test_stages]]
name = "quick"
cmd = "cargo fmt --check && cargo clippy --all-targets -- -D warnings && npm run typecheck && npm run lint"
```

- The stages run one after another, in the order written. There is no parallel mode: the tests of some projects break under load (GitHub #22).
- Each stage gets the same environment as `test_cmd` (see [Variables for test_cmd](#variables-for-test_cmd)), plus `PHASE_STAGE` set to its name.
- The first stage that fails stops the run: the later stages, `test_cmd`, the given-back retry and the deferred task checks do not run. The run is recorded as failed like a failing `test_cmd` (no stamp, a run record, the rerun warning), and the error names the stage and its exit code.
- When every stage passes, `phase run test` goes on as without stages: `test_cmd`, the given-back retry, then the deferred task checks.
- `PHASE-STEP` lines a stage prints are steps of the run, so `PHASE_RERUN_STEPS` names a failed stage step in the next run.
- `phase run test` prints a line before each stage and `stage <name>: passed|failed in <duration>` after it. With `--json`, `data.stages` lists `{name, cmd, passed, exit_code, seconds}` per stage that ran (an empty list without stages).
- Adding, removing, renaming or changing a stage loosens the rules, so it is accepted with `phase config accept --reason ..`, as for `test_cmd`.

### Step results

A test command reports each step on stdout or stderr, one line per step:

```text
PHASE-STEP <name> <ok|failed|skipped> <seconds>
```

The marker must be the first word of the line. The name has no whitespace, and the seconds are a non-negative decimal such as `3` or `0.25`. Every other line is ignored, malformed step lines included, so a command that prints no step lines simply reports no steps. A name printed twice keeps its last result. For example:

```text
PHASE-STEP unit ok 12.4
PHASE-STEP integration failed 3.1
PHASE-STEP lint skipped 0
```

### Variables for test_cmd

`phase run test` sets these variables for `test_cmd` (T-166, T-168). The changed-file lists come from the cycle's start commit, and paths matched by `clean_ignore` (such as `TODO.md` and `DOSSIER/`) are left out.

| Variable | Value |
| --- | --- |
| `PHASE_CHANGED_FILES` | The files changed since the cycle's start commit, separated by spaces. Empty when the list is longer than 8000 characters. |
| `PHASE_CHANGED_FILES_PATH` | A file under the phase state folder that lists the same files, one per line. It always lists every path. |
| `PHASE_CHANGED_FILES_TRUNCATED` | `1` when the list was too long for `PHASE_CHANGED_FILES`. Not set otherwise. |
| `PHASE_CHANGED_SINCE_LAST_RUN` | The files changed since the last `phase run test`, separated by spaces. With no earlier run, the same list as `PHASE_CHANGED_FILES`. |
| `PHASE_CHANGED_SINCE_LAST_RUN_PATH` | The file that lists them, one per line. |
| `PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED` | `1` when the list was too long for `PHASE_CHANGED_SINCE_LAST_RUN`. Not set otherwise. |
| `PHASE_CHANGED_SINCE` | The SHA of the last `phase run test`. Set only when there is an earlier run. |
| `PHASE_RERUN_STEPS` | The names of the failed steps of the last `phase run test`, separated by commas. Empty when there are none; always set. |
| `PHASE_RETRY_ALONE` | `1` in the [repeat of failed steps](#failed-steps-run-once-more) only. Not set otherwise. |
| `PHASE_RUN_STARTED_AT` | In the [repeat of failed steps](#failed-steps-run-once-more) only, the UTC time (RFC 3339) at which this `phase run test` began. `phase test-changed` uses it to skip units that always run and already passed earlier in this run. Not set otherwise. |
| `PHASE_TASK_CHECKS_PATH` | A file that lists the pending task checks of this run, one JSON object (`task`, `verify`) per line (see [Task checks covered by test_cmd](#task-checks-covered-by-test_cmd)). |
| `PHASE_COVERED_CHECKS_PATH` | An empty file where `test_cmd` appends the IDs of the tasks whose check it covered, one per line. |
| `PHASE_TEST_SELECTION_PATH` | Path of a new, empty file created by `phase run test`; every `phase test-changed` call that runs tests appends one JSON line (mark) to it so `phase run test` knows what really ran. `phase test-changed` does not pass this variable on to the tests it starts (T-334, T-342). |
| `PHASE_TEST_ALL` | Set to `1` by `phase run test --all` for the test stages and `test_cmd` (unset otherwise), so `phase test-changed` runs every test unit. `phase test-changed` does not pass this variable on to the tests it starts (T-336, T-342). |

On Windows, `cmd.exe` treats a variable set to an empty value as not defined, so test an empty list with `if defined PHASE_RERUN_STEPS` rather than `%PHASE_RERUN_STEPS%`.

### Warnings

`phase run test` warns about three things. The warnings appear in the human report, in `data.warnings` and in the journal, and they never change the outcome (T-167):

- A rerun after a failed run that repeats steps which passed in that run. The warning names up to ten of them and the time they took, and points to `PHASE_RERUN_STEPS` and `PHASE_CHANGED_SINCE`, which let `test_cmd` skip them.
- A run more than 20% longer, and at least a minute longer, than the run before.
- A run longer than `max_test_minutes`.

A test that runs far longer than usual is named while the run goes on: it has run at least 2 minutes and more than 3 times its usual time, or 5 minutes when its usual time is not known. The warning reads `warning: <test> has run for 4 min, usually 40 s. It may hang; phase does not stop it.` A call that runs several tests at once is named `<first test> and N more`. With the tracer off (`[test_select] tracer = "off"`), a Rust test call is not watched, because it also builds. phase never stops a test; `phase queue` shows it as `slow: ...`.

### Baseline

When the target branch already fails some tests, TEST could never pass for reasons the cycle did not cause. A baseline separates those failures from new ones (GitHub #5):

1. `phase baseline` runs in CODE or TEST. It checks out the cycle's start commit in a temporary detached worktree, runs `test_cmd` there, reads its steps and records the failing ones as a proposed baseline. The temporary worktree is removed afterwards. `test_cmd` must print `PHASE-STEP` lines, because a baseline cannot name failures it does not see.
2. The orchestrator runs `phase baseline accept --reason "<why>"` (see [Commands that loosen a rule](#commands-that-loosen-a-rule)). A dispatched worker never runs it: `phase` refuses the command in a worktree that `phase dispatch` made.
3. Once it is accepted, `phase run test` passes when the command exits non-zero, reports at least one failed step, and every failed step is in the baseline. It still names every new failure, and TEST stays open while there is one. A proposed baseline that is not accepted excuses nothing.
4. `phase status` shows a Baseline block: the start commit, whether it was accepted, and the failing steps (ten names at most).

A baseline belongs to one cycle (DEC-042). Recording again makes a new proposal, which must be accepted again.

## Machine queue

Heavy commands and `LIVE_TEST` phases of all repositories on one PC coordinate through a machine-wide queue (DEC-083): the Compute lane lets up to four projects share the CPU when the PC has room, and the Live lane lets only one project at a time use the monitor, mouse and keyboard. There are two lanes:

| Lane | What takes turns |
| --- | --- |
| Compute | `phase run test`, `phase run build`, `phase run probe`, `phase baseline`, `phase test-changed` (up to four projects at once when the PC has room; `phase run test --alone` and `phase baseline` run without a neighbour) |
| Live | The whole `LIVE_TEST` phase of one project: `phase advance` from `BUILD` into `LIVE_TEST`, `phase run live-check`, and hands-on testing (one project at a time) |

The Compute lane has four seats. A further run starts beside the running ones only when all of these hold:

- it is first in line (see **Order**);
- it belongs to another repository than all of them (a linked worktree of the same repository waits);
- neither it nor any of them asked to be alone (`phase run test --alone` and `phase baseline` always run without a neighbour);
- each of them has run for at least 15 seconds, so that its load shows;
- the average CPU use of the whole PC over the last 15 seconds is at most 50%; and
- the free memory covers the usual peak of the waiting run, what all running ones together still need up to their usual peaks (the sum of their peaks minus the free memory that is gone since the earliest of them started), and 2 GB spare (4 GB count for a run without a known peak).

Anything unknown means wait. When the PC is busy, the waiting run waits in line and prints why (`Waiting for ... Waiting because ...`); when it starts beside another run, it prints `Running beside <project> (<target>).` with every neighbour.

`phase test-changed` with nothing to run does not wait in the queue: when no unit is selected and every list of test files is current, it ends at once. `--all` and `--audit` always take their turn.

A project takes the screen when `phase advance` enters `LIVE_TEST` and keeps it through `phase run live-check` and hands-on testing, until it reaches `DONE`, goes back to `CODE` (`phase back`) or is switched `OFF` (`phase off`). Waiting projects stay in `BUILD` and advance by themselves when the screen is free, in line order. The project that has the screen never waits behind others for its own `phase run live-check`.

The lanes are independent: one project in `LIVE_TEST` may run beside up to four tests or builds of other projects. `CODE` work never waits. There is no background service and nothing to set in `phase.toml`.

- **Order**: each lane is sorted by priority level, 0 first and 5 last (the default), and by arrival within a level. `--priority 0-5` (on `run`, `test-changed`, `baseline` and `advance`) sets the level; use it only when it is necessary. A running command is never stopped for a more urgent one. An older phase in line (it writes no level, before 2.6.0) makes everybody go by arrival, because with both orders at once two runs could wait for each other for ever. A waiting run or `phase advance` starts by itself and prints `Waiting for <project> ...; N ahead of you.`
- **CPU priority**: all compute runs and their child processes keep the same below-normal Windows priority, so Windows shares the cores by itself and no idle core is reserved. Land checks of `phase land`, which are not queued, also run at below-normal priority so several can run at once.
- **`--alone`**: `phase run test --alone` waits until no other compute run is active and keeps the other seats closed while the test runs. A shared run is recorded on all sides; a failed shared `phase run test` stays a failure, names its neighbours, and suggests `phase run test --alone` in case the failure looks like a timeout. Do not use `--alone` by default.
- **No time limit**: holding the screen has no time limit. `phase queue` shows who has the screen, all active compute seats, and who waits in both lanes with the first compute waiter's reason (`--json` too; works in any folder). The orchestrator can free the screen at any time with `phase queue free-screen --reason "<why>"`.
- **Start and end times**: `phase queue` and the waiting run show when a waiter is expected to start and to end (`starts in about`, `ends in about`), and how long a running command has left (`about <time> left`), when that is known. For `phase run test` the times come from the recorded time of each test that `phase test-changed` selects, corrected by how the last runs compared with their estimate; test stages and deferred task checks of `phase run test` come on top. The other commands use the duration of the last run of the same target. A start is known only from the end before it: the first waiter starts when the running commands are expected to end, and each further one when the waiter before it is. Nothing is shown when a time is not known: a running command with no known end or past its expected end, a waiter with no usual time, or a run that waits for memory or CPU. LIVE_TEST has no known end: a project that has the screen shows no end, and a run behind it shows no start or end. A `build`, `baseline` or `live-check` that has run at least 2 minutes and more than 3 times its usual time is marked `far longer than usual, it may hang`; without a usual time it is not marked.
- **Screen and neighbour in `phase status`**: `phase status` names every neighbour when this repository's compute run is shared. A project in `LIVE_TEST` that does not have the screen (for example after `phase queue free-screen`) is told so in the `Queue:` line, with who has it: do not test by hand; `phase run live-check` takes the screen when it is free. `data.queue.has_screen` says the same in JSON.
- **`--no-wait`**: on `advance`, `run`, `baseline` and `test-changed`, exit with code 3 (lock busy) instead of waiting (on `advance`, only `BUILD -> LIVE_TEST` waits).
- **Where**: the queue folder is `%LOCALAPPDATA%\phase\queue`.
- **Crashes**: running commands hold their seat by OS file lock, so a crashed or killed command frees it at once. The screen claim is a small record checked against the holder's own phase state, so it never stays stale after the holder reaches `DONE`, goes back to `CODE`, or switches `OFF`. If the queue folder cannot be used, the command runs without the queue and prints a warning.

Agents start compute runs and `phase advance` from `BUILD` in the background, because waiting for another project's live test can take hours and outlast a tool call. A waiting run or `phase advance` that is killed and restarted loses its place. While a cycle runs, `phase guard` refuses a shell command that sets `PHASE_QUEUE_DIR` or `PHASE_QUEUE_TOKEN`.

### Limits

- Only commands started through phase are queued. A direct `cargo test` or `cargo build`, the `cargo check` that workers run in CODE, and any work outside a cycle that does not go through these commands are not queued.
- The lower priority helps the CPU only. It does not reduce disk load.
- Every project on the PC must use a phase 1.5.0 or newer binary to share the compute lane (1.1.0 or newer to share the screen, 1.0.0 or newer for the compute lane).
- Every project on the PC needs phase 1.12.0 or newer to use the third and fourth compute seat. An older one knows only two seats and waits for the runs in seats 3 and 4.
- Every project on the PC needs phase 2.6.0 or newer for `--priority` to work: an older one writes no level, and while its run is in line everybody goes by arrival.

## Test selection

`phase test-changed` runs a test unit only when something its last passing run observed has changed. On Windows each unit runs in its own process tree under phase's built-in tracer (Microsoft Detours, MIT, vendored; DEC-045). The tracer records every file the tree opened, every folder it listed, every path it looked up while it was missing, the sources a Rust test binary was compiled from, the environment and the toolchain. A test that runs other programs (ruff, pyright, `python -m`) or reads files by computed paths is covered too, because the tracer follows child processes. The choice is a deterministic function of those observations, the git blob ids of the checkout and each language's import graph: no LLM and no coverage data (DEC-043, DEC-044). It supports Rust, Python, JS/TS and Dart/Flutter, and one repository may mix them.

The tracer is Windows only for now. On other systems, and with `[test_select] tracer = "off"`, every unit runs, and the run prints `warning: no tracer (<reason>): every unit runs`. There is no static-only guess.

Not covered: the tracer sees the file accesses of the test's own process tree. It does not see the network, the clock, randomness, or processes outside that tree, such as a database server the test connects to. A test that depends on those is flaky rather than changed: it can pass or fail on the same inputs, and no selection can tell that apart.

### Enforcing `phase test-changed`

Tests are chosen by `phase test-changed`. Never write your own selection and never set a whole-suite `test_cmd`. Under `[test_select] enforce = true` (the default, DEC-079), every supported stack (Rust, Python, JS/TS, Dart/Flutter) with tests in the repository must run through `phase test-changed`, unless a `[[test_select.exception]]` for it was accepted with `phase config accept --reason ..`.

- **When `phase start` refuses**: `phase start` refuses if neither `test_cmd` nor a `[[test_stages]]` command starts `phase test-changed` (or starts it only with `--all` or `--audit`), or if an exception for a stack with tests has expired. Even the first `phase.toml` of a repository refuses `phase start` until `phase config accept --reason ..` runs when it sets `enforce = false` or defines a `[[test_select.exception]]` (T-341).
- **When `phase run test` refuses**: before running, `phase run test` refuses if the commands visibly do not use `phase test-changed` for a non-excepted stack with tests. After the tests pass, it judges what really ran from the marks `phase test-changed` wrote to `PHASE_TEST_SELECTION_PATH`: a passing run gets no test stamp if any non-excepted stack with tests had no `phase test-changed` run, or ran only with `--all` or `--audit`.
- **How a script is judged**: `phase` inspects `test_cmd` and `[[test_stages]]` for a `phase test-changed` call. If a command names a script file inside the repository (up to 1 MiB, in any language—shell, `.cmd`/`.bat`, `.ps1`, Python or JS), `phase` reads the script, strips comments and checks for a `phase test-changed` call there too (`--dry-run` and `--explain` do not count). Regardless of what the script text looks like, `phase run test` ultimately decides from the marks written to `PHASE_TEST_SELECTION_PATH` during the run.
- **Exceptions**: a stack that cannot use `phase test-changed` can be left out with a `[[test_select.exception]]` table naming `stack`, a non-empty `reason` and `until` (a phase version such as `"1.11.0"` or a date `"2027-01-31"`). Only one exception per stack is allowed, and it must be accepted with `phase config accept --reason ..`. Once `until` is reached, `phase start` refuses until the exception is removed or a later `until` is accepted. `phase test-changed` leaves excepted stacks out and prints which ones it left out.
- **`enforce`**: `[test_select] enforce = true` by default. Setting `enforce = false` turns the rule off and requires `phase config accept --reason ..` (including on a repository's first `phase.toml`).
- **Running every test (`phase run test --all`)**: `phase run test --all` (usable with `--alone`) sets `PHASE_TEST_ALL=1` for test stages and `test_cmd`, so `phase test-changed` runs every test unit directly and through scripts. In a cycle, `phase run test --all` needs `--reason` (it is recorded in the journal); in DONE and OFF it needs none. A `--all` run can stamp `HEAD`, while still refusing direct `--all`/`--audit` in `test_cmd`, `--audit` marks and missing stacks.
- **Status, history and the audit hint**: `phase status` shows how many tests were picked and skipped in the latest test run (per stack when several), open `[[test_select.exception]]` entries with their expiry, and the last `phase test-changed --audit` with how many cycles finished since. In DONE and OFF, once ten or more finished cycles have passed without an audit or since the last one, `phase status` hints to run `phase test-changed --audit`. `phase history` shows test selection shares per cycle in list view and per run in detail view, with `--all` runs marked.
- **A running cycle keeps its old rules**: the active rule and held exceptions are frozen at `phase start`. An exception that held when the cycle started stays in force until the cycle ends, and a cycle started under older rules finishes under them.

**Moving an existing project:**

1. Move lint and format commands out of `test_cmd` into `[[test_stages]]`.
2. Set `test_cmd = "phase test-changed"`.
3. Run `phase test-changed --all` once in DONE, from the same kind of shell the cycles use (Git Bash and PowerShell have a different `PATH`, so a change between them runs every test again).
4. Compare the number of tests that ran with the number the old way ran (`cargo test`, `vitest list`, `pytest --collect-only`). Fewer means that a test was left out.
5. Run `phase test-changed --audit` once.
6. Run `phase config accept --reason ..`.

### The rule

A test unit is one independently runnable group of tests: a Rust test target, binary, example, bench, doc test, unit-test module or rest unit, or one Python, JS/TS or Dart test file. A unit runs when one of these holds:

- it has no pass record, because it never passed or failed the last time it ran (`new`, `failed last run`); a unit that never ran is judged by [the first run](#the-first-run) below;
- its last pass was not traced, or its trace could not be trusted (`always runs: <reason>`); it runs, and the rules below apply from its next traced pass;
- the toolchain line of its project changed, such as the output of `rustc -V`, `python --version`, `node --version` or the Dart or Flutter version (`toolchain changed`);
- the environment changed (`environment changed: <vars>`): every variable of the run except phase's own `PHASE_*` run variables, session, terminal and agent variables, and any variables matched by `[test_select] ignore_env`, which are taken out of the test runs and do not count (among them what the shell that starts phase sets: `SHELL`, `EXEPATH`, `MSYSTEM`, `PLINK_PROTOCOL`, `TERM`, `COLORTERM`, `GIT_ASKPASS`, `SSH_ASKPASS`, `GCM_INTERACTIVE`, `GIT_TERMINAL_PROMPT`, `POWERSHELL_*` and `!EXITCODE`, and `HOME` when it is the same folder as `USERPROFILE`; a changed `PATH` counts only for a unit for which a program or file it looked for there is another one now, or when that is not certain, see [a search through `PATH`](#search-through-path) (DEC-102)); the reason names the variables that changed (up to five before `and N more`, T-340);
- something it observed changed (`changed: <paths>`): a file it opened or wrote, a folder it listed, a path it looked for while missing, or a static dependency of its graph.

Otherwise the unit is skipped (`unchanged since it passed at <sha>`). Repository files are compared by git blob id, so a rebase or a revert that leaves the content as it was gives the same answer. A skipped unit still prints `PHASE-STEP <id> skipped 0`, so `phase run test` sees every unit.

### Which tests have a unit

Every test that the project's own runner would run belongs to a unit. When `phase` cannot tell, the run says so.

| Rust unit | What it runs |
| --- | --- |
| `rust:<pkg>:lib:<module::path>` | The unit tests of one library module that the source text shows |
| `rust:<pkg>:lib` | The rest unit: every other unit test of the library. Each library with `test = true` has it |
| `rust:<pkg>:bin:<name>` | A program with `test = true` |
| `rust:<pkg>:example:<name>` | An example with `test = true` |
| `rust:<pkg>:bench:<name>` | A bench with `test = true` |
| `rust:<pkg>:test:<name>` | An integration test target |
| `rust:<pkg>:doc` | The doc tests of the library |

As with `cargo test`, a target whose `required-features` are not all switched on gets no unit. Features count as cargo counts them: the default features, `[test_select] rust_args`, and features that a dependency turns on, such as a dev-dependency of a crate on itself, and in a workspace the features that other members turn on, as with `cargo test --workspace`. A feature written as `dep/feature` counts as switched on. `--all`, `--audit` and `--dry-run` print `Left out, because a required feature is off: ...` with the targets, and `--json` always lists them in `left_out_targets`. The same reports print `Built with features that the workspace turns on: ...`, and `--json` lists them in `workspace_features`. A source file of a member package that no target reaches (such as a module a macro declares) counts for every unit of the project that has no trace yet. When the names of the rest unit do not fit on one command line, it runs the whole test program, so a test may run twice but none is left out.

**Asking the runner.** A config can make any file a test file, so `phase` asks the project's own runner:

| Stack | Command |
| --- | --- |
| Vitest | `vitest list --filesOnly --json` |
| Jest | `jest --listTests --json` |
| pytest | `<python_runner> -p no:cacheprovider --collect-only --verbosity=-1` |

A run asks always with `--all` and `--audit`; `--dry-run` and `--explain` never ask. Any other run asks only when something changed since the last answer:

- Vitest and Jest: the file names, the configs, the lock files or the toolchain.
- pytest: the file names, the configs, `conftest.py`, the lock or requirements files, the toolchain, or a document that may hold doctests (`--doctest-glob`, by default `test*.txt`). With a doctest option configured, also the content of any `.py` file.

pytest is asked only in a project that shows its use of pytest (a test file, `conftest.py`, a `test*.txt` document, a pytest config or a manifest that names pytest), or when `python_runner` is set. A `js_runner` that is a script of your own must pass on `list --filesOnly --json` (Vitest) or `--listTests --json` (Jest), otherwise every run warns that the runner cannot list. `npx` may not install a runner only to ask it. Without asking, `--dry-run` and `--explain` use the last answer and say when it is out of date. Every listed file without a unit gets one, unless git does not list it or `[test_select] ignore` matches it; the run names those files.

Two messages tell what `phase` could not see:

- `rust:<pkg>:lib also runs N tests in modules that phase does not see in the source: ...`: these tests ran, in the rest unit.
- `warning: the runner of <project> cannot list its test files, so a test file whose name phase does not know may be left out: <reason>`: `--all` and `--audit` then also say `It is not proven that every test file was found`. The next run asks again.

**A new Python test file.** pytest and the import system list the folders on the way to a test file. Such a folder, listed only by the pytest process, is compared without the names of other test files, so adding a test file runs that file and not every Python test. It still counts as a whole when the test's own code could look into a folder (`listdir`, `glob` and similar words), when the code names the new file, or when another program searched the folder for a pattern that the name matches. Code that lists a folder in a way phase does not recognise, such as `shutil.copytree`, is not seen; `--audit` shows it.

**`node:test` files.** Without a `js_runner`, a file that imports `node:test` runs alone with `node --test <file>` and its exit code decides, also when its name has brackets (`[id].test.mjs`). A missing Vitest or Jest is one error that names the runner, the project and `js_runner`, not a failure of every file.

### The first run

A repository with no pass history would select every unit on its first run, the whole suite with its old known failures (DEC-054). So a unit without a pass record that did not fail its last run is judged by what changed, not selected unconditionally:

- The base is the start commit of the running cycle. With no cycle running it is the merge-base of `HEAD` and the `target_branch`; on the target branch itself, or when git cannot work out a base, there is none and every such unit runs as `new`.
- The change set is every path that changed between the base and the working tree: committed changes plus uncommitted, staged and untracked files.
- The unit runs (`new, changed since <sha>`) when one of its static import-graph inputs is in the change set: the files its language's graph resolves for it, its own test file, and its project's manifest, lock and config files. A unit that depends on its whole project (an import phase cannot resolve) runs when any non-ignored file of the project changed.
- Otherwise it is skipped (`no history, unchanged since <sha>`) and gets no pass record. A unit that runs gets the normal record, with its trace, and from then on its own record decides, as in the rule above.
- A unit that failed its last run always runs. `--all` still selects every unit.

`--dry-run` and the run summary add a line `N without history: X selected (changed since <sha>), Y skipped (unchanged)`; the JSON `data` carries `no_history` with `base`, `selected` and `skipped`. Without a working tracer every unit runs, as before.

Known gap: before a unit has a pass record only its import graph is known. A test that reaches files without importing them (like a `ruff` run over `src`) runs on the first run only once one of its own inputs changes; after its first pass its trace covers what it really touched.

### What counts as an input

With a working tracer, a unit's inputs are what its last passing run observed:

1. **Files it opened**: every file its process tree read, executed or opened for any access: the test's own files, the programs it started and the data they read. A fixture, a data file or a file of unknown kind is an input of the unit that reads it, and of no other.
2. **Folders it listed**: each folder whose entries were listed. Its digest is the sorted entry names, without `__pycache__` and without git-ignored entries.
3. **Paths it looked for while missing**: a path that was looked up and did not exist. The unit reruns when the path appears.
4. **Files it wrote**: outputs, not inputs. Logs, locks and caches that a test (or any test) rewrites on every run do not make it rerun; the written paths are kept for clash detection. The unit's own test file and, for Rust, its executable and compile inputs stay inputs even when the run writes them.
5. **Compile-time inputs of Rust**: for a Rust test binary, the sources listed in the compiler's dep-info, with the executable and the manifests. A compiled binary reads no source file itself, so these are added to its observations. The files and folders that a local build script names with `rerun-if-changed` are inputs of every unit built with its package; a script that names none depends on every file of its package. Cargo's settings files (`.cargo/config.toml` and `config` up to the root, `CARGO_HOME`, `--config`, `include`) are inputs too. Every Rust unit runs once after the update to 1.14.0.

   What cargo built is judged by its sources, not by its content: the programs, libraries, `.d` and `.pdb` files and `OUT_DIR` that cargo reports are outputs, and a test that opened one gets the inputs of its build (DEC-086). So a missing target folder or a new worktree selects no test by itself. A test's own data and programs that cargo did not report still count by content. After the builds, a unit selected because of a change is skipped when its program (without time stamps), how it starts and everything it observed are as at its last pass (DEC-090); `--audit` runs it and `--all` runs it too.
6. **Static dependencies**: the files its language graph resolves for it (see [Per-language graphs](#per-language-graphs)).
7. **Environment and toolchain**: see [The rule](#the-rule).

Python's `.pyc` reads count as reads of their source files, and other `__pycache__` paths are dropped. Paths under the system temp folder and the git folder are dropped. A git-ignored or outside file is compared by size and modification time first and by a SHA-256 of its content when those differ, so a file rewritten with the same content does not count as changed (files above 64 MiB are compared by size and time only). A path that cannot be placed (named in the reason, such as `unresolved path: NtCreateFile ...`), or a child process the tracer could not follow (the reason names the program), makes the trace untraceable, and the unit then always runs.

<a id="search-through-path"></a>**A search through `PATH`.** A search of a folder with a pattern, such as `cmd` looking for `pnpm.*`, depends only on the names that match it. So does `where.exe` with plain names, which Flutter uses, although it lists whole folders. Installing another program into that folder selects no test; adding `pnpm.cmd` to an earlier `PATH` folder selects the units that start pnpm. A changed `PATH` is judged the same way: another terminal with other folders selects only the units that would find another file (`environment changed: PATH finds another pnpm.*`). A test that checks the text of `PATH` itself does not run again for that. The reason names the pattern (`abs:C:\tools (pnpm.*)`). A folder on the network counts whole.

**Programs ended at once.** A program that a test starts and ends before it ran its first own instruction observed only its program file, so the test stays traceable. It stays untraceable when the program still runs at the end, its exit code is unknown, or it ended with a Windows error `0xC...`.

**Reused process ids.** Windows gives the id of an ended process away again. The tracer tells such processes apart by their creation time, so a shared call is still split per test file.

**Not inputs (DEC-082).** These say when something ran or name a device, and hold nothing a test depends on: phase's queue folder (`PHASE_QUEUE_DIR`, else `%LOCALAPPDATA%\phase\queue`), Dart's two telemetry files `dart-flutter-telemetry-session.json` and `dart-flutter-telemetry.log` in `%APPDATA%\.dart-tool`, npm's log folder `_logs` next to its cache `_cacache`, the files `.global-cache*` in which Cargo notes when it last used a package and its empty lock files `.package-cache` and `.package-cache-mutate`, the folders `index`, `cache` and `src` of Cargo's `registry` (which packages a test gets is fixed by `Cargo.lock`), PowerShell's start-up profiles `StartupProfileData-*`, Cargo's `.rustc_info.json` in a target folder, the Windows device `\Device\DfsClient`, and `PhysicalDrive<n>` or the interface path of a volume (`\\?\STORAGE#Volume#…#{53f5630d-…}`) opened without access to its data (a question for its properties). A path below the DFS device, a UNC path, a path below a volume and a raw read of a disk or volume still count.

**Git Bash.** The tracer follows Git Bash and what it starts: subshells, pipelines, forks and git hooks. A 32-bit program that starts bash still loses it; the unit then always runs and the reason names the program.

**Doc units.** A Rust doc unit that ran 0 doc tests is skipped until a file of its workspace or of a local package it uses, its environment or its toolchain changes. It runs every time when a doc test ran, the number of tests is unknown, its dependencies cannot be narrowed down, or a local package it uses has a build script.

Two or more selected doc units of a workspace run in one `cargo test --workspace --doc --no-fail-fast`, so a shared crate is not compiled again for each package. The call also runs the doc tests of packages that are not selected. Each unit still gets its own result, its own number of doc tests and an equal share of the time. When the output leaves a result open (such as after a compiler error, which keeps cargo from running any doc test), one line says so and the units run again, one `cargo test -p <package> --doc` each. They run that way from the start when two libraries of the workspace have the same crate name, a package lies outside the workspace folder, or `rust_args` contain `--quiet`.

Console host processes (`conhost.exe`) that Windows adds for console children are not followed and need not be. A process that is killed keeps what it logged, because every access is logged before the call returns to the program.

pytest runs with `-p no:cacheprovider`, so per-file runs do not read each other's `.pytest_cache`. A run of named test files also loads the small plugin `phase_pytest`, which ignores the files next to them and above them before pytest looks at them; `conftest.py` files are still loaded, and tests see the same `sys.path` and `PYTHONPATH` as without it. A pytest that cannot load it runs as before. Rust units get the same `CARGO_*` variables as under `cargo test`, `CARGO_BIN_EXE_<name>` included, and the `cargo::rustc-env` variables of their own package's build script. They also start as under `cargo test`: through the runner of cargo's settings (`target.<triple>.runner`), with the variables of the `[env]` table (which never replace a variable cargo sets) and the library folders of the build in front of `PATH`. A runner under a `cfg` key, settings that cannot be read or several targets give one warning per project, and those units run through `cargo test`.

**Shared Flutter calls (DEC-078).** Under the tracer, the selected test files of a Flutter package share one `flutter test` call (split into multiple calls only if the command line would be too long), so start and compile time are paid once while each file still gets its own result, trace and pass record. The tracer matches each `flutter_tester` process to the test file it runs (from the `listener.dart` beside its argument): what that process and its children observed belongs to that file, while what the shared tool and compiler processes observed belongs to every file of the call, except the repository's Dart sources, which belong to a file by its import graph. When a file cannot be matched to its process, every file of the call gets what the call observed as a fallback, so no needed test is ever skipped. The Dart sources are still divided by imports, except those that a test program read while it ran; when the test programs are unknown, no Dart source is left out. A file that fails in the shared call runs again alone; a file marked serial or an integration test under `integration_test/` never joins a shared call. Two calls of one package never run at the same time; units of other stacks and other packages still run in parallel. Plain `dart test` packages (without Flutter) run all files in one process, so they stay one traced run per file, and every Dart source that the run read is an input. Set `[test_select] dart_batch = false` to trace every Flutter test file in its own call instead.

**Shared Vitest calls (DEC-084).** Under the tracer, the selected Vitest files of a project share one `vitest` call (split into several only if the command line would be too long), and each file still gets its own result, trace and pass record. A reporter of phase writes which modules Vitest loaded and what they import, and each worker process reads a copy of every module it runs. So a file gets what its own worker observed and the sources that its worker read or that its modules import. What the main process observed belongs to every file, except the sources that were divided this way; a module loaded for all, such as one of `globalSetup`, and the Vitest config count for every file. Files run in calls of their own, with one warning per reason, when Vitest runs them in browser mode, in threads (any pool but `forks`), with `isolate: false`, with `viteModuleRunner: false` or as type tests, and so do all files of a call that cannot be split. A file that fails in the shared call runs again alone. No other call of the project runs beside a shared one. The shared call needs Vitest 4 or newer; older versions and Jest use one call per file. A project with its own `js_runner` also keeps one call per file unless `vitest_batch = true` is set. `[test_select] vitest_batch = false` switches the shared call off.

A unit that fails under the tracer is retried alone under the tracer, then alone without it. One that fails only under the tracer is recorded as `fails only under the tracer` and always runs. Later runs start it once, untraced, beside the other units. It is tried under the tracer again with `--all` and `--audit`, after a phase update and when its own test file changed (for Rust `tests/<name>.rs`, else the test executable), and only then does the warning appear. Two units whose traces clash (one wrote a path that the other opened, listed or looked up) are marked to run one at a time, and the run names every clashing path: `warning: 9 units run one at a time from now on: they all write <path> (they also share: <path2>, <path3> and 1 more) (if that disturbs no test, add the files to [test_select] shared_files)`. The part in the second bracket is left out when there is no other path, and at most four paths are named, most units first. Paths that `ignore` or `shared_files` matches, the `.lock` file of a Python environment, the package cache of uv, the NVIDIA driver's `C:/ProgramData/NVIDIA Corporation/Drs`, `debug.log` in a `ms-playwright` browser folder, cargo's own lock files (`.cargo-lock`, `.cargo-build-lock`, `.cargo-artifact-lock`), the `.d` files in a folder with one of them or in one of the two folders above it, and what Vite writes below `node_modules/.vite` except its `deps` folders never count. `--dry-run`, `--explain` and `--json` (`one_at_a_time`) name the first clashing path that still counts for a marked unit, and the JSON key `clashes` lists every clashing path with the number of units that share it, most units first. A mark whose paths no longer count is lifted when the unit next runs.

A Vitest file marked while it ran in a call of its own joins the shared call on its next run. Its mark is lifted when it passes there and its own processes did not use the marked path; otherwise it stays marked, and the run warns with `warning: N Vitest files run one at a time and not in the shared call: they use <path>`.

**A unit that cannot be started.** When Windows cannot start the command of a unit (such as a command line that is too long), that unit fails with the error and the run goes on; a shared call that cannot be started is tried again one unit at a time. Any other error ends the run with exit code 1: passes are kept, and the last lines say how many selected units have no result (`units_without_result` in `--json`).

The `*.md` files and the `clean_ignore` paths (`TODO.md`, `TODO-archive.md`, `DOSSIER/`) are not excluded from observation: a unit that reads one reruns when it changes, like any other file.

### Per-language graphs

The graph names the files each unit imports statically. They are the static dependencies of input 6 above, and `--explain` reports them as `static import`. The last column says when the graph gives up: it then names no files for that unit, and what the trace observed decides alone.

| Stack | Test units | Followed by the graph | Gives up (names no files) when |
| --- | --- | --- | --- |
| Rust | Integration test targets, binaries, examples, benches, doc tests, library unit-test modules and the rest unit of each library, found with `cargo metadata` (nothing is built) | The module tree of each target, `mod` and path references, and literal `include!`, `include_str!` and `include_bytes!` paths | An `include*!` argument is not a literal, `#[ctor]`, `inventory::` or `linkme` is used, or a file cannot be parsed |
| Python | Each pytest test file, and every other file pytest lists | Static imports, the `conftest.py` chain, `pytest_plugins` and dotted module names in string literals | An `import_module` or `__import__` argument is not a literal, `pytest_plugins` is dynamic, or a local package's submodule cannot be found |
| JS/TS | Each `*.test.*` and `*.spec.*` file, every JS/TS file under `__tests__/` and every other file the runner lists | `import`, `export ... from`, `require`, `import()`, `vi.mock` and `jest.mock`, `import.meta.glob`, `new URL(..., import.meta.url)` and `/// <reference path>`, resolved through `tsconfig` paths and `baseUrl`, `package.json` `imports` and workspace packages | A module argument is not a literal, `require` is used as a value, or a bundler or test config defines aliases that a bare import could hit |
| Dart/Flutter | Each `*_test.dart` file under `test/`, and `integration_test/` when `dart_integration_tests = true` | `import`, `export`, `part` and `part of` (including conditional imports and `deferred as`), the `flutter_test_config.dart` chain and `matchesGoldenFile` literals | Nothing: Dart URIs are literal strings, so every one is followed |

A Rust construct that reaches code without naming its file, such as an inherent `impl` of a foreign type, a trait `impl` where neither the trait nor the type is local, `#[macro_export]` or `macro_rules!`, needs no widening under the tracer: the compiler reads that file, and its dep-info lists it as an input (input 5).

### Ignore, global and separate

With the tracer on, `[test_select] ignore` and `global` apply to traced units (DEC-053):

- `global`: a change to a file that matches an entry selects every unit of the project, with the usual `changed: <path>` reason.
- `ignore`: a folder that matches an entry yields no project, so no unit of it is discovered or selected. A path that matches an entry is never an input of a traced unit, and a change to it never selects one, even when the unit read it.
- The built-in ignore list (`*.md` and the `clean_ignore` entries) does not apply to traced units: a unit that read a Markdown file runs when that file changes.
- `separate` only shapes the inputs of a unit without a traced pass. A trace records what a unit really read, so `separate` does not change it.

A unit without a traced pass always runs. Without a tracer every unit runs.

### The pass store

Each unit that passes is recorded in `<git-common-dir>/phase/test-select/passes.json` with its digest, inputs, observations (digested), environment digest, toolchain line, commit and time. The file sits in the shared phase folder, so every worktree of the repository profits from a pass. A unit that fails loses its record and stays selected until it passes. A missing or corrupt file counts as empty, which selects every unit. `--dry-run` and `--explain` never write it.

The store is two files in that folder. `passes.json` holds each path and each digest once, and the units refer to them by number. While a run goes on, finished units are only added to `passes.added.jsonl`, one line per change; both files are read together, so a stopped run keeps its passes. `passes.json` is written again at the end of a run, and during a run when the second file would be larger than a quarter of it. A line that an interrupted write cut off is ignored. A `passes.json` written by an earlier phase version is still read, and the next write replaces it.

Observations of paths that `[test_select] ignore` matches are not stored. The record keeps the entries that left something out: when one of them is removed from `ignore`, the unit runs again (`ignore no longer has <entry>`), because nothing is known about whether those files changed. `--explain` names the entry for such a path.

### Commands

```sh
phase test-changed                                   # run the selected units and record the passes
phase test-changed --dry-run                         # print the selection; run nothing
phase test-changed --explain src/parser.rs a.json    # what each unit observed of these paths; run nothing
phase test-changed --all                             # select every unit, changed or not
phase test-changed --audit                           # run every unit traced; report failures the selection would have skipped
```

- A run prints `PHASE-STEP <unit> ok|failed <seconds>` for each selected unit and `PHASE-STEP <unit> skipped 0` for each skipped one. It exits with 1 when any unit failed.
- When more than 3 units are selected and all have the same reason, an `environment changed` or `toolchain changed` one, `--dry-run` and the start of a run say it once (`All <n> units: <reason>`) and list at most 10 units before `and <n> more`; the JSON keeps the reason of every unit. When `PATH` gained or lost folders since the last pass of such units, the lines `PATH folders added:` and `PATH folders removed:` name up to 5 each, and the JSON of a dry run and of a finished run lists all of them in `data.path_change` (`added`, `removed`).
- `--dry-run` and `--explain` are allowed in every phase. A run that executes tests, `--audit` included, is refused in CODE.
- When a changed file selects every unit of a Dart project and reaches at least one of them only through `flutter_test_config.dart`, `--dry-run` prints a `hint: <file> selects all <n> test units ... via <import chain>` line naming the config file and its import (and `data.hints` in JSON).
- `--explain <path>...` prints, for each path, every unit that has it as an input, whether the unit is selected or skipped and why, and what the unit's last traced pass observed of it: `read it`, `listed its folder`, `looked for it while it was missing`, `compiled it` (Rust), `wrote it` or `static import`. When the stack computes an import path (Dart/Flutter), it also prints the shortest chain (`via a -> b -> c`, including `flutter_test_config.dart`; `import_path` in JSON). Units without a traced pass take the path as a plain input. It then lists the units that always run and why (`no traced pass yet`, `untraceable: <reason>`). A path outside the checkout or on the ignore list is reported as such.
- `--audit` computes the selection, then runs every unit traced and records the results like a normal run. A unit that failed although the selection would have skipped it is printed as `MISSED <unit>`. A selected unit that failed is printed as `failed <unit>  (it was selected)`. Either makes the exit code 1. With no missed unit it prints `audit: no failing unit was outside the selection (<n> selected, <m> skipped)`. It runs every unit, so use it to check a project's selection, not for routine runs. `--audit` conflicts with `--dry-run`, `--explain` and `--all`.
- `--all` selects every unit. Under the default `test_scope = "changed"`, the guard refuses `phase test-changed --all` when an agent runs it in TEST, whatever the presets are (see [Whole-suite test commands](#whole-suite-test-commands)).

**Covered task checks.** `phase test-changed` reports in `PHASE_COVERED_CHECKS_PATH` the pending task checks that its run covered, with no script of your own (DEC-071, DEC-087). A unit counts when it passed in this run or was skipped because nothing changed since its last pass. A check counts also when other tests of the run failed, as long as the units its call names passed. A check is covered only when phase understands all of it: plain calls of `cargo test`, `vitest run`, `jest`, `pytest` or `flutter test` on whole targets or files, joined by `&&` or `;`, after at most one `cd` at the start. Also understood: starters such as `npx`, `pnpm exec`, `uv run` (also with `--extra`) and `python -m`, `pnpm --dir` or `-C`, `vitest --project`, `pytest -q`, `-v` or `-x`, `cargo --manifest-path`, quoted target patterns, a subset of `rust_args` and configured runners that name the program. A check with any other option, a name filter or a target that did not run still runs, and phase names the reason (GitHub #83). A script of your own may report checks the same way.

### `[test_select]`

```toml
[test_select]
enforce = true                    # require phase test-changed for every supported stack with tests (DEC-079); false needs `phase config accept --reason ..`
ignore = ["docs/**/*.txt"]        # see "Ignore, global and separate": never selects a unit; its folders yield no project
shared_files = ["debug.log", "%LOCALAPPDATA%/cache/**"]  # files that tests may write at the same time
ignore_env = ["MY_TOOL_*"]        # extra environment variables (or PREFIX_*) left out of the digest and stripped from test runs (DEC-102)
global = ["codegen/schema.json"]  # see "Ignore, global and separate": a change selects every unit of the project
separate = ["mobile/"]            # see "Ignore, global and separate": shapes only the inputs of untraced units
rust_args = ["--all-features"]    # cargo options passed to every cargo call, one argument per entry
python_roots = ["src"]            # extra Python import roots
python_runner = "uv run pytest"   # command that runs the Python tests (default: uv run pytest with a uv.lock, else python -m pytest)
js_runner = "npx vitest"          # base command of the JS/TS runner (default: detected from the project)
dart_integration_tests = true     # also select integration_test/**/*_test.dart
dart_batch = true                 # run the selected Flutter test files of a package in one traced call (DEC-078); false traces each file alone
vitest_batch = true               # run the selected Vitest files of a project in one traced call (DEC-084); false: one call per file; unset: true, but false with js_runner
tracer = "auto"                   # "auto" traces every run where the system has a tracer; "off" runs every unit untraced
jobs = 8                          # units that run at the same time (default: the number of CPUs; 1 runs them one at a time)

# Optional exception for a stack that cannot use phase test-changed (accepted with `phase config accept --reason ..`):
# [[test_select.exception]]
# stack = "dart"                  # rust, python, js, or dart (one per stack)
# reason = "custom runner"        # why this stack cannot use phase test-changed
# until = "2027-01-31"            # phase version (e.g. "1.11.0") or YYYY-MM-DD date
```

`separate` entries must be repository-relative folders such as `"mobile/"`. An empty entry, or an absolute path or the root itself, is a configuration error. `jobs` must be at least 1.

- **`rust_args`**: passes cargo options (such as `["--all-features"]` or `["--features", "a,b"]`) to every cargo call of `phase test-changed` (`cargo metadata`, `cargo test --no-run` and doc tests; `cargo metadata` gets only the options it accepts: `--features`/`-F`, `--all-features`, `--no-default-features`, `--locked`, `--offline`, `--frozen`), one argument per entry. Refused as a configuration error: empty entries, bare non-option arguments (which cargo would take as a test-name filter), `--` (which would pass arguments to the test binary), options that change which tests run (`-p`, `--package`, `--workspace`, `--all`, `--exclude`, `--lib`, `--bin`, `--bins`, `--test`, `--tests`, `--example`, `--examples`, `--bench`, `--benches`, `--all-targets`, `--doc`, `--no-run`, `--help`, `--version`, `--list`), options that change where phase finds the project or its output (`--message-format`, `--manifest-path`, `--target-dir`), unknown short options (use the long form; only `-F`, `-j`, `-Z`, `-v`, `-q`, `-r` are allowed), and value-taking options (`--features`/`-F`, `--jobs`/`-j`, `--profile`, `--target`, `--config`, `--color`, `--lockfile-path`, `-Z`) missing their value. `rust_args` is folded into the Rust project's toolchain line, so changing it invalidates old Rust pass records and reruns those units as `toolchain changed`. Reducing features—dropping `--all-features` or a named feature, or adding `--no-default-features` without `--all-features`—selects fewer tests and needs `phase config accept --reason ..`; adding features or changing other options is neutral.
- **`shared_files`**: patterns of files that tests may write at the same time without disturbing each other. A pattern matches a path of the repository as `ignore` does; one that starts with a drive letter or `%VAR%` matches an absolute path, without regard to case. It only affects which units run one at a time, not which are selected: a matching path never makes a unit run one at a time, and the clash warning names the paths to add here. Adding an entry needs `phase config accept`; removing one is neutral.
- **`ignore_env`**: extra environment variable names to leave out of the environment digest (DEC-102). Each entry is a variable name (ASCII letters, digits and `_`, not starting with a digit), with at most one `*` allowed at its end for a prefix match (compared without ASCII case); an empty entry, `*` alone, anything else and `PATH` (or a prefix matching `PATH`) are configuration errors. Every matching variable is also taken out of the environment of every test and test build, just like the built-in session variables, so a test that actually needs the variable fails instead of being skipped wrongly. Adding an entry needs `phase config accept`; removing one is neutral.
- **`dart_batch`**: defaults to `true` (DEC-078), running the selected test files of a Flutter package in one traced `flutter test` call. Setting it to `false` traces each file in its own call (neutral change). Plain `dart test` packages always run one file per call.
- **`vitest_batch`**: runs the selected Vitest files of a project in one traced call (see the shared Vitest calls above). Unset, it is `true`, but `false` with a `js_runner`.

### test_cmd per stack

Set `test_cmd = "phase test-changed"` and the preset of your stack. Each stack runs its own runner, once per project, on the selected units only:

| Stack | Preset | What `phase test-changed` starts for the selected units |
| --- | --- | --- |
| Rust | `rust` | `cargo test --no-run` (with `[test_select] rust_args` if set) once for the selected targets, then each selected unit on its own |
| Python | `python` | pytest with the selected test files: on Windows one traced process tree per file, elsewhere once per project |
| JS/TS | `node` | Vitest or Jest with the selected test files: on Windows one traced call per project for Vitest (DEC-084; `vitest_batch = false` for one per file) and one process tree per file for Jest, elsewhere once per project. `node:test` files run alone with `node --test <file>` |
| Dart/Flutter | `flutter` | `flutter test` with the selected test files in one traced call per Flutter package (DEC-078; `dart_batch = false` for one call per file), or `dart test` one traced file at a time for plain Dart packages; elsewhere once per package |

```toml
# Rust
presets = ["rust"]
test_cmd = "phase test-changed"

# Python (pytest; uv run when the project has a uv.lock)
presets = ["python"]
test_cmd = "phase test-changed"

# JS/TS (Vitest or Jest)
presets = ["node"]
test_cmd = "phase test-changed"

# Dart and Flutter
presets = ["flutter"]
test_cmd = "phase test-changed"
```

A repository with several stacks needs no change: `phase test-changed` discovers the projects of every stack and runs each one with its own runner.

## Cycle history

`phase history` computes the record of every delivery cycle of this repository from the journal on every call (DEC-072). There is no second record, no file written to the repository, and no HTML report. The command is read-only, takes no queue lane, works in every phase, and enriches IDs with titles from `todo` when available.

```sh
phase history                  # totals and newest cycles (up to 10, within a ~7.8 KB text budget)
phase history --limit 25       # newest 25 cycles
phase history --all            # every cycle in the journal
phase history last             # full detail of the newest cycle
phase history <cycle id>       # full detail of one cycle
phase history T-288            # full detail of every cycle that worked on a task or milestone
phase history --json           # full structured record
```

Output in the repository of phase itself, shortened to one cycle:

```text
History: 37 cycles
Outcomes: clean 36, bugs filed 0, switched off 0, replaced 0, running 1, unknown 0
Median / longest time: total 23m 10s / 11h 45m 42s; code 7m 0s / 11h 38m 17s; test 6m 25s / 33m 14s; build 1m 54s / 47m 10s; live test 1m 8s / 1h 9m 21s
Waited 26m 44s; first test run passed in 32 of 36 cycles; failed runs: test 6, build 0, live check 0
Model claude claude-haiku-5-5: 95 tasks, median 1m 47s, repeated dispatches 1
Model antigravity gemini-4-neon: 46 tasks, median 3m 24s, repeated dispatches 1
Model claude claude-opus-5-5: 17 tasks, median 6m 28s, repeated dispatches 0
Model claude claude-sonnet-5-5: 26 tasks, median 2m 16s, repeated dispatches 0
Model claude claude-opus-5-6: 7 tasks, median 4m 16s, repeated dispatches 0
Model claude claude-sonnet-5-6: 6 tasks, median 2m 9s, repeated dispatches 0
1 more models: phase history --json

Cycle cycle-20261225T085738Z | 2026-12-25 08:57 UTC | outcome clean
  For: T-277 [M40] GitHub #29 and three follow-ups: no test run...
  Time: total 54m 18s; code 13m 23s, test 27m 16s, build 2m 35s, live test 11m 2s; waited 20m 31s
  Runs: test 3 (2 failed), build 1, live check 1
  Failed test: exit 101, steps unknown, task checks T-278, T-279, T-280, T-281
  Failed test: exit 101, steps unknown
  Task T-278 test_cmd runs first and can report the task checks...: claude claude-opus-5-6 low, 5m 9s
  Task T-279 Land checks run at below-normal priority: antigravity gemini-4-neon medium, 4m 18s
  Task T-280 phase status says when a project in LIVE_TEST does...: claude claude-sonnet-5-6 low, 2m 16s
  Task T-281 Time of the task checks, and a second try after a ...: antigravity gemini-4-neon medium, 4m 44s
  Task T-282 Docs, playbooks and version 1.3.0: claude claude-sonnet-5-6 low, 1m 57s

(more cycles)

Everything about one cycle: phase history last|<cycle id>|<task or milestone id>
```

### JSON fields

`phase history --json` returns the standard envelope whose `data` object contains:

- `integrity_ok`, `mismatches`, `skipped_entries`: journal verification status and count of unreadable lines skipped.
- `total_cycles`, `selected_cycles`: total cycles in the journal and how many matched the selector.
- `totals`: `cycles`, `outcomes` (`clean`, `bugs_filed`, `switched_off`, `replaced`, `running`, `unknown`), `times` (`code`, `test`, `build`, `live_test`, `total`, each `{count, median_seconds, longest_seconds}` over ended cycles), `waited` (`compute`, `live`, `total`), `tested_cycles`, `first_try_test_passes`, `failed_runs` (`test`, `build`, `live_check`), `shared_runs` (`shared`, `shared_tests`, `shared_test_failures`, `unshared_tests`, `unshared_test_failures`), and `models` (`runner`, `model`, `tasks`, `median_seconds`, `repeated_dispatches`).
- `cycles` (newest first): each cycle has `id`, `started_at`, `ended_at`, `outcome`, `current`, `times` (`code`, `test`, `build`, `live_test`, `total`), `waited` (`compute`, `live`, `total`), `scope` (`only`, `exclude`, `open_at_start`), `tasks` (`id`, `level`, `runner`, `model`, `effort`, `dispatches`, `dispatched_at`, `landed_at`, `seconds`, `commit`, `land_check`, `attempts` with `lands`), `adopted`, `deferred`, `runs` (`target`, `returned_to_code`, `started_at`, `ended_at`, `seconds`, `waited_seconds`, `result`, `exit_code`, `command`, `commit`, `checks_seconds`, `checks_given_back`, `failed_checks`, `stages`, `failed_stage`, `failed_steps`, `warnings`, `output_tail`, `average_cores`, `peak_memory_bytes`, `shared_with`), `returns_to_code`, and `forced_changes`.
- `titles`: map of task and milestone IDs in `cycles` to their titles from `todo`.

### Cycles from older versions

Older versions of `phase` wrote fewer journal fields. Anything a journal entry did not record is `null` in JSON and `unknown` in text, never `0` or an empty list. In particular, cycles from earlier versions may not have `waited` / `waited_seconds` (before 1.0.0), `land_check` (before 1.2.0), `checks_seconds` / `checks_given_back` / `failed_checks` (before 1.3.0), `stages` / `failed_stage` (before 0.9.0), `output_tail` (before 1.4.0), `average_cores` / `peak_memory_bytes` / `shared_with` (before 1.5.0), `failed_steps` (when `test_cmd` printed no `PHASE-STEP` lines), or `outcome` (a forced `DONE` with no live check).

### Private data in `output_tail`

Failed test, build and live-check runs keep the last 30 non-empty lines (at most 3,000 characters, ANSI codes stripped) in the journal as `output_tail`. Command output can contain secrets, tokens, local paths or other private data, so `output_tail` stays inside `<git-common-dir>/phase/journal.jsonl` and must not be copied into the repository or shared publicly without reviewing it first.

## Commands that loosen a rule

These commands loosen a rule or bypass enforcement. The orchestrator runs each one itself, with `--reason "<why>"`. phase writes the reason to the journal and shows it in `phase status` and at DONE. A dispatched worker never runs them: `phase` refuses any of them in a worktree that `phase dispatch` made for a task.

| Command | Why it loosens a rule |
| --- | --- |
| `phase off --reason <why>` | Pauses enforcement. |
| `phase set <phase> --force --reason ".."` | Overrides the gates. |
| `phase repair --reason <why>` | Repairs a state or journal whose hash chain no longer verifies. |
| `phase config accept --reason <why>` | Accepts a `phase.toml` that loosens the rules. |
| `phase baseline accept --reason <why>` | Accepts the proposed baseline of failures on the start commit, so those failures no longer block TEST. |
| `phase hooks uninstall --reason <why>` | Removes the guard hooks. |
| `phase queue free-screen --reason <why>` | Frees the screen in the machine queue, whatever project has it. |
| `phase run test --all --reason <why>` | In a cycle: runs every test unit instead of only the changed ones (in DONE and OFF it needs no reason). |

Everything else, including `init`, `start --only/--exclude`, `hooks install`, `skill install`, `agents install`, `dispatch`, `run`, `advance`, `back` and `defer`, is open to agents.

The guard also stops agents from editing `phase.toml` during a cycle, `<git-common-dir>/phase/` (the state, the journal and the accepted config), and the hook entries in `.claude/settings.json`, `.agents/hooks.json` and the `phase` group of `~/.gemini/config/hooks.json`. An agent running as the same OS user can still forge state or obfuscate a command; the journal records what `phase` saw.

## Exit codes

| Code | Meaning | What to do |
| --- | --- | --- |
| `0` | Success. | Follow `next`. |
| `1` | A gate refused the change, a rule blocked it, the state failed its integrity check, or git or an external command failed. | Read `error.fixes` and run them. |
| `2` | Invalid arguments, an invalid `phase.toml`, or a missing prerequisite (`todo`, `dossier`, `orca`). | Fix the input or install and initialize the tool. |
| `3` | The lock is busy. | Run the same command again. |

**`phase guard` is the one exception.** It runs as a `PreToolUse` hook, and Claude Code treats exit code 1 of a hook as a non-blocking error, so the codes above would either not block or, on a broken `phase.toml`, block every tool call. The guard therefore never exits with 1, 2 or 3:

- It **blocks** in the harness-native way: exit 0 with a `hookSpecificOutput` JSON whose `permissionDecision` is `deny` and a reason.
- It **allows** with exit 0 and no output.
- It **fails open** (exit 0 and one line on stderr) when there is no accepted config, no git work tree, the phase is OFF or DONE, or anything goes wrong inside the guard itself, such as an invalid config, unreadable state or malformed input. The guard never traps a session; the gates fail closed instead.

## Development

See [`AGENTS.md`](AGENTS.md) for the build commands, the house style and the source layout. The design decisions are in [`DOSSIER/`](DOSSIER/) and the plan is in [`TODO.md`](TODO.md).

## License

[MIT](LICENSE)
