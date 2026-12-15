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
