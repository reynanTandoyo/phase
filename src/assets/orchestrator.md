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
   - Workers finish with `phase land` and `phase leave` (DEC-037), so you do not merge their branches. When a worker reports done, run `phase status` and dispatch the tasks that became ready right away, without waiting for the whole wave. When a worker reports a land conflict, open its worktree, run `git rebase <target>`, resolve the conflict, `git add` the files and run `git rebase --continue` (it commits each step), then run `phase land <id>` and `phase leave <id>` from the main checkout. When every in-scope task has landed, commit the `TODO.md` changes the lands left in the main checkout (see Landing and Leaving), then run `phase advance`.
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

## Landing and Leaving (DEC-037)

- A worker ends its task with `phase land <id>`: it rebases the task branch onto the target, runs `land_check_cmd`, fast-forwards the target in the main checkout, pushes it when it has an upstream, and runs `todo done` for the task. On a rebase conflict it changes nothing and reports the conflict to you with `todo stuck`.
- `phase land` runs `todo done`, which writes `TODO.md` (and sometimes `DOSSIER/`) in the main checkout and leaves it modified there. Workers never commit `TODO.md`, so you do: once the lands are in, stage the changed `TODO.md` and `DOSSIER/` files, commit them as `<milestone id>: TODO.md after lands`, push when the target has an upstream, and only then run `phase advance`.
- After it reports to you, the worker runs `phase leave <id>` as its last command. With Orca managing the worktree, `phase leave` runs `orca worktree rm --delete-branch`, which also ends the worker's session.
- Without Orca, `phase leave` runs `git worktree remove` and `git branch -d` from the main checkout. If the folder is still in use (Windows keeps a shell in it), a detached `phase leave <id> --wait` retries every 10 seconds for up to 30 minutes, then journals `leave_failed` and gives up.
- `phase dispatch` removes the worktrees of landed tasks whose workers could not leave, before it starts a worker. `phase finish` in `DONE` is the final sweep for any leftovers.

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
