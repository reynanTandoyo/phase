@AGENTS.md

# Claude Code notes for phase

## At the start of every session

Run these first, in this order:

1. `phase status --json`: the phase the repository is in, the stamps, the gate blockers and the in-scope tasks. Follow its `next` commands. If it says `phase: command not found`, the binary is not installed yet: run `cargo install --path .` once the cycle allows a build.
2. `todo list` or `todo next --agent <your-agent-name>`: the open tasks. Read `todo help worker` before you claim one.
3. `dossier status`: the decisions and assumptions in force. A decision binds you.

If you are the orchestrator, run `phase help orchestrator`. If you are a dispatched worker, run `phase help worker` and pass your exact todo agent name (`phase-<id>-<runner>`) on every `todo` command.

## Reminders

- phase's rules apply only while a cycle runs (`phase start` until `phase finish`). With no cycle running (OFF or DONE), work normally: edit, commit and push directly, no `phase start` and no dispatched workers.
- Check the phase before you run `cargo test` or `cargo build`: in `CODE` they are blocked. `cargo check --all-targets`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt` are always fine.
- Never edit `TODO.md` directly, never edit `DOSSIER/` by hand, never edit `phase.toml` while a cycle is active.
- Commit messages start with the task ID, for example `T-029: short summary`.
- Commands that loosen a rule (`phase off`, `phase set --force`, `phase repair`, `phase config accept`, `phase baseline accept`, `phase hooks uninstall`, `phase queue free-screen`) take `--reason "<why>"`. The orchestrator runs them with the reason and says so to the user; a dispatched worker never does.
