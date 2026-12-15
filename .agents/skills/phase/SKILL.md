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

## The five states

| State | What happens | Leave with |
| --- | --- | --- |
| CODE | Write production code and tests. No test runners or builds. | `phase advance` once dispatched tasks are merged |
| TEST | `phase run test` (runs tests and `todo verify --wave`). Fix failures and re-run. | `phase advance` when green |
| BUILD | `phase run build`. A build failure returns the cycle to CODE. | `phase advance` when it passes |
| LIVE_TEST | `phase run live-check` without editing source. File each failure with `todo add`, then record it with `dossier found "<what was seen>" --task <new task id> --topic <topic> --evidence "<how it was seen>" --agent <name>`. The DONE gate refuses until every task filed during LIVE_TEST has a linked finding (DEC-027). | `phase advance` to reach DONE |
| DONE | The cycle is complete. | `phase start` opens the next cycle |

The playbooks below are the complete reference: the orchestrator loop first,
then the worker rules.

# Phase Orchestrator Playbook

`phase` enforces the delivery cycle: `CODE -> TEST -> BUILD -> LIVE_TEST -> DONE`.
You operate `phase` directly; the owner is only needed for owner-only commands.

## The Command Loop

1. Check state at any time with `phase status --json` (your single source of truth).
2. Follow the `next` commands in every JSON envelope, and fix every item in `error.fixes` on refusal.
3. Start a cycle with `phase start` (optional `--only <ID>` or `--exclude <ID>`; scope is frozen once started).
4. In `CODE`:
   - Dispatch each ready in-scope task with `phase dispatch <id>`.
   - If you close a task by hand in `CODE`, use the deferred form (`todo done <id> --commit HEAD --defer-verify --agent <agent>`, or `--no-verify --force` on todo 1.3.0); never run `todo verify` in `CODE`.
   - Wait for workers to finish, merge every worker branch into the target branch, then run `phase advance`.
5. In `TEST`:
   - Run `phase run test`. After `test_cmd` passes, it also runs `todo verify --wave` for deferred task checks. Fix failures and re-run until green; if a task is given back as stuck, fix it, unblock it with `todo unblock <id>`, finish it again, then run `phase run test` again. When green, run `phase advance`.
6. In `BUILD`:
   - Run `phase run build`. A build failure bounces the cycle back to `CODE`. On pass, run `phase advance`.
7. In `LIVE_TEST`:
   - Run `phase run live-check` without editing source code.
   - If it fails, or you find a bug by hand while checking, file each bug with `todo add`, then record the same bug with `dossier found "<what was seen>" --task <new task id> --topic <topic> --evidence "<how it was seen>" --agent <name>`. The `LIVE_TEST -> DONE` gate refuses until every task filed during `LIVE_TEST` has a linked finding (DEC-027). Then run `phase advance` to reach `DONE`.
8. In `DONE`:
   - Run `phase finish` (preview with `phase finish --dry-run`). It removes every linked worktree started by `phase dispatch` whose branch is merged into the target branch and that has no uncommitted changes, deletes that branch, then runs the clean command. Only worktrees recorded by `phase dispatch` are ever removed; unmerged or dirty ones are kept and listed, and worktrees phase did not start are listed and left alone. It never forces a removal; exit `1` means a removal or the clean command failed: fix what it lists and run it again.
   - Start the next cycle with `phase start`.

## Dispatch and Levels

- Never launch a task worker directly; `phase guard` blocks direct launches that name a task ID, and gates refuse tasks finished without a dispatch record.
- `phase dispatch <id>` reads the task level from `todo`, picks the least-used allowed runner (alternating ties), and starts the worker under `phase-<id>-<runner>`:
  - Level 1: `claude` (`claude-haiku-5-5`, `xhigh`)
  - Level 2: `claude` (`claude-sonnet-5-5`, `high`) or `antigravity` (`gemini-4-neon`, `low`)
  - Level 3: `claude` (`claude-opus-5-5`, `high`) or `antigravity` (`gemini-4-neon`, `medium`)
  - Level 4: `claude` (`claude-fable-5-2`, `high`) or `antigravity` (`gemini-4-neon-xhigh`, no effort flag)
  - Level 5: never dispatched; split the task in `todo` first.
  - Level 4 Antigravity defaults to `gemini-4-neon-xhigh` with no effort flag; Orca maps it to `gemini-4-neon` at `xhigh` (DEC-023).
- Use `phase model <id>` to inspect the model/effort for a task, or `--runner claude|antigravity` to pick an allowed runner.

## Stamps, Deferral and Back

- Test, build and live stamps bind to `HEAD` and stay fresh across commits touching only `clean_ignore` paths (`TODO.md`, `TODO-archive.md`, `DOSSIER/`).
- `phase defer <id> --reason "<why>"` moves an in-scope task out of the cycle only while `todo` shows it as `blocked`.
- `phase back --reason "<why>"` returns to `CODE` and clears stamps.
- `phase log [--limit N]` shows the audit journal.

## What Needs the Owner

These commands require an interactive owner terminal; print the exact command for the owner:
- `phase off` (pause enforcement)
- `phase set <phase> --force [--reason "<why>"]` (override gates)
- `phase repair` (repair a broken state/journal hash chain)
- `phase config accept` (accept a loosening change in `phase.toml`; inspect with `phase config diff`)
- `phase hooks uninstall` (remove guard hooks)

# Phase Worker Playbook

You are a dispatched worker inside a `phase`-enforced repository.
Follow the rules for the active phase and report back to your orchestrator.

## Claiming and Finishing Your Task

- Your work order gives you a task ID (for example `T-012`) and an exact todo agent name `phase-<id>-<runner>`.
- Pass `--agent phase-<id>-<runner>` on every `todo` command (`todo claim`, `todo brief`, `todo done`, `todo stuck`).
- Transition gates verify that every finished in-scope task has a dispatch record and was closed under its assigned todo agent name.
- Change only the files listed in your brief, commit them on your branch, and finish with `todo done <id> --commit HEAD --defer-verify --agent phase-<id>-<runner>` (or `todo done <id> --commit HEAD --no-verify --force --agent phase-<id>-<runner>` on todo 1.3.0).
- Your task's verify check runs in `TEST` (`phase run test` runs `todo verify --wave`): in `CODE` never run `todo done` without that flag and never run `todo verify`. If a check fails during `CODE`, report it with `todo stuck` and do not debug it.

## Rules Per Phase

### CODE
- Write production code and tests only.
- Static checks are allowed (`cargo check`, `cargo clippy`, `cargo fmt`, `tsc --noEmit`, `eslint`, `ruff`, `mypy`, `flutter analyze`, `dart analyze`).
- NEVER run test runners or build commands (`cargo test`, `cargo build`, `pytest`, `npm test`, `npm run build`, etc.); `phase guard` blocks them. Tests run later in `TEST`.

### TEST
- Run tests through `phase run test` (or fix failing tests and re-run).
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
- Never run owner-only commands (`phase off`, `phase set --force`, `phase repair`, `phase config accept`, `phase hooks uninstall`).
- If blocked, run `todo stuck <id> --note "<reason>" --agent phase-<id>-<runner>` and report to the orchestrator.
