# phase: agent guide

`phase` is a Rust CLI (edition 2024, MIT) that enforces the delivery cycle `CODE -> TEST -> BUILD -> LIVE_TEST -> DONE` in a git repository. This file is for AI agents that work on the `phase` code itself. The `phase` repository is also run by `phase`, `todo` and `dossier`, so the managed blocks at the end of this file apply here too.

## Build, test and check commands

Run these from the repository root. Which of them you may run depends on the phase the cycle is in (see "Rules per phase"):

| Command | What it does |
| --- | --- |
| `cargo check --all-targets` | Compile everything without producing binaries. Static check, allowed in every phase. |
| `cargo clippy --all-targets -- -D warnings` | Lint with every warning denied. Static check, allowed in every phase. |
| `cargo fmt` | Format the code. Static check, allowed in every phase. |
| `cargo test` | Unit and integration tests in `src/` and `tests/`. Runs in `TEST` only. |
| `cargo build --release` | Release binary at `target/release/phase`. Runs in `BUILD` only. |
| `cargo install --path .` | Put the release binary on `PATH`. |
| `phase run probe --reason "<why>" -- <command>` | One short measurement with a time limit and no stamp, only for a number that decides the design. Runs in `CODE` and `TEST` (DEC-076). |

When a cycle runs in a repository with a `phase.toml`, run tests, builds and the live check through `phase run test`, `phase run build` and `phase run live-check` so the HEAD stamps are recorded. With no cycle running (`DONE` or `OFF`), use the same three commands after fixes: these plain runs are recorded, give no stamp and open no gate.

## Rules per phase

- **CODE**: write code and tests. Never run `cargo test`, `cargo build`, `cargo nextest` or any other test runner or build; `phase guard` blocks them. `cargo check`, `cargo clippy` and `cargo fmt` are always allowed. A short measurement runs through `phase run probe`; a `cargo build` that names an example or a bench is allowed there.
- **TEST**: run the tests through `phase run test`, fix failures and run it again until it is green. `phase run probe` is allowed too. File a task for each step that passed only when alone.
- **BUILD**: build through `phase run build`. A failed build returns the cycle to `CODE`.
- **LIVE_TEST**: run `phase run live-check`. Do not edit source code; file every bug with `todo add`. No probes.
- **DONE and OFF**: run tests, builds and the live check as plain runs (`phase run test`, `phase run build`, `phase run live-check`). `phase run probe` is refused.
- **Commands that loosen a rule** (`phase off`, `phase set <phase> --force`, `phase repair`, `phase config accept`, `phase baseline accept`, `phase hooks uninstall`, `phase queue free-screen`, and `phase run test --all` in a cycle): the orchestrator runs these with `--reason "<why>"`, and a dispatched worker never does.

## House style

- Rust edition 2024, `rust-version = "1.89"`.
- Zero panics in production code. `Cargo.toml` sets `unwrap_used`, `expect_used` and `panic` to `deny` for clippy. Tests and `tests/` may use `unwrap`, `expect` and `panic!` (`clippy.toml` allows them there). Production code returns an error instead.
- Every error is a `PhaseError` from `src/error.rs`. Each variant carries a message, an optional hint, fix commands, a stable code and an exit code (`0` ok, `1` refused or blocked, `2` invalid arguments or configuration, `3` lock busy).
- Every change to phase state goes through `StateStore::mutate_locked_with_journal` in `src/state.rs`. It holds the OS lock and extends the integrity hash chain of `src/integrity.rs`. Never use plain `mutate_locked` for a real state change.
- Every command prints a short human report, or one JSON envelope with `--json` (`ok`, `command`, `data`, `next`, `error`). Keep `next` filled with the exact commands to run next.
- `phase guard` is the one command that does not follow the exit codes: it blocks in the harness-native way (exit 0 plus a deny JSON) and fails open on its own errors (DEC-009).
- Write files through `src/atomic.rs` so a crash never leaves a half-written file.
- Release profile: thin LTO, 8 codegen units (DEC-096), stripped, `panic = "abort"`.

## Source layout

- `src/cli.rs`: the whole command line, defined with clap derive. Behaviour lives in `src/cmd/`, one file per command.
- `src/config.rs`, `src/presets.rs`, `src/accepted.rs`: the `phase.toml` schema, the built-in stack presets and the frozen accepted copy.
- `src/state.rs`, `src/integrity.rs`, `src/lock.rs`: shared state, hash chain and OS lock, all inside `<git-common-dir>/phase/`.
- `src/history.rs`, `src/timing.rs`: cycle times and the full record of all cycles, computed from the journal (`phase history`).
- `src/gates.rs`, `src/runner.rs`, `src/git.rs`: the transition gates, the configured command runner and the git helpers.
- `src/guard/`: the `PreToolUse` guard rules and protections.
- `src/dispatch/`, `src/todo_cli.rs`: worker selection and the `todo` CLI wrapper.
- `src/assets/`: the orchestrator and worker playbooks and the skill header, embedded into `phase help` and the skill.
- `tests/`: integration tests, one file per module.
- `DOSSIER/`: the approved design decisions (`DEC-*`) and assumptions (`ASM-*`). Read the decision before you change behaviour it covers.

<!-- phase:begin -->
## Delivery cycle (phase)

phase enforces this repository's delivery cycle: CODE -> TEST -> BUILD -> LIVE_TEST -> DONE.

- Orchestrator: run `phase help orchestrator` and follow it.
- Worker: run `phase help worker` and follow it.
- While a cycle runs (from `phase start` until `phase finish`), task workers start only through `phase dispatch <task-id>`, which sets the model and effort for the task's level. Never start a task worker any other way.
- Tests are chosen by `phase test-changed`. Never write your own selection and never set a whole-suite `test_cmd`.
- Before you write, change or plan tests, run `phase help tests` and follow it. This holds with no cycle running too.
- With no cycle running (`phase status` shows OFF or DONE), the other rules do not apply: work normally, edit, commit and push directly, without dispatching workers.
<!-- phase:end -->

<!-- todo:begin -->
# Working with TODO.md

- Never edit `TODO.md` or `TODO-archive.md` directly; always use `todo`.
- Use one unique agent name per agent: `--agent <name>` or `TODO_AGENT`.
- Exit code `1`: someone else has the task, or a rule refused the change; pick another task.
- Exit code `3`: the lock or lease is busy; run the same command again.
- Before you start a task, read the goals of the milestones above it (`todo show <id>` prints them).
- Start every commit message with the task ID, such as `T-012: short summary`.
- Workers: run `todo help worker`.
- Planner: run `todo help planner`.
<!-- todo:end -->

<!-- dossier:begin -->
# Working with the dossier

- What was decided, assumed, found and learned is in the `DOSSIER` folder. Never edit files there directly; use the `dossier` commands.
- Your first edit of a file may be refused with a list of entries in force for it. That is not an error: read them, then make the same edit again.
- Decisions in force bind you: if your task contradicts one, stop and say so; never work around it.
- Workers: run `dossier help worker`.
- Planner: run `dossier help planner`.
<!-- dossier:end -->
