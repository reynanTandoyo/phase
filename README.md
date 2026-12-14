# phase

> **Status: planning.** No code yet. The plan lives in [`TODO.md`](TODO.md) and the design decisions in [`DOSSIER/`](DOSSIER/).

`phase` is a small Rust CLI that enforces a deterministic software-delivery cycle in any git repository, so AI coding agents can't skip steps:

```
CODE  ->  TEST  ->  BUILD  ->  LIVE_TEST  ->  DONE
```

- **CODE**: finish the in-scope tasks and merge every branch into the target branch. Tests and builds are blocked.
- **TEST**: run unit tests and fix until green. A pass is stamped with the exact git `HEAD` SHA.
- **BUILD**: build only when the test stamp matches the current `HEAD`. A failed build bounces back to CODE.
- **LIVE_TEST**: run live tests without editing source code; file bugs in the task tracker instead.
- **DONE**: the cycle is complete.

State is shared across all linked git worktrees, so parallel agents see the same phase. A fast `PreToolUse` hook (`phase guard`) for Claude Code and Antigravity blocks out-of-phase commands and edits before they run.

`phase` is a sibling of the `todo` (task tracker) and `dossier` (project memory) tools. It works with them through configurable shell commands in a per-repo `phase.toml`, never through their internals.

## License

[MIT](LICENSE)
