<!-- todo-format: 3 -->
<!-- todo-tool: 1.12.1 -->
# phase — Tasks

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

## Tasks

### T-001 · [M1] Project bootstrap, error contract & CLI skeleton
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: cli
- goal: Compilable Rust Edition 2024 crate with zero-panic clippy lints, typed 0/1/2/3 errors, JSON output envelope, and complete clap CLI tree
- summary: Set up the Rust project, error and exit-code layer, JSON output formatter, and complete command-line parser.
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): done — All tasks of this milestone are coded and merged; their tests run in the TEST phase.

### T-002 · Create Cargo.toml, .gitignore, and clippy.toml matching todo/dossier house style
- status: done
- owner: phase-T-002-claude
- priority: P1 · difficulty: 1 · type: chore · area: cli
- milestone: T-001
- why: Establish the exact Edition 2024 zero-panic build standards from DEC-006 before writing modules.
- summary: Initialize the Rust crate configuration with strict zero-panic clippy rules, minimal dependencies, and release optimization settings.
- files: Cargo.toml, .gitignore, clippy.toml
- steps:
  1. Create Cargo.toml with package name phase, edition 2024, rust-version 1.89, MIT license, publish = false, bin + lib targets, dependencies (clap, clap_complete, serde, serde_json, toml, chrono, regex, sha2, windows-sys on windows, libc on unix), dev-dependencies (assert_cmd, predicates, tempfile), clippy lints denying unwrap_used/expect_used/panic, and release profile (lto, codegen-units=1, strip, panic=abort).
  2. Extend the existing .gitignore (which already ignores .serena/ and /target) with editor temp files; keep Cargo.lock tracked for the binary crate.
  3. Create clippy.toml matching sibling crates todo and dossier.
- accept: Cargo.toml parses cleanly with cargo metadata and enforces unwrap_used/expect_used/panic = deny.
- verify: cargo metadata --no-deps --format-version 1
- verified: 2026-12-15
- commit: 8d98c3c
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-002-claude): forced done outside files: Cargo.lock
- note (2026-12-15, phase-T-002-claude): done — Crate manifest, clippy config, editor ignores and Cargo.lock are in place; static checks pass.

### T-003 · Implement typed PhaseError exit codes (0/1/2/3) and minimal lib/main entrypoints
- status: done
- owner: phase-T-003-claude
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-001
- why: Guarantee consistent exit codes (0 ok, 1 gate refused/blocked, 2 invalid args/config, 3 lock busy) per DEC-006.
- summary: Add the core error type mapping every failure to standard exit codes and wire the library and binary entrypoints.
- depends: T-002
- files: src/error.rs, src/lib.rs, src/main.rs
- steps:
  1. Create src/error.rs defining PhaseError variants (GateRefused, GuardBlocked, InvalidArgs, ConfigError, PrereqMissing, OwnerRequired, IntegrityError, LockBusy, GitError, CommandFailed, Io) with machine-readable error codes, optional hints and fix commands, and exit_code() -> i32: 2 for InvalidArgs, ConfigError and PrereqMissing, 3 for LockBusy, 1 for the rest.
  2. Create src/lib.rs exporting the error module and a top-level run() entrypoint returning Result<(), PhaseError>.
  3. Create src/main.rs calling run(), formatting errors cleanly, and exiting with the mapped code without unwrap/expect/panic.
- accept: cargo check and cargo clippy --all-targets -- -D warnings pass with zero warnings and exit code mapping unit tests pass.
- verify: cargo test error
- verified: 2026-12-15
- commit: 9ff6c3b
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-003-claude): done — Added PhaseError with 11 typed variants, machine codes, hints, fix commands and the 0/1/2/3 exit mapping, plus a minimal lib run() and main that prints the error and exits with its code.

### T-004 · Implement unified human and --json output envelope
- status: done
- owner: phase-T-004-claude
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-001
- why: Let AI agents, the main users of phase, and people consume every command reliably, with the next commands always named (DEC-006, DEC-015).
- summary: Provide a single output formatter so every command prints clear human summaries by default and a consistent JSON envelope with --json.
- depends: T-003
- files: src/output.rs, tests/output_tests.rs
- steps:
  1. Create src/output.rs with JsonEnvelope<T> ({ok, command, data, next: Vec<String>, error: Option<ErrorPayload{code, message, hint, fixes: Vec<String>}>}) and helpers print_ok/print_err honoring json: bool; human output prints next steps as a short list.
  2. Ensure UTF-8 stdout output works cleanly on Windows.
  3. Add unit and integration tests in tests/output_tests.rs verifying success and error JSON shapes, including next and fixes.
- accept: Human and JSON output modes serialize consistently with zero panics and passing tests.
- verify: cargo test --test output_tests
- verified: 2026-12-15
- commit: dbc52a1
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-004-claude): done — Added the shared output module: a JsonEnvelope with next steps and error fixes for --json, a human report that lists next commands, and integration tests for both shapes plus UTF-8 output.

### T-005 · Define complete clap derive CLI command tree and argument tests
- status: done
- owner: phase-T-005-claude
- priority: P1 · difficulty: 2 · type: feature · area: cli
- milestone: T-001
- why: Lock down the full user and agent CLI surface early so downstream command modules wire in cleanly.
- summary: Define all subcommands and global flags in the command-line parser so every planned workflow command has a stable interface.
- final: it defines the whole CLI surface and creates the dispatch plus one stub file per command under src/cmd/, which every later command task builds on
- depends: T-004
- files: src/cli.rs, src/cmd/, src/main.rs, tests/cli_parse_tests.rs
- steps:
  1. Create src/cli.rs using clap derive with global --json and --dir flags and subcommands: init, status, start (--only, --exclude), run (test|build|live-check), advance, back (--reason), defer (<id> --reason), dispatch (<id> --runner), model (<id>), set (<phase> --force --reason), off, repair, config (accept|diff), guard, hooks (install|uninstall|status --harness), skill (install|uninstall --harness), agents (install|check), log (--limit), help ([topic]) with clap's built-in help subcommand disabled, completions (<shell>), and version.
  2. Replace the placeholder src/cmd/mod.rs: pub fn run() parses Cli and dispatches each subcommand to pub fn run(args, ctx) in its own file src/cmd/<name>.rs (init, status, lifecycle for start/advance/back/set/off/log, run, defer, dispatch for dispatch/model, repair, config, guard, hooks, skill, agents, help, completions, version); every stub returns a structured not-implemented PhaseError, except version, which prints the crate version.
  3. Add CLI parsing tests in tests/cli_parse_tests.rs verifying every subcommand and invalid-argument exit code 2.
- accept: All subcommands parse cleanly with --help and pass CLI parse tests with zero clippy warnings.
- verify: cargo test --test cli_parse_tests
- verified: 2026-12-15
- commit: 78fdd00
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-005-claude): done — Defined the full phase command line with clap, a dispatch layer with one stub file per command (version works, the rest report not implemented), main now only maps the exit code, and parse tests cover every subcommand and exit code 2.

### T-006 · [M2] Repository configuration (phase.toml) & stack presets
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: config
- goal: Declarative phase.toml discovery, validation, built-in python/rust/flutter/node presets, and phase init auto-detection
- summary: Add repository configuration parsing, built-in language presets for blocked commands, and automatic initialization.
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): done — All tasks of this milestone are coded and merged; their tests run in the TEST phase.

### T-007 · Implement built-in stack presets (python, rust, flutter, node) and edit-tool lists
- status: done
- owner: phase-T-007-claude
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-006
- why: Avoid repeating boilerplate regexes in every repo's phase.toml (DEC-004) while keeping static checks available during CODE (DEC-020).
- summary: Provide built-in command patterns for common tech stacks so repositories get sensible test and build guard rules with minimal config.
- depends: T-003
- files: src/presets.rs, tests/presets_tests.rs
- read: DOSSIER/decisions/DEC-020-presets-allow-static-checks-during-code-and-block.md
- steps:
  1. Create src/presets.rs defining StackPreset enum (Python, Rust, Flutter, Node) with default blocked_in_code regexes for test runners and builds only (pytest, uv run pytest, cargo test, cargo nextest, cargo build, flutter test, flutter build, npm test, vitest, jest, npm run build, dev check, dev build) and blocked_in_test regexes (release/app builds only).
  2. Include default edit-tool name lists for Claude Code (Edit, Write, MultiEdit, NotebookEdit) and Antigravity (edit_file, write_file) plus safe live-test edit allowlist patterns (TODO.md, TODO-archive.md, DOSSIER/).
  3. Add tests in tests/presets_tests.rs confirming every preset regex compiles, matches realistic test and build commands, and does not match static checks (cargo check, cargo clippy, cargo fmt, flutter analyze, dart analyze, tsc --noEmit, eslint, ruff, mypy) or git/ls/cat.
- accept: All built-in preset regexes compile, block tests and builds, leave static checks and everyday commands alone, and pass the tests.
- verify: cargo test --test presets_tests
- verified: 2026-12-15
- commit: e954359
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-007-claude): done — Added the built-in python, rust, flutter and node presets, which block test runners and builds during CODE while leaving static checks allowed, plus the edit-tool and live-test allowlists, with tests that compile every pattern and check what each preset blocks.

### T-008 · Implement phase.toml schema, repo-root discovery, preset merging, and validation
- status: done
- owner: phase-T-008-claude
- priority: P1 · difficulty: 2 · type: feature · area: config
- milestone: T-006
- why: Give every repository a clean declarative config file (DEC-004) with the worker mapping (DEC-016), a required live check (DEC-018) and clear exit-code-2 errors on bad values.
- summary: Load, validate, and merge repository phase.toml settings with selected stack presets.
- final: serde schema with nested [agents] tables, preset merging and line-exact validation errors is more than a mechanical edit
- depends: T-007
- files: src/config.rs, tests/config_tests.rs
- read: DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md, DOSSIER/decisions/DEC-018-live-test-ends-with-a-recorded-live-run-a-failed-r.md, DOSSIER/decisions/DEC-019-five-state-cycle-with-head-stamps-that-stay-fresh.md
- steps:
  1. Create src/config.rs with PhaseConfig serde struct: presets, target_branch (default main), test_cmd, build_cmd, live_check_cmd (required and non-empty), open_tasks_cmd (optional override of the built-in todo check), unmerged_cmd, blocked_in_code, blocked_in_test, block_edits_in_live_test (default true), live_edit_allowlist, clean_ignore (default TODO.md, TODO-archive.md and DOSSIER/ per DEC-019).
  2. Add the [agents] table: enforce (default true) and levels "1" to "4", each a list of {runner, model, effort}; runner is claude or antigravity, effort is low, medium, high, xhigh or max; plus [runners.<name>] launch templates defaulting to the orca worker-start template of DEC-016.
  3. Implement discover_config(start_dir) walking ancestors up to the git root and returning Ok(None) cleanly when absent.
  4. Merge preset regexes with custom regexes into CompiledConfig, returning PhaseError::ConfigError (exit 2) with exact line/pattern details on invalid TOML, regex, missing live_check_cmd, unknown runner or effort, or a level outside 1 to 4.
  5. Add tests in tests/config_tests.rs covering valid configs, preset merging, clean_ignore default and override, [agents] parsing and every invalid value, missing file (None), unknown fields, and bad regex errors.
- accept: Config discovery, preset merging, and validation pass all tests with exit code 2 on malformed configs.
- verify: cargo test --test config_tests
- verified: 2026-12-15
- commit: dc4d675
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-008-claude): done — Added the phase.toml schema with discovery up to the git root, preset and custom regex merging, the [agents] levels and runner launch templates, and exit-code-2 errors with line and pattern details for every invalid value.

### T-009 · Implement phase init auto-detecting project stacks and writing phase.toml
- status: done
- owner: phase-T-009-claude
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-006
- why: Make setting up phase in any new or existing software repository take one command.
- summary: Add the init command that inspects repository markers and generates a ready-to-edit phase.toml file.
- depends: T-008, T-005
- files: src/cmd/init.rs, tests/init_tests.rs
- read: DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md, DOSSIER/decisions/DEC-018-live-test-ends-with-a-recorded-live-run-a-failed-r.md
- steps:
  1. Create src/cmd/mod.rs and src/cmd/init.rs detecting presets from pyproject.toml (python), Cargo.toml (rust), flutter_app/pubspec.yaml or pubspec.yaml (flutter), and package.json (node).
  2. Render a commented phase.toml with detected presets, test_cmd/build_cmd placeholders, an empty live_check_cmd with a comment that phase start refuses until it is set, and the DEC-016 [agents] defaults (level 1 claude claude-haiku-5-5 xhigh; levels 2-4 claude sonnet-5-5/opus-5-5/fable-5-2 high or antigravity gemini-4-neon low/medium/xhigh); refuse to overwrite an existing phase.toml unless --force is passed.
  3. Wire init into CLI dispatch and add tests in tests/init_tests.rs covering multi-stack detection (e.g. Python+Rust+Flutter), the [agents] defaults, --force, and existing-file refusal.
- accept: phase init generates valid, parseable phase.toml files matching detected stacks and passes integration tests.
- verify: cargo test --test init_tests
- verified: 2026-12-15
- commit: bb787e8
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-009-claude): done — phase init now detects python, rust, flutter and node at the git root, writes a commented phase.toml with the DEC-016 agent levels and an empty live_check_cmd, and refuses to overwrite an existing file unless --force is given.

### T-010 · [M3] Git inspection, OS file lock, atomic state & audit journal
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: concurrency
- goal: Concurrency-safe shared state in git common dir with OS locking, atomic writes, HEAD SHA tracking, and linked-worktree support
- summary: Build the git helper layer, cross-platform file lock, atomic state persistence, and append-only audit journal shared across all worktrees.
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): done — All tasks of this milestone are coded and merged; their tests run in the TEST phase.

### T-011 · Implement git repo discovery, HEAD SHA, dirty status, and linked-worktree audit
- status: done
- owner: phase-T-011-claude
- priority: P1 · difficulty: 2 · type: feature · area: concurrency
- milestone: T-010
- why: Decide stamp freshness from the files changed since the stamp (DEC-019) and support parallel workers in linked worktrees (DEC-003, settles ASM-002).
- summary: Inspect git repository roots, shared common directories, current commit hashes, dirty files, and unmerged worktree branches.
- final: Windows path normalization across linked worktrees (ASM-002) and git plumbing edge cases need care beyond the written steps
- depends: T-003
- files: src/git.rs, tests/git_tests.rs
- read: DOSSIER/decisions/DEC-019-five-state-cycle-with-head-stamps-that-stay-fresh.md
- steps:
  1. Create src/git.rs invoking git with CREATE_NO_WINDOW on Windows for repo_root, git_common_dir (--path-format=absolute where supported, fallback canonicalized), head_sha, current_branch, dirty_paths() (git status --porcelain), changed_paths(from_sha) (git diff --name-only <from_sha> HEAD) and unmerged_worktree_branches (git worktree list --porcelain + merge-base --is-ancestor).
  2. Add is_fresh(stamp_sha, clean_ignore) -> bool: true when dirty_paths() and changed_paths(stamp_sha), both without paths under clean_ignore, are empty.
  3. Normalize Windows paths so main checkout and linked worktrees resolve the exact same <git-common-dir>/phase/ directory.
  4. Add integration tests in tests/git_tests.rs with real temp repos and linked worktrees: identical common-dir resolution, dirty detection, a committed TODO.md or DOSSIER/ change keeps a stamp fresh, a committed or uncommitted source change makes it stale, and unmerged worktree reporting.
- accept: All git helpers, including is_fresh per DEC-019, work across main checkouts and linked worktrees on Windows and pass the integration tests.
- verify: cargo test --test git_tests
- verified: 2026-12-15
- commit: c9a968e
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-011-claude): done — Added git inspection (repo and shared common-dir discovery with normalized paths, HEAD SHA, branch, dirty and changed paths, stamp freshness with clean_ignore, unmerged worktree audit) with integration tests on real temp repos and linked worktrees.

### T-012 · Implement cross-platform OS file lock and atomic file writes
- status: done
- owner: phase-T-012-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: concurrency
- milestone: T-010
- why: Prevent race conditions when multiple subagents or hooks access phase state concurrently (DEC-003).
- summary: Add an OS-level exclusive lock with busy retries and temp-file atomic writes so parallel agents never corrupt phase state.
- final: unsafe Win32 LockFileEx and Unix flock FFI plus atomic replace semantics on Windows need platform knowledge
- depends: T-003
- files: src/lock.rs, src/atomic.rs, tests/lock_atomic_tests.rs
- steps:
  1. Create src/lock.rs using LockFileEx (windows-sys) on Windows and flock (libc) on Unix with short jittered retries up to a bounded timeout before returning PhaseError::LockBusy (exit 3), releasing on Drop.
  2. Create src/atomic.rs writing bytes to a sibling temp file, syncing, and atomically replacing the target path (handling Windows replace semantics cleanly).
  3. Add tests in tests/lock_atomic_tests.rs verifying exclusive contention returns LockBusy and atomic writes survive overwrites cleanly.
- accept: OS locking and atomic replacement compile with zero unsafe panics and pass contention tests.
- verify: cargo test --test lock_atomic_tests
- verified: 2026-12-15
- commit: 841ae23
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-012-antigravity): done — Implemented cross-platform OS file locking (LockFileEx/flock) with jittered retry timeout and atomic sibling-temp-and-replace writes, plus integration tests.

### T-013 · Implement shared CycleState persistence and append-only audit journal in git common dir
- status: done
- owner: phase-T-013-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: concurrency
- milestone: T-010
- why: Give all linked worktrees and hooks one atomic source of truth for the cycle, its scope, deferrals, dispatches and stamps, plus an audit trail (DEC-003, DEC-015, DEC-016, DEC-018).
- summary: Store the active workflow phase, exclusions, commit stamps, and full transition history inside the shared git common directory.
- final: the state store combines OS locking, atomic writes and linked-worktree visibility; mistakes corrupt shared state
- depends: T-011, T-012
- files: src/state.rs, tests/state_tests.rs
- steps:
  1. Create src/state.rs defining PhaseKind (Off, Code, Test, Build, LiveTest, Done), Stamp (sha, at, command, exit_code, outcome Pass|Fail), Deferral, DispatchRecord, CycleState (version, phase, cycle_id, started_at, scope_only, scope_exclude, deferred, dispatches, test_stamp, build_stamp, live_stamp, live_start_max_task_id, outcome Clean|BugsFiled, journal_head) and JournalEntry (at, agent, action, details, prev_hash, state_hash, hash; hash fields filled by T-036).
  2. Implement StateStore::open(common_dir) providing read_unlocked() (fast path for the guard), mutate_locked(|state| ...) using OS lock + atomic write, and append_journal() writing JSONL to <common_dir>/phase/journal.jsonl.
  3. Add tests in tests/state_tests.rs verifying round-trip serialization, journal appending, and shared visibility between the main repo and a linked git worktree.
- accept: State and journal persist atomically in git common dir and are identically visible from linked worktrees.
- verify: cargo test --test state_tests
- verified: 2026-12-15
- commit: 46b41fb
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-013-antigravity): done — Implemented CycleState, JournalEntry, and StateStore with OS-locked atomic writes and JSONL journaling in git common dir, plus integration tests.

### T-014 · [M4] Deterministic state machine, command runner & gate transitions
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: state-machine
- goal: Enforce CODE -> TEST -> BUILD -> LIVE_TEST -> DONE transitions with real command execution, HEAD SHA stamping, and owner escape hatches
- summary: Implement the command runner, transition gate checks, lifecycle commands, and stamped test/build/live-check runners.
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): done — State machine, runner, gates, lifecycle, run, defer, next hints and the todo adapter are coded and merged; their tests run in the TEST phase.

### T-015 · Implement cross-platform shell command runner with process-tree cleanup
- status: done
- owner: phase-T-015-claude
- priority: P1 · difficulty: 3 · type: feature · area: state-machine
- milestone: T-014
- why: Execute phase.toml commands (test_cmd, build_cmd, open_tasks_cmd, live_check_cmd) safely without leaving orphan processes (DEC-011).
- summary: Run configured test, build, and gate commands reliably on Windows and Unix with clean output streaming and process cleanup.
- final: attaching child process trees to Windows Job Objects without races (suspended start, CREATE_NO_WINDOW) and streaming output is tricky unsafe FFI work
- depends: T-003
- files: src/runner.rs, tests/runner_tests.rs
- steps:
  1. Create src/runner.rs executing shell commands through cmd /C on Windows (with CREATE_NO_WINDOW) and sh -c on Unix per DEC-011, supporting optional streaming to terminal or capturing stdout/stderr, and attaching Windows Job Objects (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) so child trees die cleanly on exit.
  2. Return RunOutcome { exit_code, stdout, stderr, duration_ms } without panicking on non-UTF8 bytes (lossy decode).
  3. Add tests in tests/runner_tests.rs covering exit code 0, non-zero exit, stdout/stderr capture, and missing command handling.
- accept: Shell runner executes commands cleanly across platforms and passes all unit tests.
- verify: cargo test --test runner_tests
- verified: 2026-12-15
- commit: 61b18d2
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-015-claude): done — Added runner::run_shell/capture: commands run via cmd /D /S /C (CREATE_NO_WINDOW, Job Object kill-on-close) or /bin/sh -c (own process group, killed after exit), return RunOutcome with lossy stdout/stderr, and can echo live; 17 tests in tests/runner_tests.rs await the TEST phase.

### T-016 · Implement deterministic transition gate validators for all four phase boundaries
- status: done
- owner: phase-T-016-antigravity
- priority: P1 · difficulty: 3 · type: feature · area: state-machine
- milestone: T-014
- why: Make it impossible to advance while tasks are open or undispatched, worktrees are unmerged, stamps are stale, the state was tampered with or the guard hook is missing (DEC-016, DEC-017, DEC-018, DEC-019).
- summary: Validate every condition required before advancing from CODE to TEST, TEST to BUILD, BUILD to LIVE_TEST, and LIVE_TEST to DONE.
- final: the gate logic combines integrity, hook, freshness, dispatch and live-test rules across several modules; it is the core correctness of phase
- depends: T-008, T-011, T-013, T-015, T-033, T-036, T-037
- files: src/gates.rs, tests/gates_tests.rs
- read: DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md, DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md, DOSSIER/decisions/DEC-018-live-test-ends-with-a-recorded-live-run-a-failed-r.md, DOSSIER/decisions/DEC-019-five-state-cycle-with-head-stamps-that-stay-fresh.md
- steps:
  1. Create src/gates.rs with validate_advance(state, config, git, todo) returning Ok(next_phase) or Err(GateRefused listing every unmet condition with its fix command).
  2. Every gate first requires integrity::verify to pass (fix: owner runs phase repair) and hookcheck::is_installed for Claude Code, and for Antigravity when [agents] lists it (fix: phase hooks install).
  3. CODE -> TEST: current branch == target_branch; git::dirty_paths() empty outside clean_ignore; unmerged_cmd (or built-in worktree check) reports nothing unmerged; no in-scope task open, claimed or blocked except deferred ones (todo_cli::open_tasks, or open_tasks_cmd when set); every in-scope task finished this cycle has a DispatchRecord and its done_by equals the record's agent_name.
  4. TEST -> BUILD: test_stamp exists, passed, and git::is_fresh(test_stamp.sha). BUILD -> LIVE_TEST: the same for build_stamp. LIVE_TEST -> DONE: live_stamp exists and is fresh; if its outcome is Fail, todo_cli::max_task_id() must exceed state.live_start_max_task_id.
  5. Add tests in tests/gates_tests.rs covering every passing gate and every refusal reason: undispatched or wrongly finished task, deferred task ignored, stale stamp after a source commit, fresh stamp after a TODO.md commit, tampered state, missing hook, failed live run with and without a new task.
- accept: Every gate transition passes only when all invariants hold and returns actionable GateRefused diagnostics otherwise.
- verify: cargo test --test gates_tests
- verified: 2026-12-15
- commit: ca74617
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-016-antigravity): done — Implemented deterministic transition gate validators (validate_advance and check_advance) for CODE, TEST, BUILD, and LIVE_TEST with integrity, hook, dispatch, and stamp freshness checks, plus integration tests in tests/gates_tests.rs.

### T-017 · Implement lifecycle CLI commands (start, advance, back, set, off, status, log)
- status: done
- owner: phase-T-017-claude
- priority: P1 · difficulty: 3 · type: feature · area: cli
- milestone: T-014
- why: Expose the state machine to the orchestrator, with the owner's escape hatches behind the terminal check (DEC-008, DEC-015, DEC-017).
- summary: Wire all phase inspection, transition, exclusion, override, and audit-log commands into the CLI.
- final: lifecycle commands integrate gates, accepted config, owner check, todo adapter and journal across several modules
- depends: T-016, T-005, T-034, T-035
- files: src/cmd/lifecycle.rs, src/cmd/status.rs, src/state.rs, src/gates.rs, tests/lifecycle_tests.rs, tests/state_tests.rs, tests/gates_tests.rs
- read: DOSSIER/decisions/DEC-015-phase-is-operated-by-the-orchestrator-agent-agent.md, DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md
- steps:
  1. Create src/cmd/lifecycle.rs implementing start (--only/--exclude choose the scope, frozen for the cycle; runs accepted::accept_for_start first), advance (runs gates; entering LIVE_TEST records todo_cli::max_task_id(); entering DONE records outcome Clean or BugsFiled), back (--reason, returns to CODE and clears stamps), set <phase> --force --reason and off (both behind owner::require_owner), status, and log (--limit reading journal.jsonl).
  2. At start, record in CycleState a new field open_at_start: the IDs of every in-scope task that todo reports open, claimed or blocked at that moment; in src/gates.rs check_dispatched_completions, add those IDs to the tasks it looks up, so a task finished during the cycle without phase dispatch is refused even when the scope is all tasks (DEC-016 gap found in T-016).
  3. status shows phase, stamp freshness, gate blockers with fix commands, in-scope tasks with level and dispatch record, deferred tasks with reasons, and accepted-config differences (accepted::classify against the working phase.toml).
  4. Ensure every mutating command acquires the OS lock and appends a journal entry through StateStore::mutate_locked_with_journal.
  5. Add tests in tests/lifecycle_tests.rs for human and --json output, scope freezing, open_at_start recording, the dispatch gate seeing an undispatched task finished in an all-tasks scope, and set/off refusing with OwnerRequired under piped stdin.
- accept: All lifecycle commands enforce gates, freeze scope and config at start, keep set and off owner-only, record journal entries, and pass the tests.
- verify: cargo test --test lifecycle_tests
- verified: 2026-12-15
- commit: bad8ba5
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): forced set (owner was phase-T-017-claude)
- note (2026-12-15, phase-T-017-claude): done — phase start/advance/back/set/off/log and status now work against the gates, the accepted config, the owner check and the journal, and start records open_at_start so the dispatch gate catches undispatched tasks even when the scope is all tasks; tests in tests/lifecycle_tests.rs wait for the TEST phase.

### T-018 · Implement phase run (test, build, live-check) with HEAD stamping and automatic build bounce-back
- status: done
- owner: phase-T-018-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: state-machine
- milestone: T-014
- why: Stamp test, build and live runs on HEAD so freshness follows DEC-019, bounce build failures to CODE, and record live outcomes for DEC-018.
- summary: Execute the repository's configured test, build, or live-check command, stamp the current commit on success, and automatically bounce build failures back to CODE.
- final: stamping, freshness and the automatic BUILD to CODE bounce-back must stay consistent with the state and runner modules
- depends: T-016, T-005
- files: src/cmd/run.rs, tests/run_tests.rs
- read: DOSSIER/decisions/DEC-018-live-test-ends-with-a-recorded-live-run-a-failed-r.md, DOSSIER/decisions/DEC-019-five-state-cycle-with-head-stamps-that-stay-fresh.md
- steps:
  1. Create src/cmd/run.rs implementing run test (only in TEST; stamps test_stamp with HEAD SHA and outcome on exit 0; leaves TEST open on failure), run build (only in BUILD with a fresh passing test_stamp; stamps build_stamp on exit 0; on non-zero exit returns to CODE and clears stamps), and run live-check (only in LIVE_TEST with a fresh build_stamp; stamps live_stamp with outcome Pass or Fail on any exit code; on Fail the next step is to file each failure with todo add).
  2. Refuse with exit code 1 and a fix command when run in the wrong phase or when the stamp it needs is stale.
  3. Add integration tests in tests/run_tests.rs verifying stamping, wrong-phase refusal, staleness refusal, a TODO.md commit not causing staleness, live Fail recording, and automatic BUILD -> CODE bounce-back.
- accept: phase run test/build/live-check enforce phase preconditions, stamp current HEAD, bounce build failures to CODE, and pass all tests.
- verify: cargo test --test run_tests
- verified: 2026-12-15
- commit: 9e1d20a
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-018-antigravity): done — Implemented phase run (test, build, live-check) with HEAD stamping, DEC-019 freshness checks, DEC-018 live-check Pass/Fail recording, and automatic BUILD -> CODE bounce-back, plus integration tests in tests/run_tests.rs.

### T-019 · [M5] Fast phase guard PreToolUse hook engine
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: hooks
- goal: Sub-10ms PreToolUse hook enforcing phase rules and protection rules across Claude Code and Antigravity without blocking unrelated repos
- summary: Build the fast hook parser, phase-enforcement rule engine, and stdin/stdout guard command.
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): done — All tasks of this milestone are coded and merged; their tests run in the TEST phase.

### T-020 · Implement Claude Code and Antigravity PreToolUse JSON payload parser
- status: done
- owner: phase-T-020-claude
- priority: P1 · difficulty: 2 · type: feature · area: hooks
- milestone: T-019
- why: Let one guard engine enforce phase and protection rules across both AI harnesses, including subagent launches and edit contents (DEC-009, DEC-016, DEC-017).
- summary: Parse PreToolUse tool-call JSON payloads from both Claude Code and Antigravity into a normalized internal action.
- final: Antigravity payload field names are an open assumption (ASM-001), so the worker has to find and verify them
- depends: T-003
- files: src/guard/parse.rs, src/guard/mod.rs, tests/guard_parse_tests.rs
- steps:
  1. Create src/guard/mod.rs and src/guard/parse.rs defining HookAction: ShellCommand{tool, command}, FileEdit{tool, path, edit: Replace{old, new} | Write{content} | Unknown}, SpawnSubagent{tool, prompt, description, subagent_type, model, effort}, Other{tool}.
  2. Parse Claude Code PreToolUse JSON (tool_name + tool_input.command / file_path / notebook_path / old_string / new_string / content; Agent and Task tools as SpawnSubagent with prompt, description, subagent_type, model, effort) and Antigravity PreToolUse JSON (tool_name + tool_input.CommandLine / Path / TargetFile and its edit content fields) with graceful fallback on empty or unknown JSON.
  3. Add unit tests in tests/guard_parse_tests.rs covering Bash, PowerShell, run_command, Edit, Write, MultiEdit, NotebookEdit, edit_file, write_file, Agent, Task and unknown tools.
- accept: Parser normalizes both Claude Code and Antigravity PreToolUse payloads cleanly without panicking on malformed input.
- verify: cargo test --test guard_parse_tests
- verified: 2026-12-15
- commit: 55a022b
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-020-claude): done — Added the PreToolUse payload parser that turns Claude Code and Antigravity hook JSON into shell, file-edit, subagent or other actions, with case-insensitive field names and a never-failing fallback, plus 34 unit tests.

### T-021 · Implement per-phase guard decision engine for commands and source edits
- status: done
- owner: phase-T-021-claude
- priority: P1 · difficulty: 1 · type: feature · area: hooks
- milestone: T-019
- why: Block premature tests/builds and mid-live-test code edits before they run (DEC-009).
- summary: Evaluate whether a requested shell command or file edit is allowed in the active workflow phase.
- depends: T-020, T-008, T-013
- files: src/guard/rules.rs, tests/guard_rules_tests.rs
- steps:
  1. Create src/guard/rules.rs evaluating Decision (Allow | Block{reason, hint}) from (HookAction, PhaseKind, CompiledConfig, CycleState, freshness of the test stamp).
  2. Implement rules: Off/Done -> Allow; Code -> block ShellCommand matching blocked_in_code; Test -> allow tests and edits, block ShellCommand matching blocked_in_test; Build -> block builds when the test stamp is missing, failed or stale per DEC-019; LiveTest -> block FileEdit when block_edits_in_live_test is true unless the path matches live_edit_allowlist (TODO.md, TODO-archive.md, DOSSIER/, temp logs).
  3. Allow phase commands themselves; the owner-only subcommands are denied earlier by src/guard/protect.rs (T-038).
  4. Add exhaustive matrix tests in tests/guard_rules_tests.rs covering every phase x action combination.
- accept: Guard rules match every phase invariant and pass exhaustive matrix tests.
- verify: cargo test --test guard_rules_tests
- verified: 2026-12-15
- commit: 9ea5503
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-021-claude): done — Added the per-phase guard decision engine: evaluate() blocks test runs in CODE, release builds in TEST, release builds in BUILD without a passing fresh test stamp, and LIVE_TEST source edits outside the allowlist, with an exhaustive phase-by-action matrix test.

### T-022 · Wire phase guard command reading stdin JSON and emitting harness refusal responses
- status: done
- owner: phase-T-022-claude
- priority: P1 · difficulty: 2 · type: feature · area: hooks
- milestone: T-019
- why: Provide the drop-in PreToolUse command invoked by Claude Code and Antigravity hooks, blocking in the harness-native way and never trapping sessions on its own errors (DEC-009).
- summary: Connect stdin parsing and rule evaluation to the phase guard CLI command with fast startup and clear refusal messages.
- final: harness-native deny output, fail-open on every internal error and the sub-10ms budget need care and thorough integration tests
- depends: T-021, T-005, T-035, T-038
- files: src/cmd/guard.rs, tests/guard_cmd_tests.rs
- steps:
  1. Create src/cmd/guard.rs reading stdin, loading the accepted config (accepted::load_accepted, never the working phase.toml) and unlocked state, running protect::evaluate_protect then rules::evaluate, and on Block emitting the harness-native refusal per DEC-009: for Claude Code exit 0 with hookSpecificOutput permissionDecision deny JSON and the reason (never exit 1, which Claude Code treats as non-blocking); for Antigravity its documented blocking response. Allow is exit 0 with no output.
  2. Fail open (exit 0 plus a one-line stderr warning) when there is no accepted config, or on any internal error: invalid config, unreadable or corrupt state, git errors, or malformed stdin. Protection rules still run in OFF and DONE; per-phase rules do not. The guard must never return DEC-006 exit codes 1, 2 or 3 and never runs the prerequisite or integrity checks.
  3. Add integration tests in tests/guard_cmd_tests.rs piping JSON into the compiled binary across all phases: deny JSON on blocks, exit 0 on allows, protection rules in OFF, edits to phase.toml ignored until accepted, and exit 0 fail-open for a broken config, corrupt state file and malformed stdin.
- accept: phase guard blocks forbidden actions per phase with harness-native deny output, fails open on every internal error and outside active cycles, and passes integration tests.
- verify: cargo test --test guard_cmd_tests
- verified: 2026-12-15
- commit: 94c55e6
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-022-claude): done — phase guard now reads the tool call from stdin, applies the protection and per-phase rules against the frozen config, answers blocks with the harness deny JSON at exit 0, and fails open on any internal problem.

### T-023 · [M7] Harness installers (hooks, skill, agents) & shell completions
- status: done
- owner: claude-opus-5.5
- priority: P2 · type: milestone · area: hooks
- goal: One-command onboarding for Claude Code and Antigravity hooks, the orchestrator and worker skill, AGENTS.md rules block, and shell completions
- summary: Add safe installers for Claude Code and Antigravity hooks, shared workflow skills, managed AGENTS.md rules, and shell completions.
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): done — Hook, skill and AGENTS.md installers plus completions are coded and merged; their tests run in the TEST phase.

### T-024 · Implement phase hooks install/uninstall/status for Claude Code and Antigravity
- status: done
- owner: phase-T-024-claude
- priority: P2 · difficulty: 2 · type: feature · area: hooks
- milestone: T-023
- why: Make wiring deterministic hooks into any repo a single safe command alongside todo and dossier (DEC-007).
- summary: Safely install, inspect, and remove phase guard and status hooks in Claude Code and Antigravity config files without disturbing existing hooks.
- final: merging into existing hook configs idempotently without disturbing todo, dossier or user hooks, in two harness formats, needs care
- depends: T-005, T-012, T-034, T-037
- files: src/cmd/hooks.rs, tests/hooks_tests.rs
- steps:
  1. Create src/cmd/hooks.rs supporting install, uninstall and status with --harness claude|antigravity|all; uninstall runs owner::require_owner; status reuses hookcheck::is_installed.
  2. For Claude Code (.claude/settings.json, committed so worker worktrees get it): merge _managed_by='phase' entries into PreToolUse (Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit|Agent|Task -> phase guard) and SessionStart (phase status) preserving all existing todo/dossier/user hooks.
  3. For Antigravity (.agents/hooks.json): merge _managed_by='phase' PreToolUse (shell, edit and subagent tools) and SessionStart entries using atomic writes.
  4. Add tests in tests/hooks_tests.rs verifying idempotent install, preservation of pre-existing todo/dossier hooks, uninstall refusing under piped stdin, and status.
- accept: phase hooks install/uninstall is idempotent, preserves existing todo and dossier hooks, and passes all tests.
- verify: cargo test --test hooks_tests
- verified: 2026-12-15
- commit: 16a67a2
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-024-claude): done — phase hooks install, uninstall and status now merge phase-managed guard and status hooks into Claude Code and Antigravity configs without touching other hooks, with uninstall owner-only.

### T-025 · Implement phase skill install/uninstall with embedded delivery-workflow SKILL.md
- status: done
- owner: phase-T-025-claude
- priority: P2 · difficulty: 1 · type: feature · area: hooks
- milestone: T-023
- why: Give the orchestrator and workers the exact command playbook so they work smoothly with phase gates and dispatch (DEC-007, DEC-015).
- summary: Embed a concise workflow playbook skill and install it into Claude Code and Antigravity skill directories.
- depends: T-005, T-040
- files: src/cmd/skill.rs, src/assets/SKILL.md, tests/skill_tests.rs
- steps:
  1. Author src/assets/SKILL.md: when to use phase, the 5-state cycle, then the contents of src/assets/orchestrator.md and src/assets/worker.md (concatenated at build time with include_str! so the texts never drift).
  2. Create src/cmd/skill.rs installing/uninstalling to .claude/skills/phase/SKILL.md and .agents/skills/phase/SKILL.md (--harness claude|antigravity|all).
  3. Add tests in tests/skill_tests.rs verifying install, overwrite/update, uninstall, and that the installed text contains both playbooks.
- accept: phase skill install/uninstall writes and removes valid SKILL.md files for both harnesses cleanly.
- verify: cargo test --test skill_tests
- verified: 2026-12-15
- commit: d4a2f26
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-025-claude): done — Added phase skill install and uninstall, writing a SKILL.md built at compile time from the header plus both playbooks to the Claude Code and Antigravity skill directories, with 12 integration tests in tests/skill_tests.rs.

### T-026 · Implement phase agents install/check for AGENTS.md and shell completions
- status: done
- owner: phase-T-026-claude
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-023
- why: Match todo and dossier ergonomics so every agent sees phase instructions in AGENTS.md and terminal users get tab completion.
- summary: Add a managed rules block installer for AGENTS.md and tab-completion script generation for PowerShell, Bash, Zsh, and Fish.
- depends: T-005, T-040
- files: src/cmd/agents.rs, src/cmd/completions.rs, tests/agents_completions_tests.rs
- steps:
  1. Create src/cmd/agents.rs implementing install and check for a managed <!-- phase:begin -->...<!-- phase:end --> block in AGENTS.md (replacing in place if present, appending if absent, without touching todo/dossier blocks). The block tells the orchestrator to run `phase help orchestrator`, workers to run `phase help worker`, and states that task workers start only through `phase dispatch`, which sets their model and effort.
  2. Create src/cmd/completions.rs generating completion scripts for powershell, bash, zsh, fish, and elvish via clap_complete.
  3. Add tests in tests/agents_completions_tests.rs covering fresh AGENTS.md, updating an existing block, check drift exit code 1, and completions output.
- accept: phase agents install/check and phase completions work cleanly and pass all tests.
- verify: cargo test --test agents_completions_tests
- verified: 2026-12-15
- commit: 373ab40
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-026-claude): done — phase agents install and check now manage the phase:begin/end block in AGENTS.md (replace in place, append when absent, refuse unpaired markers, check exits 1 on drift), and phase completions prints clap_complete scripts for PowerShell, Bash, Zsh, Fish and Elvish; tests written but not run (TEST phase).

### T-027 · [M8] End-to-end verification, docs & MusicDownloader integration
- status: done
- owner: claude-opus-5.5
- priority: P2 · type: milestone · area: testing
- goal: Full temp-repo lifecycle e2e suite, complete user/agent docs, release binary on PATH, and verified MusicDownloader onboarding
- summary: Prove the whole delivery cycle end to end, document the tool, build the release binary, and verify it live on MusicDownloader.
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, claude-opus-5.5): done — End-to-end suite, docs and the MusicDownloader example are done; remaining live checks continue in M9.

### T-028 · Write full end-to-end delivery lifecycle and linked-worktree integration test suite
- status: done
- owner: phase-T-028-antigravity
- priority: P2 · difficulty: 3 · type: feature · area: testing
- milestone: T-027
- why: Prove every command, gate, HEAD stamp, build bounce-back, and guard block works together as a real compiled binary.
- summary: Exercise the entire CODE -> TEST -> BUILD -> LIVE_TEST -> DONE flow end to end against a temporary git repository and linked worktree.
- final: the end-to-end suite spans every module and its failures can point to bugs anywhere in the tool
- depends: T-009, T-017, T-018, T-022, T-024, T-032, T-035, T-036, T-039, T-040, T-042
- files: tests/e2e_lifecycle.rs
- steps:
  1. Create tests/e2e_lifecycle.rs spinning up a temp git repo with todo and dossier initialized (fake todo/dossier scripts on PATH), a linked worktree, fake test/build/live-check scripts and a fake orca script.
  2. Drive the compiled phase binary through: commands refused before todo/dossier exist -> init -> start (first config accepted) -> dispatch a level-1 and a level-3 task (fake orca receives the DEC-016 model and effort; level-3 dispatches alternate runners) -> guard blocks a direct Agent launch naming a task and a test run in CODE -> advance refused for a task finished under another agent name -> fix -> unmerged worktree blocks advance -> merge -> advance to TEST -> run test fails, fix, passes -> TODO.md commit keeps the stamp fresh -> source commit makes it stale -> re-run test -> advance to BUILD -> run build fails and bounces to CODE -> fix, re-test, build passes -> advance to LIVE_TEST -> guard blocks a source edit, allows TODO.md -> live-check fails -> advance refused until a todo task is added -> advance to DONE (BugsFiled).
  3. Also cover: a loosening phase.toml change refuses the next start; hand-editing state.json makes advance refuse with IntegrityError while the guard still fails open; off and set --force refuse with OwnerRequired under piped stdin.
  4. Assert journal.jsonl holds the complete ordered, hash-chained audit trail and no lock files are left over.
- accept: Full compiled-binary e2e lifecycle test passes cleanly on Windows.
- verify: cargo test --test e2e_lifecycle
- verified: 2026-12-15
- commit: 3f3a0ea
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-028-antigravity): done — Added full end-to-end delivery lifecycle, linked-worktree, guard, config loosening, integrity, and owner-gate integration tests in tests/e2e_lifecycle.rs.

### T-029 · Expand README.md and write AGENTS.md and CLAUDE.md for phase repository
- status: done
- owner: phase-T-029-claude
- priority: P2 · difficulty: 2 · type: chore · area: cli
- milestone: T-027
- why: Make phase self-documenting for both people and AI agents, matching sibling repos todo and dossier.
- summary: Document how to configure, run, and integrate phase across repositories and set up repository rules for future contributors.
- final: the docs must describe every command and rule accurately, which needs an understanding of the whole tool
- depends: T-024, T-025, T-026
- files: README.md, AGENTS.md, CLAUDE.md
- steps:
  1. Expand the README.md covering purpose, that the orchestrator agent runs phase, comparison with todo and dossier, quick start (init, hooks install, skill install, start/dispatch/run/advance), phase.toml schema + presets + [agents] levels, what needs the owner, and exit codes (including the phase guard exception from DEC-009).
  2. Write AGENTS.md with repo build/test commands, zero-panic clippy rules, and embedded todo + dossier + phase agent blocks.
  3. Write CLAUDE.md referencing @AGENTS.md and session-start commands.
- accept: README.md, AGENTS.md, and CLAUDE.md accurately reflect all implemented commands and pass phase agents check.
- verify: cargo test && cargo clippy --all-targets -- -D warnings
- verified: 2026-12-15
- commit: c6e7eb1
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-029-claude): done — README.md now documents the tool as implemented, and AGENTS.md and CLAUDE.md give agents the build rules, house style and session-start commands.

### T-030 · Build release phase.exe, verify live hooks, dispatch and owner check, and write the MusicDownloader example config
- status: done
- owner: phase-T-030-antigravity
- priority: P2 · difficulty: 3 · type: chore · area: hooks
- milestone: T-027
- why: Settle ASM-001, ASM-003 and ASM-004 live and make adopting phase in MusicDownloader a one-step drop-in.
- summary: Produce the optimized release binary, verify real hook enforcement in Antigravity and Claude Code, and prepare the MusicDownloader configuration template.
- final: live verification with real Orca, Antigravity and Claude Code is exploratory and settles open assumptions in DOSSIER
- depends: T-028, T-029
- files: docs/musicdownloader-example.toml, tests/hook_compat_tests.rs
- read: DOSSIER/assumptions/ASM-003-orca-worker-start-accepts-the-default-runner-model.md, DOSSIER/assumptions/ASM-004-agent-shell-tools-run-without-a-console-on-stdin-i.md
- steps:
  1. Author docs/musicdownloader-example.toml wiring uv run music-dl dev check, dev build-all, dev merge-worktrees --audit and dev live-report, with the DEC-016 [agents] defaults.
  2. Add tests/hook_compat_tests.rs validating docs/musicdownloader-example.toml parses with PhaseConfig and checking recorded live Antigravity and Claude Code PreToolUse payloads (shell, edit and subagent tools) parse correctly.
  3. Live checks with the release binary: phase dispatch for every default level and runner through real Orca (settles ASM-003; record the outcome with dossier confirm or refute); phase off from a Claude Code PowerShell tool and an Antigravity run_command call must refuse with OwnerRequired (settles ASM-004); an Antigravity PreToolUse deny (settles ASM-001).
  4. Build cargo build --release and verify phase.exe --version, cargo fmt --check, cargo clippy --all-targets -- -D warnings, and full cargo test pass.
- accept: Release binary builds cleanly, the example config validates, live hook, dispatch and owner checks are verified and recorded in DOSSIER, and all checks pass.
- verify: cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
- verified: 2026-12-15
- commit: e8844b3
- by: Reynan Henry Tandoyo
- note (2026-12-15, antigravity): added
- note (2026-12-15, phase-T-030-antigravity): done — Example config and hook compatibility tests are merged; release build and Claude Code live checks passed, and the Antigravity and real-dispatch live checks moved to T-047.

### T-031 · [M6] Mixed-model worker dispatch per todo level
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: dispatch
- goal: phase dispatch starts every task worker with the model and effort of the task's level, mixing Claude and Antigravity workers, and the gates refuse tasks finished without a matching dispatch (DEC-016)
- summary: Let the orchestrator start each task's worker through phase, which picks a Claude or Gemini model that fits the task's level and records it, so the cycle cannot advance past work done by the wrong model.
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): done — Worker selection and phase dispatch are coded and merged; their tests run in the TEST phase.

### T-032 · Refuse every command unless todo and dossier are initialized
- status: done
- owner: phase-T-032-claude
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-006
- why: phase only works in repositories that also use todo and dossier (DEC-012).
- summary: Check before each command that the repository has a task list and a project dossier, and refuse with clear setup instructions when one is missing.
- depends: T-003, T-005
- files: src/prereq.rs, src/cmd/mod.rs, tests/prereq_tests.rs
- read: DOSSIER/decisions/DEC-012-phase-requires-initialized-todo-and-dossier-in-the.md
- steps:
  1. Create src/prereq.rs with check_prerequisites(repo_dir) that runs `todo where --json` and `dossier where --json` directly with std::process::Command (no shell; CREATE_NO_WINDOW on Windows) in repo_dir; a tool is ready only when it exits 0 and its JSON has "ok": true.
  2. Return PhaseError::PrereqMissing (exit 2) naming each missing tool with its fix: `todo init` for todo, `dossier init --code <CODE>` for dossier; a tool missing from PATH gives the same error with an install hint.
  3. Call check_prerequisites in the command dispatch before every command except version, help, completions and guard; guard must never run it.
  4. Add tests in tests/prereq_tests.rs with fake `todo` and `dossier` scripts first on PATH: both ready passes, each missing one gives exit 2 with its hint, guard and version skip the check.
- accept: Every phase command except version, help, completions and guard refuses with exit 2 and the fix command when todo or dossier is not initialized, and the tests pass.
- verify: cargo test --test prereq_tests
- verified: 2026-12-15
- commit: a12f279
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-032-claude): done — phase now refuses every command except version, help, completions and guard unless todo and dossier report ready, with the install hint or init fix for each tool that is not.

### T-033 · Implement the todo CLI adapter (task level, status, finisher, open tasks, brief, highest ID)
- status: done
- owner: phase-T-033-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: state-machine
- milestone: T-014
- why: Gates, defer and dispatch read tasks only through todo's public JSON commands, never TODO.md itself (DEC-012, DEC-016, DEC-018).
- summary: Give phase one small module that asks the todo tool about tasks: their level, status, who finished them, which are open, the work order text and the newest task number.
- final: the worker must learn todo's JSON shapes from todo schema and real output before writing the adapter
- depends: T-003
- files: src/todo_cli.rs, tests/todo_cli_tests.rs
- read: DOSSIER/decisions/DEC-012-phase-requires-initialized-todo-and-dossier-in-the.md, DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md
- steps:
  1. Run `todo schema`, `todo show <id> --json`, `todo list --json` and `todo brief <id>` in this repo to learn the output shapes; deserialize only the fields phase needs with serde and ignore unknown fields.
  2. Create src/todo_cli.rs running todo directly with std::process::Command (no shell, CREATE_NO_WINDOW) and exposing task(id) -> TaskInfo {id, title, status, owner, done_by (agent of the done note), difficulty: Option<u8>, milestone}, open_tasks() (status open, claimed or blocked; milestones, questions and ideas excluded), brief(id) -> String and max_task_id() -> u32.
  3. Map a missing task to PhaseError::GateRefused naming the ID, and a failing or unparsable todo call to PhaseError::CommandFailed with todo's error message.
  4. Add tests in tests/todo_cli_tests.rs against a fake todo script that prints recorded JSON samples, covering each function, a missing task and malformed output.
- accept: phase reads task level, status, finisher, open tasks, brief and the highest task ID through todo's JSON output with clear errors, and the tests pass.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-15
- commit: 64a10c3
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-033-antigravity): done — Implemented the todo CLI adapter in src/todo_cli.rs (task, open_tasks, brief, max_task_id) with recorded-JSON integration tests in tests/todo_cli_tests.rs.

### T-034 · Implement the owner-only terminal check for off, set --force, repair, config accept and hooks uninstall
- status: done
- owner: phase-T-034-claude
- priority: P1 · difficulty: 1 · type: feature · area: state-machine
- milestone: T-014
- why: Agents run phase; only a person at a real terminal may loosen rules or bypass enforcement (DEC-015, ASM-004).
- summary: Make the few commands that switch enforcement off or loosen rules work only when a person types a confirmation word in a real terminal, and tell agents the exact command to hand to the owner.
- depends: T-003
- files: src/owner.rs, tests/owner_tests.rs
- read: DOSSIER/decisions/DEC-015-phase-is-operated-by-the-orchestrator-agent-agent.md, DOSSIER/assumptions/ASM-004-agent-shell-tools-run-without-a-console-on-stdin-i.md
- steps:
  1. Create src/owner.rs with require_owner(action: &str, owner_command: &str) -> Result<(), PhaseError> that refuses unless std::io::IsTerminal reports both stdin and stderr as terminals.
  2. When both are terminals, print the action on stderr and ask for the confirmation word `yes-<action>` (for example `yes-off`); any other input refuses.
  3. Refuse with PhaseError::OwnerRequired (exit 1) whose hint is owner_command, the exact command line the owner runs in their own terminal, so an agent can pass it on.
  4. Add tests in tests/owner_tests.rs that run a small test binary or the compiled phase with piped stdin and assert OwnerRequired with the hint, and a unit test for the confirmation-word comparison.
- accept: Owner-only actions run only after the typed confirmation in an interactive terminal and otherwise refuse with exit 1 and the owner's command line; tests pass.
- verify: cargo test --test owner_tests
- verified: 2026-12-15
- commit: 81b485f
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-034-claude): done — Added require_owner, which refuses with OwnerRequired (exit 1, hint = owner command) unless stdin and stderr are terminals and the owner types yes-<action>, plus unit and piped-stdin tests.

### T-035 · Freeze the accepted phase.toml per cycle, classify changes as stricter or loosening, and add phase config accept|diff
- status: done
- owner: phase-T-035-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: config
- milestone: T-006
- why: Agents must not weaken the rules by editing phase.toml, while stricter changes need no owner (DEC-017).
- summary: Keep a frozen copy of the rules for each cycle, accept stricter rule changes automatically at the next cycle, and require the owner for any change that loosens the rules.
- final: classifying config changes as stricter or loosening needs judgment for each key, beyond the written table
- depends: T-008, T-012, T-034
- files: src/accepted.rs, src/cmd/config.rs, tests/accepted_tests.rs
- read: DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md
- steps:
  1. Create src/accepted.rs storing the accepted copy at <git-common-dir>/phase/config.accepted.toml with atomic writes, with load_accepted() returning the compiled accepted config or None.
  2. Implement classify(old, new) -> Vec<Change{key, kind: Stricter|Neutral|Loosening}> per DEC-017: blocked patterns or presets added, clean_ignore or live_edit_allowlist entries removed, a check turned on = Stricter; target_branch or a launch template changed = Neutral; test_cmd, build_cmd or live_check_cmd changed, blocked patterns or presets removed, ignore or allowlist entries added, a check turned off, or any [agents] entry changed = Loosening.
  3. Implement accept_for_start(): no accepted copy yet -> accept and report first_accept; only Stricter or Neutral changes -> accept and report them; any Loosening -> GateRefused listing each loosening key with the owner command `phase config accept`.
  4. Create src/cmd/config.rs with `phase config accept` (require_owner, show the classified changes, then copy) and `phase config diff` (open to agents, prints the classified changes, JSON with --json).
  5. Add tests in tests/accepted_tests.rs for every change kind, first accept, refusal on loosening, and that editing or deleting phase.toml leaves the accepted copy in force.
- accept: phase uses only the accepted copy, accepts stricter or neutral changes at start, refuses loosening changes until the owner accepts them, and the tests pass.
- verify: cargo test --test accepted_tests
- verified: 2026-12-15
- commit: 46d80b7
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-035-antigravity): done — Implemented frozen config.accepted.toml storage, DEC-017 stricter/neutral/loosening change classification, accept_for_start, phase config accept|diff commands, and integration tests.

### T-036 · Hash-chain the journal and state, and add phase repair
- status: done
- owner: phase-T-036-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: concurrency
- milestone: T-010
- why: Hand edits of the state or journal must stop every gate until the owner repairs them, while the guard keeps failing open (DEC-017, DEC-009).
- summary: Link every journal entry and the state file with fingerprints, so phase notices when they were changed by hand and stops the cycle until the owner repairs it.
- final: the hash chain must fit the locking and atomic write design of the state store, which needs design choices inside the task
- depends: T-013, T-034
- files: src/integrity.rs, src/state.rs, src/cmd/repair.rs, tests/integrity_tests.rs
- read: DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md
- steps:
  1. Create src/integrity.rs with sha2: entry_hash = sha256(prev_hash + canonical JSON of the entry without its hash fields); state_hash = sha256(canonical JSON of the state without journal_head).
  2. Extend StateStore::mutate_locked in src/state.rs so every mutation appends a journal entry with prev_hash, state_hash and its own hash, and stores that hash as journal_head in state.json, all under the same lock.
  3. Implement verify(store) -> Result<(), PhaseError::IntegrityError{reason}> recomputing the chain and comparing it with journal_head and the state hash; read_unlocked() used by the guard must never call it.
  4. Create `phase repair` in src/cmd/repair.rs: require_owner, print what does not match, rebuild the chain from the current state and journal, and append a journal entry recording the repair.
  5. Add tests in tests/integrity_tests.rs: an untouched chain verifies; editing state.json, or editing, deleting or reordering a journal line, is detected; repair restores verification and is journaled.
- accept: Any hand edit of state.json or journal.jsonl is detected by verify, phase repair restores a valid chain under owner confirmation, and the tests pass.
- verify: cargo test --test integrity_tests
- verified: 2026-12-15
- commit: 64f7a5f
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-036-antigravity): forced claim (files held by T-005)
- note (2026-12-15, claude-opus-5.5): forced set (owner was phase-T-036-antigravity)
- note (2026-12-15, phase-T-036-antigravity): done — Implemented SHA-256 hash-chained state and journal integrity verification, locked journaled mutation, owner-only phase repair, and integration tests.

### T-037 · Detect whether the phase guard hook is installed, and whether an edit would remove it
- status: done
- owner: phase-T-037-claude
- priority: P1 · difficulty: 1 · type: feature · area: hooks
- milestone: T-019
- why: Every gate refuses unless the phase guard hook is installed, and the guard blocks edits that remove it (DEC-017).
- summary: Read the agent tool settings files to tell whether the phase guard hook is in place, and whether a planned edit would take it out.
- depends: T-003
- files: src/hookcheck.rs, tests/hookcheck_tests.rs
- read: DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md, DOSSIER/assumptions/ASM-001-antigravity-workspace-pretooluse-hooks-agents-hook.md
- steps:
  1. Create src/hookcheck.rs with is_installed(repo_root, Harness::Claude|Antigravity) -> Result<bool>: parse .claude/settings.json and .claude/settings.local.json, or .agents/hooks.json, with serde_json and return true when a PreToolUse hook command runs `phase guard`.
  2. Treat a missing file as not installed and malformed JSON as not installed, keeping the parse error as the reason.
  3. Add removes_guard(path, current_text, edit) -> bool where edit is Replace{old, new} or Write{content}: true when path is one of those config files, current_text contains a phase guard command, and the text after the edit does not.
  4. Add tests in tests/hookcheck_tests.rs: installed and missing in both harness formats, malformed JSON, an Edit that only changes another hook (false), and an Edit or Write that drops the phase guard entry (true).
- accept: hookcheck reports the phase guard hook correctly for both harnesses and detects edits that would remove it, and the tests pass.
- verify: cargo test --test hookcheck_tests
- verified: 2026-12-15
- commit: b2233b1
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-037-claude): done — Added hookcheck::is_installed for Claude Code and Antigravity PreToolUse hooks (nested and flat shapes, malformed JSON reported as a config error) and hookcheck::removes_guard, which flags Edit and Write changes that would drop the phase guard entry, with tests for both.

### T-038 · Add guard protection rules: owner-only commands, direct worker launches, phase.toml, state folder and hook configs
- status: done
- owner: phase-T-038-claude
- priority: P1 · difficulty: 2 · type: feature · area: hooks
- milestone: T-019
- why: The guard turns away the obvious ways an agent could switch enforcement off or start a task worker without phase dispatch, before they run (DEC-015, DEC-016, DEC-017).
- summary: Block agents from running owner-only phase commands, from starting task workers without phase dispatch, and from editing the rules, the phase state or the hook settings.
- final: the protection regexes must block real bypasses without false positives, which needs judgment and careful tests
- depends: T-020, T-037, T-008
- files: src/guard/protect.rs, tests/guard_protect_tests.rs
- read: DOSSIER/decisions/DEC-015-phase-is-operated-by-the-orchestrator-agent-agent.md, DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md, DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md
- steps:
  1. Create src/guard/protect.rs with evaluate_protect(action, ctx) -> Decision, run before the per-phase rules in every phase (OFF and DONE included) whenever an accepted config exists.
  2. Owner-only: deny a ShellCommand whose text anywhere matches `phase` or `phase.exe` followed by off, set with --force, repair, `config accept` or `hooks uninstall`, also inside `orca terminal send` or `orca agent send`; the reason tells the agent to hand that command to the owner.
  3. Direct worker launches: deny a SpawnSubagent (Claude Code Agent or Task tool) whose prompt or description contains a todo task ID (regex T-[0-9]+), and a ShellCommand running `orca orchestration worker-start`, `orca agent launch` or `orca worktree create` with --agent whose text contains a task ID; the reason is `use: phase dispatch <id>`. Allow both when no task ID appears.
  4. Protected files: deny a FileEdit of phase.toml while the phase is CODE, TEST, BUILD or LIVE_TEST; any FileEdit under <git-common-dir>/phase/; a ShellCommand whose text names that folder (`.git/phase` or the resolved absolute path); and a FileEdit of a hook config when hookcheck::removes_guard is true.
  5. Add table tests in tests/guard_protect_tests.rs for every rule, including allowed look-alikes (phase status, an Agent call without a task ID, an edit of another hook, phase.toml edits while OFF).
- accept: Every protection rule denies its target actions with a clear reason, allows the look-alikes, and the tests pass.
- verify: cargo test --test guard_protect_tests
- verified: 2026-12-15
- commit: 4c959bb
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-038-claude): done — Added the guard protection rules that refuse owner-only phase commands, direct task worker launches, edits of phase.toml during a cycle, the .git/phase state folder and edits that remove the guard hook, with table tests for each rule and its look-alikes.

### T-039 · Implement phase defer for in-scope tasks that todo shows as blocked
- status: done
- owner: phase-T-039-claude
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-014
- why: The orchestrator needs a way past a task that waits on a person without being able to empty the cycle scope (DEC-015).
- summary: Let the orchestrator move a task that is blocked on a person out of the current cycle, with a reason that is recorded and shown in the cycle summary.
- depends: T-017, T-033
- files: src/cmd/defer.rs, tests/defer_tests.rs
- read: DOSSIER/decisions/DEC-015-phase-is-operated-by-the-orchestrator-agent-agent.md
- steps:
  1. Create src/cmd/defer.rs implementing `phase defer <id> --reason <text>`, allowed only in CODE and TEST, only for in-scope tasks whose todo status is blocked (todo_cli::task); refuse other tasks with GateRefused and the hint to block the task in todo first when it waits on a person.
  2. Record Deferral {task, reason, agent, at} in CycleState.deferred under the lock and append a journal entry.
  3. Wire defer into src/cmd/mod.rs and add tests in tests/defer_tests.rs with a fake todo script: blocked task deferred, open task refused, wrong phase refused, journal entry written.
- accept: phase defer moves only blocked in-scope tasks out of the cycle, records each deferral in state and journal, and the tests pass.
- verify: cargo test --test defer_tests
- verified: 2026-12-15
- commit: c6a7975
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-039-claude): done — Implemented phase defer in src/cmd/defer.rs: it moves an in-scope task that todo shows as blocked out of a CODE or TEST cycle, records a Deferral and a chained defer journal entry under the state lock, and refuses everything else with GateRefused; tests/defer_tests.rs covers the blocked, open, wrong-phase, scope, duplicate and journal cases.

### T-040 · Add next-step hints to every answer and phase help orchestrator|worker
- status: done
- owner: phase-T-040-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: cli
- milestone: T-014
- why: Agents operate phase, so each answer must name the exact next commands and each refusal the command that fixes every unmet condition (DEC-015).
- summary: Make every phase answer tell the agent what to run next, and add short built-in playbooks for the orchestrator and for workers.
- final: the next-step rules and the two playbooks are prose plus logic that needs judgment about what agents need
- depends: T-016, T-017, T-018
- files: src/next.rs, src/cmd/help.rs, src/assets/orchestrator.md, src/assets/worker.md, tests/next_help_tests.rs
- read: DOSSIER/decisions/DEC-015-phase-is-operated-by-the-orchestrator-agent-agent.md, DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md
- steps:
  1. Create src/next.rs with next_steps(state, config, gate_result, ready_tasks) -> Vec<String>: CODE with ready in-scope tasks -> `phase dispatch <id>` for each; CODE with none left -> `phase advance`; TEST -> `phase run test` then `phase advance`; BUILD -> `phase run build` then `phase advance`; LIVE_TEST -> `phase run live-check`, `todo add` for each failure, `phase advance`; DONE -> `phase start`.
  2. Give every GateRefused reason a fix command (for example `git merge <branch>`, `phase run test`, `phase dispatch T-012`, the owner command for owner-only fixes) and fill the envelope's next field and error fixes from them.
  3. Author src/assets/orchestrator.md (the cycle, the command loop, dispatch and levels, defer, what needs the owner) and src/assets/worker.md (rules per phase, claiming and finishing the dispatched task under the given todo agent name, no tests in CODE, no source edits in LIVE_TEST), each under 80 lines.
  4. Create src/cmd/help.rs: `phase help orchestrator` and `phase help worker` print the embedded texts (include_str!); `phase help` lists the topics and the commands.
  5. Add tests in tests/next_help_tests.rs: the next field for each phase in JSON, a fix command on every refusal reason, and both help topics.
- accept: Every JSON answer carries exact next commands, every refusal names its fixes, both playbooks print, and the tests pass.
- verify: cargo test --test next_help_tests
- verified: 2026-12-15
- commit: 38e108a
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-040-antigravity): done — Implemented next_steps/blocker_fixes/next_from_error in src/next.rs, phase help [orchestrator|worker] with embedded playbooks under 80 lines, and integration tests in tests/next_help_tests.rs.

### T-041 · Implement worker selection per level: candidates, least-used runner, --runner and fallback order
- status: done
- owner: phase-T-041-claude
- priority: P1 · difficulty: 1 · type: feature · area: dispatch
- milestone: T-031
- why: Each task must get a model and effort that fit its level, spread across Claude and Antigravity workers (DEC-016).
- summary: Pick which model and agent tool should work on a task from its level, how often each tool was used this cycle, and an optional choice by the orchestrator.
- depends: T-008
- files: src/dispatch/mod.rs, src/dispatch/select.rs, tests/select_tests.rs
- read: DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md
- steps:
  1. Create src/dispatch/mod.rs and src/dispatch/select.rs with select(level, candidates, usage: BTreeMap<runner, u32>, requested: Option<runner>) -> Result<Vec<Candidate>, PhaseError> returning candidates in the order to try.
  2. Level 5, a missing level or a level without candidates -> GateRefused (for level 5 the hint is `todo split <id>`); a requested runner outside the level's list -> GateRefused; a requested runner in the list goes first; otherwise order by usage ascending, ties in phase.toml order; the remaining candidates follow as fallbacks.
  3. Add tests in tests/select_tests.rs with the DEC-016 defaults: level 1 gives only claude haiku xhigh; levels 2 to 4 alternate claude and antigravity as usage grows; --runner honoured; --runner outside the list refused; level 5 refused.
- accept: select returns the DEC-016 candidates in balanced order with correct refusals, and the tests pass.
- verify: cargo test --test select_tests
- verified: 2026-12-15
- commit: 2609718
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-041-claude): done — Added select(), which orders a level's allowed workers for a task: a --runner choice first, then least-used runner with phase.toml ties, with level 5, missing-level, no-worker and outside-runner refusals; tests cover the DEC-016 defaults, alternation, --runner and every refusal.

### T-042 · Implement phase dispatch and phase model: start the task worker through Orca with the selected model and effort
- status: done
- owner: phase-T-042-claude
- priority: P1 · difficulty: 3 · type: feature · area: dispatch
- milestone: T-031
- why: phase dispatch is the one way to start a task worker, so every task runs on a model that fits its level and leaves a dispatch record for the gates (DEC-016, ASM-003).
- summary: Start the worker for a task through Orca with the right model and reasoning level, fall back to the other agent tool if one is unavailable, and record the dispatch so the cycle can check it later.
- final: dispatch joins todo, Orca, state and fallback handling, and the Orca launch arguments are still an open assumption (ASM-003)
- depends: T-041, T-033, T-013, T-015, T-017
- files: src/cmd/dispatch.rs, tests/dispatch_tests.rs
- read: DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md, DOSSIER/assumptions/ASM-003-orca-worker-start-accepts-the-default-runner-model.md
- steps:
  1. Implement `phase dispatch <id> [--runner claude|antigravity]` in src/cmd/dispatch.rs, allowed in CODE and TEST for in-scope tasks that are open and not deferred; read the level with todo_cli::task, then call select() with this cycle's usage counts from the dispatch records.
  2. Write the work order to <git-common-dir>/phase/briefs/<id>.md: the worker rules (src/assets/worker.md if present, else a short inline rule list), the fixed todo agent name phase-<id>-<runner> to use as TODO_AGENT, then the output of todo brief <id>.
  3. Launch through runner.rs with the runner's launch template from the accepted config, default `orca orchestration worker-start --agent {runner} --model {model} --effort {effort} --spec-file {brief} --task-title "{id}: {title}" --worktree new-child --name {id_lower} --json`; first check the runner is listed by `orca agent installed`; without Orca, refuse with an install hint.
  4. On a missing runner or failed launch, try the next candidate and journal why; when all fail, refuse listing each error.
  5. Record DispatchRecord {task, level, runner, model, effort, agent_name, orca_dispatch_id, at} in state under the lock, append a journal entry, and print the record plus next steps.
  6. Implement `phase model <id>`: print the selection (runner, model, effort and fallbacks) without launching or recording anything.
  7. Add tests in tests/dispatch_tests.rs with a fake orca script first on PATH that records its arguments: arguments per level, balancing across two dispatches, fallback when the first runner fails, refusal for level 5, deferred and claimed tasks, and the record in state.
- accept: phase dispatch launches workers with the DEC-016 model and effort per level, balances and falls back between runners, records every dispatch, phase model previews it, and the tests pass.
- verify: cargo test --test dispatch_tests
- verified: 2026-12-15
- commit: 398e81b
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-042-claude): done — phase dispatch now starts a task's worker through Orca with the level's model and effort, falls back to the other runner when one is missing or fails (journaled), writes the work order and records the dispatch; phase model previews the choice; tests in tests/dispatch_tests.rs use a fake orca on PATH and wait for TEST.

### T-043 · Wire next-step hints into every command answer and error
- status: done
- owner: phase-T-043-claude
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-014
- why: DEC-015 requires every answer to name the exact next commands; T-040 built the helpers but no command fills Report.next yet.
- summary: Make every phase answer, success or refusal, end with the exact commands the agent should run next.
- depends: T-040, T-017
- files: src/cmd/mod.rs, src/cmd/status.rs, tests/next_wiring_tests.rs
- read: src/next.rs, src/gates.rs, DOSSIER/decisions/DEC-015-phase-is-operated-by-the-orchestrator-agent-agent.md
- steps:
  1. In src/cmd/status.rs, build Report.next with next::next_steps(state, config, gate blockers, ready in-scope tasks from todo) instead of the minimal hints, reusing the data run_in already collects.
  2. In src/cmd/mod.rs, after a successful start, advance, back, run, defer, dispatch, set or off whose Report.next is empty, fill it with the next field of status::run for the same Ctx; if that status call fails, keep the report unchanged.
  3. In src/cmd/mod.rs report_error, pass next::next_from_error(error) to output::print_err instead of an empty list.
  4. Add tests in tests/next_wiring_tests.rs running the compiled binary in a temp repo with fake todo and dossier scripts: status --json has a non-empty next in OFF (phase start) and in CODE, and a gate refusal prints its fix commands in the JSON error.
- accept: Every cycle command answer and every refusal carries exact next commands in JSON and human output, and the tests pass.
- verify: cargo test --test next_wiring_tests
- verified: 2026-12-15
- commit: 3db8164
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-043-claude): done — status builds next from next_steps and the non-empty next flows into every state-changing answer and error; tests added but not yet run (TEST phase).

### T-044 · [M9] Cycle 1 live-test follow-ups
- status: done
- owner: claude-opus-5.5
- priority: P1 · area: testing
- type: milestone
- goal: Fix the problems the first live test of the release binary found and finish the live checks that need real Antigravity and Orca runs
- summary: Bugs and open live checks found when the finished phase binary was first tried for real.
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): done — M9 done: guard blocks configured commands without presets, owner refusals name the next step, Antigravity agents are really guarded (toolCall parser, strict deny, user-level hook), Neon level 4 defaults to high, and every assumption is settled.

### T-045 · Guard blocks the configured test_cmd and build_cmd even when no preset matches
- status: done
- owner: phase-T-045-claude
- priority: P1 · difficulty: 1 · type: bug · area: hooks
- milestone: T-044
- why: Live test: in a repo with no detected stack, phase init writes presets = [] and the guard then allows cargo test and cargo build --release in CODE, so nothing stops a premature test or build (DEC-009, DEC-020).
- summary: Make the guard always block the repository's own test and build commands in the right phases, not only the commands known from presets.
- files: src/config.rs, tests/config_tests.rs, tests/guard_cmd_tests.rs
- steps:
  1. In CompiledConfig::compile, add a regex that matches the configured test_cmd and build_cmd (regex::escape of the trimmed command, matched at a command start) to blocked_in_code, and build_cmd to blocked_in_test, when they are set.
  2. Do not add live_check_cmd, and keep static checks (DEC-020) unaffected unless they equal test_cmd or build_cmd.
  3. Add tests in tests/config_tests.rs: presets = [] with test_cmd = "cargo test" blocks cargo test in CODE; build_cmd is blocked in CODE and TEST; cargo check stays allowed.
- accept: With no presets, the guard's compiled config still blocks the configured test and build commands in the right phases, and the tests pass.
- verify: cargo test --test config_tests
- verified: 2026-12-15
- commit: c5a3224
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-045-claude): done — Configured test_cmd and build_cmd are now blocked by the guard in CODE (and build_cmd in TEST) even with no preset, with tests in tests/config_tests.rs.

### T-046 · Owner-only refusals and guard denials name the next step cleanly
- status: done
- owner: phase-T-046-claude
- priority: P2 · difficulty: 1 · type: bug · area: cli
- milestone: T-044
- why: Live test: owner_required errors carry the owner command only in hint, with empty fixes and next, and guard reasons repeat 'use:' (Instead: use: phase dispatch T-001), against DEC-015's exact-next-step contract.
- summary: Make refusals of owner-only commands tell the agent exactly what to hand to the owner, and tidy the guard's refusal wording.
- files: src/owner.rs, src/guard/protect.rs, tests/owner_tests.rs, tests/guard_protect_tests.rs
- steps:
  1. In src/owner.rs, put the owner command into the error's fixes as well as its hint (for example: ask the owner to run in their terminal: phase off).
  2. In src/guard/protect.rs, remove the duplicated 'use:' so a reason reads 'Instead: phase dispatch T-001'.
  3. Update tests/owner_tests.rs to assert the fixes entry.
- accept: owner_required errors list the owner command in fixes and next, guard reasons have no doubled wording, and the tests pass.
- verify: cargo test --test owner_tests --test guard_protect_tests
- verified: 2026-12-15
- commit: 14d0681
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-046-claude): done — Owner-only refusals carry the owner command as hint and fix, and the guard direct-launch hint no longer repeats 'use:'; check, clippy and fmt pass, tests not run (CODE phase).

### T-047 · Finish live checks: real phase dispatch through Orca, Antigravity hook deny and TTY
- status: done
- owner: claude-opus-5.5
- priority: P2 · difficulty: 3 · type: chore · area: testing
- milestone: T-044
- why: ASM-001, ASM-003 and ASM-004 are only partly settled: Antigravity hooks.json enforcement, phase dispatch end to end (claude-fable-5-2 high and gemini-4-neon xhigh never launched; the default launch template uses --worktree new-child, which assumes the Orca workspace is the repo), and Antigravity run_command having no TTY are unverified.
- summary: Try phase for real inside Antigravity and through Orca to confirm the parts that could not be checked from Claude Code.
- final: exploratory live checks inside Antigravity and Orca that settle open assumptions
- files: docs/live-checks.md
- read: DOSSIER/assumptions/ASM-001-antigravity-workspace-pretooluse-hooks-agents-hook.md, DOSSIER/assumptions/ASM-003-orca-worker-start-accepts-the-default-runner-model.md, DOSSIER/assumptions/ASM-004-agent-shell-tools-run-without-a-console-on-stdin-i.md
- steps:
  1. In a scratch repo with todo, dossier and phase set up and phase hooks install run, open Antigravity and confirm a PreToolUse deny (for example cargo test in CODE) and that phase off from run_command refuses with owner_required.
  2. From an Orca-managed workspace of that repo, run phase dispatch for a level-4 task (claude-fable-5-2 high) and with --runner antigravity (gemini-4-neon xhigh), and check the worker starts with that model and effort.
  3. Write the results to docs/live-checks.md and settle each assumption with dossier confirm or dossier refute.
- accept: ASM-001, ASM-003 and ASM-004 are confirmed or refuted in DOSSIER with recorded evidence in docs/live-checks.md.
- verify: dossier check
- verified: 2026-12-15
- commit: 025a6e7
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): done — Live checks done: real phase dispatch through Orca works (Fable high, Neon medium/low/high), Orca refuses Neon xhigh (DEC-021), and Antigravity only loads user-level hooks (DEC-022); ASM-001 and ASM-003 refuted, ASM-004 confirmed.

### T-048 · Guard reads Antigravity's toolCall payload and answers with decision deny
- status: done
- owner: phase-T-048-antigravity
- priority: P0 · difficulty: 2 · type: bug · area: hooks
- milestone: T-044
- why: Live check T-047: an Antigravity worker ran cargo test, cargo build --release and edited phase.toml in CODE. Antigravity sends {toolCall:{name,args}} and only honors {decision: deny}; phase guard expected tool_name/tool_input, failed open on every call and answered decision block (refutes ASM-001).
- summary: Make the guard actually block Antigravity agents by reading the payload Antigravity really sends and answering in the form it accepts.
- final: two source files and two test files: parser plus harness output
- files: src/guard/parse.rs, src/cmd/guard.rs, tests/guard_parse_tests.rs, tests/hook_compat_tests.rs, tests/guard_cmd_tests.rs
- steps:
  1. In src/guard/parse.rs, when the root object has a toolCall object (key matched like the others, so toolCall, tool_call and ToolCall are the same), take the tool name from its name field and the tool input from its args field (an object, or a JSON string holding one); keep the root cwd. Keep the existing tool_name/tool_input shape working for Claude Code. Update the module doc comment: the Antigravity shape is no longer an assumption, it is the documented contract.
  2. In src/cmd/guard.rs, make the Antigravity denial exactly {"decision":"deny","reason":"<denial text>"} with no other keys (Antigravity parses hook stdout strictly; deny, not block). Claude Code output stays unchanged. Update the doc comment on denial and the unit tests in that file.
  3. Add tests in tests/guard_parse_tests.rs for the documented payloads: {"conversationId":"c","workspacePaths":["C:/w"],"hookEventName":"PreToolUse","cwd":"C:/w","toolCall":{"id":"t1","name":"run_command","args":{"CommandLine":"cargo test","Cwd":"C:/w"}},"stepIdx":3} parses as a ShellCommand "cargo test" with cwd C:/w, and an edit_file / write_to_file / replace_file_content call with TargetFile and content fields parses as a FileEdit with that path.
  4. Update tests/hook_compat_tests.rs so its Antigravity cases send the toolCall shape and assert the stdout JSON is exactly {"decision":"deny","reason":...} for a blocked command in CODE.
- accept: The documented Antigravity payload for cargo test in CODE is denied with stdout exactly {decision: deny, reason: ...}; Claude Code behaviour is unchanged; the tests pass.
- verify: cargo test --test guard_parse_tests --test hook_compat_tests --test guard_cmd_tests
- verified: 2026-12-15
- commit: befcfe1
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-048-antigravity): done — Updated guard parser for Antigravity toolCall payloads and strict decision deny output with tests.

### T-049 · Install the Antigravity guard in the user-level hooks file too (DEC-022)
- status: done
- owner: phase-T-049-antigravity
- priority: P0 · difficulty: 3 · type: bug · area: hooks
- milestone: T-044
- why: Live check T-047: Orca starts each Antigravity worker with its own app-data folder, so worktrees are never trusted and .agents/hooks.json never loads; the guard is never called. A named phase group in ~/.gemini/config/hooks.json does load and blocked cargo test (DEC-022).
- summary: Make Antigravity workers really guarded by also installing phase's hook in the user-level Antigravity hooks file, and make the gates and guard require and protect it.
- final: hook install, gate and guard must change together for DEC-022
- files: src/hookcheck.rs, src/cmd/hooks.rs, src/gates.rs, src/guard/protect.rs, .cargo/config.toml, tests/hookcheck_tests.rs, tests/hooks_tests.rs, tests/gates_tests.rs
- read: DOSSIER/decisions/DEC-022-antigravity-guard-is-also-installed-in-the-user-lev.md, DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md, docs/live-checks.md
- steps:
  1. In src/hookcheck.rs add pub fn antigravity_user_hooks_path() -> Option<PathBuf>: the PHASE_ANTIGRAVITY_USER_HOOKS environment variable when set and non-empty (a full file path), else USERPROFILE (then HOME) joined with .gemini/config/hooks.json, else None. Add pub fn is_user_level_installed(path: &Path) -> Result<bool, PhaseError>: true when the file is a JSON object whose top-level key "phase" holds {"PreToolUse": [...]} with an entry (nested hooks[] or flat command) that runs phase guard; a missing file is false; invalid JSON is a ConfigError. Antigravity reads every top-level key of that file as a named hook group (Orca keeps its own group "orca-status" there).
  2. In src/cmd/hooks.rs, for the antigravity harness: install also writes the named group "phase" = {"PreToolUse": [{"matcher": <same matcher as .agents/hooks.json>, "hooks": [{"type": "command", "command": "phase guard --harness antigravity", "timeout": 30}]}]} into the user-level file (create parent folders; write through src/atomic.rs; keep every other top-level key byte-for-byte as JSON values; idempotent: report changed=false when already equal). No SessionStart entry in the user-level file. uninstall removes only the "phase" key (leave the file, even if it becomes {}). status reports the user-level file and whether it is installed as a second entry for antigravity. Report each file in the JSON data like the existing entries; refuse with a clear error when antigravity_user_hooks_path() is None.
  3. In src/gates.rs check_hooks: when config_uses_antigravity, also require is_user_level_installed(antigravity_user_hooks_path) with the blocker "phase guard hook is not installed for Antigravity (user-level ~/.gemini/config/hooks.json)" and fix "phase hooks install".
  4. In src/guard/protect.rs: an edit-tool change to the user-level hooks file (compare absolute paths case-insensitively on Windows) that removes the phase group or its phase guard command is denied like the workspace hook files, with the same hint.
  5. Create .cargo/config.toml with [env] PHASE_ANTIGRAVITY_USER_HOOKS = { value = "target/test-user-hooks/hooks.json", relative = true } so no cargo-run test can ever write the real home file.
  6. Tests: tests/hookcheck_tests.rs (path resolution through an explicit path argument, installed/not installed/invalid JSON, named group next to an orca-status group), tests/hooks_tests.rs (install keeps an existing orca-status group untouched, is idempotent, uninstall removes only phase; every spawned phase process gets its own PHASE_ANTIGRAVITY_USER_HOOKS temp path), tests/gates_tests.rs (missing user-level hook blocks advance when [agents] uses antigravity, present passes). Any test that spawns phase hooks install or checks gates must set PHASE_ANTIGRAVITY_USER_HOOKS to a per-test temp file when it asserts on that file; never read or write the real home file in a test.
- accept: phase hooks install writes a phase group into the user-level file next to other groups, status and gates check it, the guard refuses edits that remove it, no test touches the real home file, and the tests pass.
- verify: cargo test --test hookcheck_tests --test hooks_tests --test gates_tests
- verified: 2026-12-15
- commit: 39a6e89
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-049-antigravity): done — Installed, checked, gated, and protected the user-level Antigravity phase hook group with isolated tests (DEC-022).

### T-050 · Level-4 Antigravity default effort is high (DEC-021)
- status: done
- owner: phase-T-050-claude
- priority: P1 · difficulty: 2 · type: bug · area: config
- milestone: T-044
- why: Live check T-047 (FND-005): Orca worker-start refuses gemini-4-neon xhigh, so every level-4 Antigravity dispatch fell back to Claude; DEC-021 sets the default to high, which launches.
- summary: Make phase init write a level-4 Antigravity worker setting that Orca accepts.
- final: one-line default plus its test table and two docs
- files: src/cmd/init.rs, tests/dispatch_tests.rs, README.md, src/assets/orchestrator.md, tests/init_tests.rs
- read: DOSSIER/decisions/DEC-021-level-4-antigravity-default-effort-becomes-high-wh.md
- steps:
  1. In src/cmd/init.rs, change the level-4 antigravity default effort written by phase init from xhigh to high (DEC-021).
  2. In tests/dispatch_tests.rs, update the default-pair table (level 4 antigravity gemini-4-neon) to high, and any other assertion on the level-4 antigravity default; leave Haiku xhigh and every test fixture that sets its own efforts alone.
  3. In README.md and src/assets/orchestrator.md, change the level-4 antigravity effort to high and add one short sentence: Orca 1.4.310 worker-start refuses gemini-4-neon at xhigh (DEC-021).
- accept: phase init writes gemini-4-neon high for level 4, docs say so, and the tests pass.
- verify: cargo test --test dispatch_tests --test init_tests
- verified: 2026-12-15
- commit: b031ed9
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-050-claude): done — phase init now writes high as the level-4 Antigravity default effort, with tests and docs updated (DEC-021).

### T-051 · [M10] phase runs its own repository
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: testing
- goal: The phase repository is driven by phase itself: every cycle is enforced by the installed guard, dispatch and gates, and the last open assumption is settled
- why: First real use of phase.exe on a live repository
- summary: Dogfood phase on its own code.
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): done — phase now runs its own repository: the first enforced cycle reached DONE clean, and ASM-002, the last open assumption, is confirmed.

### T-052 · Windows linked-worktree test settles git-common-dir across shells (ASM-002)
- status: done
- owner: phase-T-052-claude
- priority: P2 · difficulty: 1 · type: chore · area: testing
- milestone: T-051
- why: ASM-002 is the last open assumption: phase state in <git-common-dir>/phase/ must be the same folder from the main checkout and from linked worktrees, whichever shell runs git.
- summary: Prove that every checkout and every Windows shell finds the same shared phase state folder.
- files: tests/git_tests.rs
- read: DOSSIER/assumptions/ASM-002-git-rev-parse-git-common-dir-resolves-consistently.md, src/git.rs
- steps:
  1. Add an integration test to tests/git_tests.rs that creates a temp repository with one commit and a linked worktree (git worktree add <tmp>/wt -b wt).
  2. From inside the linked worktree, run git rev-parse --path-format=absolute --git-common-dir three ways: directly (Command::new("git")), through cmd.exe /D /S /C, and through pwsh -NoProfile -NonInteractive -Command when pwsh is on PATH (skip that variant with a printed note when it is not). Mark the test #[cfg(windows)].
  3. Canonicalize every result (std::fs::canonicalize) and assert all are equal to the canonicalized main repository .git folder, and equal to phase::git::Repo::discover(<worktree>)?.common_dir() canonicalized, and that Repo::discover from the main checkout gives the same common_dir.
- accept: The test passes on Windows and shows one common dir for the main checkout and the linked worktree across git, cmd.exe and PowerShell.
- verify: cargo test --test git_tests
- verified: 2026-12-15
- commit: e5b3b2c
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-052-claude): done — Added linked_worktree_common_dir_is_the_same_in_every_shell (#[cfg(windows)]) to tests/git_tests.rs: git, cmd.exe and pwsh (skipped if absent) must print the same canonical common dir as Repo::discover from the worktree and main checkout; clippy -D warnings passes, the test itself runs in TEST via phase run test

### T-053 · Level entries may omit effort; level-4 Antigravity default is gemini-4-neon-xhigh (DEC-023)
- status: done
- owner: phase-T-053-antigravity
- priority: P1 · difficulty: 3 · type: feature · area: config
- milestone: T-051
- why: Owner wants Neon XHigh at level 4. Orca accepts --model gemini-4-neon-xhigh only without --effort and runs it as gemini-4-neon at xhigh (DEC-023).
- summary: Let a worker setting carry its effort in the model name, and use that to give level 4 the Neon XHigh model again.
- final: optional effort ripples through config, dispatch launch, status and the default table
- files: src/config.rs, src/cmd/dispatch.rs, src/cmd/status.rs, src/cmd/init.rs, tests/config_tests.rs, tests/dispatch_tests.rs, tests/init_tests.rs, README.md, src/assets/orchestrator.md, tests/accepted_tests.rs, tests/gates_tests.rs, tests/hook_compat_tests.rs, tests/select_tests.rs
- read: DOSSIER/decisions/DEC-023-level-4-antigravity-default-is-gemini-4-neon-xhigh.md, DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md
- steps:
  1. In src/config.rs make AgentSpec.effort an Option<Effort>: an [[agents.levels.N]] entry may leave out effort (DEC-023). Validation still rejects an empty model. Keep every existing entry with effort working unchanged.
  2. In src/cmd/dispatch.rs: when the chosen spec has no effort, render the launch without the effort flag: remove the `--effort {effort}` pair (and a `--effort={effort}` form) from the template before substituting, so no empty --effort reaches Orca; custom templates without an effort placeholder still work. The dispatch record, journal and JSON keep effort as the string "default" for such a spec; the human report says "<model> (model default effort)". phase model shows the same.
  3. In src/cmd/status.rs show "default" for a record without an explicit effort.
  4. In src/cmd/init.rs change the level-4 antigravity default to model = "gemini-4-neon-xhigh" with no effort line, and a comment above it: agy models lists effort tiers as model IDs; Orca refuses --effort with gemini-4-neon-xhigh (DEC-023).
  5. Tests: tests/config_tests.rs (an entry without effort parses; effort None), tests/dispatch_tests.rs (default-pair table: level 4 antigravity gemini-4-neon-xhigh with no effort; the launch for it has no --effort; a spec with effort still passes --effort; the record effort is "default"), tests/init_tests.rs (the level-4 default).
  6. In README.md and src/assets/orchestrator.md: level 4 antigravity is gemini-4-neon-xhigh (no effort flag; Orca maps it to gemini-4-neon at xhigh), replacing the DEC-021 sentence with DEC-023.
- accept: phase init writes gemini-4-neon-xhigh with no effort for level 4, its dispatch launches without --effort, entries with effort behave as before, and the tests pass.
- verify: cargo test --test config_tests --test dispatch_tests --test init_tests
- verified: 2026-12-15
- commit: 46709fa
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): forced set (owner was phase-T-053-antigravity)
- note (2026-12-15, phase-T-053-antigravity): done — Implemented optional AgentSpec.effort, effort-flag stripping on launch, level-4 Antigravity default gemini-4-neon-xhigh (DEC-023), tests, and docs; cargo check and clippy clean.

### T-054 · Guard matches test and build patterns only where a command starts
- status: done
- owner: phase-T-054-claude
- priority: P1 · difficulty: 3 · type: bug · area: hooks
- milestone: T-051
- why: Dogfooding in CODE: the guard denied `todo add ... --verify "cargo test --test ..."` because blocked_in_code patterns match anywhere in the command line, even inside a quoted argument of another program. Agents cannot file tasks, write commit messages or grep for the test command during CODE.
- summary: Stop the guard from blocking commands that only mention the test or build command as text, while still blocking every real run of it.
- final: shell-aware splitter plus rule change and two test files
- files: src/guard/shell.rs, src/guard/mod.rs, src/guard/rules.rs, tests/guard_shell_tests.rs, tests/guard_rules_tests.rs
- read: DOSSIER/decisions/DEC-009-fast-pretooluse-phase-guard-per-phase-blocks-harne.md, DOSSIER/decisions/DEC-020-presets-allow-static-checks-during-code-and-block.md, src/config.rs, src/guard/protect.rs
- steps:
  1. Add src/guard/shell.rs with pub fn command_starts(command: &str) -> Option<Vec<String>>: the text of every place where a command starts, from that command word to the end of its segment. Split at unquoted ; & | && || line breaks ( and ). Skip leading NAME=value assignments and the wrappers sudo, time, env, nohup, command, call, start (with its /b, /wait style flags). Recurse into the script argument of shells: bash, sh, zsh, dash, cmd and cmd.exe (/c, /k, /s /c), pwsh, pwsh.exe, powershell, powershell.exe (-c, -Command, -EncodedCommand is left whole and judged strictly). Recurse into $(...) and backtick command substitutions when they are unquoted or inside double quotes (they run there), not inside single quotes. Return None when quotes or parentheses are unbalanced or the text cannot be split.
  2. Declare the module in src/guard/mod.rs.
  3. In src/guard/rules.rs, judge blocked_in_code and blocked_in_test (CODE, TEST, BUILD and LIVE_TEST rules) per command start: a pattern blocks when it matches a command-start text at its beginning (match start 0 after trimming), so `todo add --verify "cargo test"`, `git commit -m "run cargo test later"` and `echo cargo test` are allowed in CODE. When command_starts returns None, keep today's behaviour and match the whole command text (strict). Keep the reason text naming the original command and the pattern.
  4. Do not change src/guard/protect.rs: its owner-only and direct-launch rules match anywhere on purpose (DEC-015).
  5. Tests: tests/guard_shell_tests.rs for command_starts (segments, wrappers, assignments, nested bash -c / cmd /c / pwsh -Command, $(...) in double quotes, single quotes stay literal, unbalanced quotes give None) and tests/guard_rules_tests.rs: still blocked in CODE: cargo test, cd x && cargo test, FOO=1 cargo test, bash -c 'cargo test', cmd /c "cargo test", pwsh -Command "cargo test", echo "$(cargo test)", ls | cargo test, an unbalanced-quote command that contains cargo test; now allowed in CODE: todo add --verify "cargo test --test x", git commit -m "needs cargo test", echo 'cargo test', grep -n "cargo test" README.md; cargo check stays allowed.
- accept: Real test and build runs are still blocked in every form listed, mentions inside other programs' quoted arguments are allowed, unparseable commands fall back to strict matching, and the tests pass.
- verify: cargo test --test guard_shell_tests --test guard_rules_tests --test guard_cmd_tests
- verified: 2026-12-15
- commit: df80c77
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-054-claude): done — command_starts in src/guard/shell.rs; rules match patterns at command starts, whole text when unsplittable. clippy/fmt clean; tests written but not run (CODE). Follow-ups: src/cmd/guard.rs test_stamp_is_fresh still pre-filters with whole-text blocked_in_test_match, so a quoted or .exe-qualified release build ("cargo" build --release, C:\x\cargo.exe build --release) is blocked in BUILD even with a fresh stamp; xargs/npx/uv run/python -m are handled but other runners (poetry exec, pnpm exec, find -exec) are not.

### T-055 · [M11] End-of-cycle cleanup and build cache control
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: cli
- goal: After DONE, phase removes merged worktrees and branches and cleans build output, and warns before build caches fill the disk (DEC-024)
- why: Rust worktrees each keep their own target folder; cleanup was manual every cycle
- summary: Keep the repository and the disk tidy after every cycle.
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): done

### T-056 · clean_cmd with preset defaults and phase run clean (DEC-024)
- status: done
- owner: phase-T-056-claude
- priority: P1 · difficulty: 2 · type: feature · area: config
- milestone: T-055
- why: Build output (Rust target/debug was 2.2 GB in this repo) must be cleaned at the end of a cycle, never before LIVE_TEST.
- summary: Give every repository one configured clean command, with sensible defaults per stack, that phase runs only when cleaning is safe.
- final: config key, presets, run target and tests together
- files: src/config.rs, src/presets.rs, src/cli.rs, src/cmd/run.rs, tests/config_tests.rs, tests/run_tests.rs
- read: DOSSIER/decisions/DEC-024-phase-finish-cleans-up-after-done-merged-worktrees.md
- steps:
  1. In src/config.rs add the optional key clean_cmd (string). The effective clean command is clean_cmd when set and non-empty, else the default of the first preset in presets that has one, else none.
  2. In src/presets.rs add a default clean command per preset: rust = cargo clean --profile dev (keeps the release build), flutter = flutter clean, python and node = none.
  3. In src/cli.rs add RunTarget::Clean (phase run clean). In src/cmd/run.rs run the effective clean command through the existing runner only when the phase is DONE or OFF; in any other phase refuse with gate_refused, saying the LIVE_TEST binary must survive, and next phase status. No stamp is written; the journal records the run. With no effective clean command, report that nothing is configured (ok, exit 0) with next naming the clean_cmd key.
  4. Tests: tests/config_tests.rs (explicit clean_cmd wins; rust preset default; no preset gives none) and tests/run_tests.rs (refused in CODE, TEST, BUILD and LIVE_TEST; runs in DONE with a fake command; nothing configured).
- accept: phase run clean runs the configured or preset clean command only in DONE or OFF, and the tests pass.
- verify: cargo test --test config_tests --test run_tests
- verified: 2026-12-15
- commit: ab8d5d2
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-056-claude): done — clean_cmd key, preset defaults (rust: cargo clean --profile dev, flutter: flutter clean), phase run clean in DONE/OFF only; tests added, not run (CODE phase). Note: accepted.rs classify() does not yet list clean_cmd changes (file outside brief).

### T-057 · phase finish removes merged worktrees and branches, then cleans (DEC-024)
- status: done
- owner: phase-T-057-claude
- priority: P1 · difficulty: 3 · type: feature · area: cli
- milestone: T-055
- why: Every cycle leaves one worktree and branch per dispatched worker; with Rust each holds its own target folder. Cleanup was manual every cycle.
- summary: One command the orchestrator runs after DONE that safely removes merged worker checkouts and cleans build output.
- final: new command with git and Orca removal paths
- depends: T-056,T-060
- files: src/state.rs, src/cmd/dispatch.rs, src/cli.rs, src/cmd/finish.rs, src/cmd/mod.rs, tests/finish_tests.rs, src/assets/orchestrator.md, README.md, tests/state_tests.rs, tests/gates_tests.rs, tests/lifecycle_tests.rs, tests/next_help_tests.rs, tests/cli_parse_tests.rs
- read: DOSSIER/decisions/DEC-024-phase-finish-cleans-up-after-done-merged-worktrees.md, src/git.rs, src/cmd/run.rs
- steps:
  1. In src/state.rs add optional worktree_path and branch fields to the dispatch record (serde default, so old state still loads). In src/cmd/dispatch.rs fill them after a successful launch: read the worktree path and branch from the launcher's JSON receipt when it names them; otherwise, after the launch, find the linked worktree (git worktree list --porcelain) whose folder name equals the task's id_lower (the default template passes --name {id_lower}) and record its path and branch; leave both empty when nothing matches.
  2. Add phase finish [--dry-run] [--json] in src/cli.rs and src/cmd/finish.rs (wire it in src/cmd/mod.rs). Refuse unless the phase is DONE (gate_refused, next phase status).
  3. Candidates are ONLY linked worktrees recorded in a dispatch record of this repository (matched by path, case-insensitive on Windows) whose recorded branch is fully merged into target_branch (git merge-base --is-ancestor) and that have no uncommitted changes (git status --porcelain, gitignored files do not count). Never touch the main checkout. Every other linked worktree (made by hand or by a tool unrelated to phase) is listed as not started by phase and left alone; recorded but unmerged or dirty worktrees are listed as kept with the reason.
  4. Remove each candidate: when orca is on PATH and orca worktree show --worktree path:<path> --json succeeds, run orca worktree rm --worktree path:<path> --delete-branch --json; otherwise git worktree remove <path> then git branch -d <branch>. Never pass --force. One failure does not stop the others.
  5. Then run the effective clean command (the same logic as phase run clean in DONE) unless --dry-run; report its outcome.
  6. --dry-run lists removed/kept/not-phase entries and the clean command and changes nothing.
  7. Report: human list plus JSON data {removed, kept, not_phase, clean} and next [phase start]. Exit 0 when every candidate was removed, 1 when any removal failed.
  8. Tests in tests/finish_tests.rs with temp repos and no orca on PATH: a recorded merged worktree is removed with its branch; a merged worktree that is not in any dispatch record is left alone and listed; recorded unmerged and dirty ones are kept; refused outside DONE; --dry-run changes nothing; the clean command runs.
  9. Document phase finish in src/assets/orchestrator.md (run it after DONE) and README.md, stating that only worktrees started by phase dispatch are ever removed.
- accept: phase finish in DONE removes only merged, clean worktrees that phase dispatch started, with their branches and without force; every other worktree is left alone; the clean command runs; the tests pass.
- verify: cargo test --test finish_tests
- verified: 2026-12-15
- commit: 8f60146
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): forced set (owner was phase-T-057-claude)
- note (2026-12-15, phase-T-057-claude): done — phase finish [--dry-run] in DONE: removes only dispatch-recorded worktrees whose recorded branch is merged and clean (orca worktree rm or git worktree remove + branch -d, never forced), lists not-phase/kept ones, then runs the effective clean cmd; exit 1 on a failed removal or clean. DispatchRecord gains worktree_path/branch filled by dispatch. Tests in tests/finish_tests.rs plus approved literal/list fixes in 5 existing test files. fmt, check and clippy --all-targets pass; tests not run (CODE phase).

### T-058 · phase status warns when build caches exceed max_build_cache_gb (DEC-024)
- status: done
- owner: phase-T-058-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: cli
- milestone: T-055
- why: Rust build caches grow per worktree and between cleans until the disk fills; a warning catches it during the cycle.
- summary: Tell the agent and the owner when build output has grown too large, before the disk fills up.
- final: config, presets and a filesystem walk in status
- depends: T-056,T-060
- files: src/config.rs, src/presets.rs, src/cmd/status.rs, tests/cache_size_tests.rs
- read: DOSSIER/decisions/DEC-024-phase-finish-cleans-up-after-done-merged-worktrees.md
- steps:
  1. In src/config.rs add the optional key max_build_cache_gb (number, default 20; 0 turns the check off).
  2. In src/presets.rs add the build-cache folders per preset: rust = target, flutter = build and .dart_tool, python and node = none.
  3. In src/cmd/status.rs sum the sizes of those folders in the main checkout and every linked worktree (walk files, do not follow symlinks or junctions, skip unreadable entries). Show the total in the human report and in JSON data build_cache {bytes, limit_gb, over}. When over the limit, add a warning line and put phase finish (in DONE) or phase run clean (in OFF) first in next; never block anything.
  4. Tests in tests/cache_size_tests.rs: sizes summed across a repo and a linked worktree with fake files, warning above a small limit, 0 turns it off, no preset folders gives 0.
- accept: phase status reports the build cache size and warns above the limit without blocking, and the tests pass.
- verify: cargo test --test cache_size_tests
- verified: 2026-12-15
- commit: e330eb4
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-058-antigravity): done — Added max_build_cache_gb (default 20, 0 disables), preset build-cache folders, phase status build_cache reporting/warning with phase finish (DONE) or phase run clean (OFF) first in next, and tests/cache_size_tests.rs. cargo fmt, check --all-targets, and clippy --all-targets -- -D warnings pass; tests not run (CODE phase).

### T-059 · BUILD stamp check judges the build command per command start
- status: done
- owner: phase-T-059-claude
- priority: P3 · difficulty: 1 · type: bug · area: hooks
- milestone: T-055
- why: T-054 follow-up: test_stamp_is_fresh in src/cmd/guard.rs still pre-filters with the whole command text, so a quoted or .exe-qualified release build is blocked in BUILD even when the test stamp is fresh.
- summary: Make the BUILD-phase check use the same command-start matching as the rest of the guard.
- files: src/cmd/guard.rs, tests/guard_cmd_tests.rs
- read: src/guard/shell.rs, src/guard/rules.rs
- steps:
  1. In src/cmd/guard.rs, make the pre-filter in test_stamp_is_fresh (and any other whole-text match on the command there) use crate::guard::shell::command_starts with the same start-of-command rule as src/guard/rules.rs, falling back to whole-text matching when it returns None.
  2. Add tests in tests/guard_cmd_tests.rs: in BUILD with a fresh passing test stamp, "cargo" build --release and cargo.exe build --release are allowed; with no stamp they are blocked.
- accept: In BUILD, quoted or .exe-qualified build commands follow the stamp rule like plain ones, and the tests pass.
- verify: cargo test --test guard_cmd_tests
- verified: 2026-12-15
- commit: 0834b89
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-059-claude): done — test_stamp_is_fresh now matches blocked_in_test at the start of each command start (shell::command_starts, same rule as rules.rs), falling back to whole-text match when the command cannot be split. Added two BUILD tests for quoted and .exe-qualified release builds with and without a stamp. cargo fmt --check, cargo check --all-targets and clippy -D warnings pass; cargo test --test guard_cmd_tests not run (CODE phase) and is left for todo verify --wave / TEST.

### T-060 · Pluggable worker launcher: custom launch templates never need Orca (DEC-025)
- status: done
- owner: phase-T-060-antigravity
- priority: P1 · difficulty: 3 · type: feature · area: config
- milestone: T-055
- why: phase dispatch runs orca agent installed before every launch and refuses without Orca, even when the runner has a custom launch template; users without Orca cannot dispatch (DEC-025).
- summary: Let phase start workers through any launcher, with Orca as the default instead of a requirement.
- final: launcher selection touches config, dispatch and tests
- depends: T-056
- files: src/config.rs, src/cmd/dispatch.rs, tests/config_tests.rs, tests/dispatch_tests.rs, README.md, tests/accepted_tests.rs
- read: DOSSIER/decisions/DEC-025-pluggable-worker-launcher-orca-is-the-default-not.md, DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md
- steps:
  1. In src/config.rs add an optional installed_check string to [runners.<name>] next to launch.
  2. In src/cmd/dispatch.rs decide per runner whether it is installed: a runner using the default Orca template keeps today's orca agent installed check; a runner with a custom launch template runs its installed_check through the existing runner (exit 0 = installed) when set, and counts as installed when not set. Call orca agent installed only when at least one candidate uses the default template, and never refuse with Orca is not available when no candidate needs Orca. Fallback and failed-attempt recording stay as they are.
  3. Keep orca_dispatch_id optional: a custom launcher's output may hold no dispatch id.
  4. Tests: tests/config_tests.rs (installed_check parses) and tests/dispatch_tests.rs (custom template with no orca on PATH launches; installed_check exit 1 makes it fall back; default template without orca still refuses with the Orca hint).
  5. README.md: a short section on custom launchers with an example template for a non-Orca setup.
- accept: With a custom launch template, phase dispatch works without Orca on PATH, installed_check decides availability, the default Orca path is unchanged, and the tests pass.
- verify: cargo test --test config_tests --test dispatch_tests
- verified: 2026-12-15
- commit: f9e9889
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): forced set (owner was phase-T-060-antigravity)
- note (2026-12-15, phase-T-060-antigravity): done — Added installed_check to RunnerConfig, per-runner installed check in dispatch (skipping Orca when no candidate uses the default template), unit/integration tests, and README custom launchers section. cargo fmt, check --all-targets, and clippy --all-targets -- -D warnings pass; tests not run (CODE phase).

### T-061 · DONE gate checks only worktrees started by phase dispatch (DEC-026)
- status: done
- owner: phase-T-061-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: cli
- milestone: T-055
- why: The built-in unmerged-worktree gate refuses DONE for every linked worktree, so an owner's unrelated worktree blocks the cycle (DEC-026).
- summary: Only let the worktrees phase started hold up the end of a cycle.
- final: gate change plus state matching
- depends: T-057
- files: src/gates.rs, tests/gates_tests.rs, tests/e2e_lifecycle.rs
- read: DOSSIER/decisions/DEC-026-the-done-gate-only-checks-worktrees-started-by-pha.md, src/state.rs, src/git.rs
- steps:
  1. In src/gates.rs, the built-in unmerged check (when unmerged_cmd is not set) keeps only unmerged linked worktrees whose path matches the worktree_path of a dispatch record in state (case-insensitive on Windows); those block DONE as today. List every other unmerged linked worktree as a non-blocking note in the gate report (not a blocker).
  2. A dispatch record without worktree_path cannot be matched: leave it out (it cannot block) and do not guess.
  3. unmerged_cmd still replaces the built-in check unchanged.
  4. Tests in tests/gates_tests.rs: an unmerged recorded worktree blocks DONE; an unmerged worktree not in any record does not block and appears as a note; unmerged_cmd still overrides.
- accept: Only unmerged worktrees recorded by phase dispatch block DONE, others are reported as notes, and the tests pass.
- verify: cargo test --test gates_tests
- verified: 2026-12-15
- commit: bec5c66
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-061-antigravity): done — Built-in unmerged worktree gate now blocks only dispatch-recorded worktree paths (case-insensitive on Windows) and reports other unmerged worktrees as non-blocking notes in GateReport; unmerged_cmd still overrides. Added tests in tests/gates_tests.rs. fmt, check and clippy --all-targets pass; tests not run (CODE phase).

### T-062 · Config freeze classifies clean_cmd, installed_check and max_build_cache_gb
- status: done
- owner: phase-T-062-claude
- priority: P2 · difficulty: 1 · type: bug · area: config
- milestone: T-055
- why: T-056, T-058 and T-060 add phase.toml keys that classify() in src/accepted.rs does not know, so a mid-cycle change to them is not reported or gated (DEC-017).
- summary: Make the per-cycle config freeze treat the new cleanup and launcher settings like the other commands.
- depends: T-058,T-060
- files: src/accepted.rs, tests/accepted_tests.rs
- read: DOSSIER/decisions/DEC-017-rules-frozen-per-cycle-loosening-needs-the-owner-t.md, src/config.rs
- steps:
  1. In classify() in src/accepted.rs add: any change to clean_cmd is Loosening (it runs a command); any change to a runner's installed_check is Loosening; raising max_build_cache_gb or setting it to 0 is Loosening, lowering it is Stricter.
  2. Add tests in tests/accepted_tests.rs for each of the three keys.
- accept: A mid-cycle change to clean_cmd, installed_check or max_build_cache_gb is classified as described, and the tests pass.
- verify: cargo test --test accepted_tests
- verified: 2026-12-15
- commit: aecf7c9
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-062-claude): done — classify() now reports clean_cmd changes as Loosening, runners.<name>.installed_check changes as Loosening, and max_build_cache_gb as Loosening when the effective limit rises (0 = off counts as no limit) or Stricter when it drops. Added unit tests for each key in tests/accepted_tests.rs plus two accept_for_start gate tests. cargo fmt, cargo check --all-targets, and cargo clippy --all-targets -- -D warnings pass; cargo test --test accepted_tests not run (CODE phase), for todo verify --wave.

### T-063 · phase status reuses a recent build-cache size instead of walking every time
- status: done
- owner: phase-T-063-claude
- priority: P1 · difficulty: 2 · type: bug · area: cli
- milestone: T-055
- why: LIVE_TEST of M11: phase status took about 2.2 s in the phase repo because it walks 4.3 GB of target folders across the main checkout and 7 worktrees on every call; status also runs at every session start and agents call it often.
- summary: Keep phase status fast while still warning about large build caches.
- final: cache file plus refresh flag and tests
- files: src/cmd/status.rs, tests/cache_size_tests.rs
- read: DOSSIER/decisions/DEC-024-phase-finish-cleans-up-after-done-merged-worktrees.md, src/atomic.rs
- steps:
  1. In src/cmd/status.rs store the computed build-cache result with the time it was measured in <git-common-dir>/phase/build-cache.json (written through src/atomic.rs; it is a cache, not state, so it is outside the hash chain).
  2. phase status reuses the stored result when it is younger than 10 minutes and the set of checkout paths is unchanged; otherwise it walks again and rewrites the file. A missing or unreadable file means walk again. JSON data build_cache gains measured_at.
  3. Add phase status --refresh-cache (or reuse an existing flag style) to force a new walk; keep the warning behaviour unchanged.
  4. Tests in tests/cache_size_tests.rs: a second status within the window reuses the stored size (change a file size between calls and see the old number), --refresh-cache walks again, a new worktree path forces a walk.
- accept: Repeated phase status calls within 10 minutes do not walk the build folders, the warning still works, and the tests pass.
- verify: cargo test --test cache_size_tests
- verified: 2026-12-15
- commit: 636ec68
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-063-claude): done — status caches the build-cache size in <common-dir>/phase/build-cache.json (10 min, keyed on checkout paths + top-level folder mtimes); build_cache.measured_at added; run_in_with(refresh) + PHASE_REFRESH_CACHE env force a walk. CLI flag --refresh-cache not added: StatusArgs lives in src/cli.rs, outside the allowed files. Tests added, not run (CODE phase).

### T-064 · [M12] v0.2 release readiness
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: cli
- goal: The known dispatch gaps from the M11 live check are closed, so v0.2.0 can be tagged
- why: Two dispatch bugs were seen during the M11 LIVE_TEST and never filed
- summary: Close the last known dispatch gaps before tagging v0.2.0.
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): done

### T-065 · phase dispatch falls back past a missing Orca and respects todo dependencies
- status: done
- owner: phase-T-065-claude
- priority: P1 · difficulty: 3 · type: bug · area: cli
- milestone: T-064
- why: M11 LIVE_TEST: with Orca off PATH and a level mixing a default-template runner with a custom-launcher runner, phase dispatch refused with prereq_missing instead of trying the custom runner (DEC-025). Separately, the gate list and phase status suggest `phase dispatch <id>` for every open in-scope task, even one whose todo dependencies are still open, and phase dispatch then starts a worker that cannot claim it.
- summary: Dispatch keeps working without Orca when another launcher is configured, and never suggests or starts a task that still waits for another one.
- final: dispatch fallback plus dependency-aware gate hints and tests
- files: src/cmd/dispatch.rs, src/todo_cli.rs, src/gates.rs, tests/dispatch_tests.rs, tests/gates_tests.rs, tests/todo_cli_tests.rs, tests/defer_tests.rs, tests/lifecycle_tests.rs, tests/next_help_tests.rs
- read: DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo.md, DOSSIER/decisions/DEC-025-pluggable-worker-launcher-orca-is-the-default-not.md, src/error.rs
- steps:
  1. In src/cmd/dispatch.rs `dispatch`: when `orca agent installed` fails (Orca not on PATH, or a non-zero exit) and at least one candidate uses a custom launch template, do not return the error. Record the Orca error as the failed-attempt reason of every default-template candidate and go on to the custom-launcher candidates. When every candidate uses the default template, keep today's error unchanged (prereq_missing or command_failed).
  2. In src/todo_cli.rs read the `depends` list (array of task IDs, may be absent) from `todo list --json` and `todo show --json`. Add `waiting_on: Vec<String>` to TaskInfo: the dependencies that are not finished. From `todo list --json` (which lists only open, claimed and blocked entries) a dependency is unfinished when its ID appears in that same list, milestones included, before the work-task filter. From `todo show --json` use `dependencies[].satisfied == false` (ID in `dependencies[].id`).
  3. In src/gates.rs (open in-scope task blocker): when the open task has a non-empty `waiting_on`, say `in-scope task T-x (title) is still open; it waits for T-y[, T-z]` and use `todo show T-y` (first unfinished dependency) as the fix instead of `phase dispatch T-x`.
  4. In src/cmd/dispatch.rs `check_dispatchable`: refuse an open task with a non-empty `waiting_on` with a gate_refused error naming the unfinished dependencies, hint `dispatch it after its dependencies are done`, fix `todo show <first dependency>`.
  5. Update every TaskInfo literal in the listed test files for the new field. Add tests: mixed launchers without Orca dispatch to the custom runner and list the default runner as a failed attempt; all-default launchers without Orca keep the old error; the gate fix and dispatch refusal for a task waiting on an open dependency; and the todo_cli parsing of `depends` and `dependencies[].satisfied`.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
- accept: Without Orca, a level with a custom-launcher runner still dispatches; a task waiting on an open dependency is neither suggested for dispatch nor dispatched; clippy is clean.
- verify: cargo test --test dispatch_tests --test gates_tests --test todo_cli_tests
- verified: 2026-12-15
- commit: fa3eed7
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-065-claude): done — Orca-missing fallback to custom launchers; waiting_on parsed from todo depends/dependencies; gate fix and dispatch refusal for tasks waiting on open dependencies; tests added. fmt+clippy clean, tests not run (CODE). Follow-up: status.rs/next.rs still suggest phase dispatch for waiting tasks in next (outside file list).

### T-066 · phase dispatch records a custom launcher's worktree by its branch name too
- status: done
- owner: phase-T-066-claude
- priority: P1 · difficulty: 1 · type: bug · area: cli
- milestone: T-064
- why: M12 LIVE_TEST: a custom launcher `git worktree add ../wt-{id_lower} -b feat/{id_lower}` started the worker, but the DispatchRecord had no worktree_path or branch because the fallback only matches a worktree folder named exactly {id_lower}; phase finish would then never remove it, and the README does not say how a custom launcher's worktree is found.
- summary: phase finds the worktree a custom launcher created when its folder or its branch is named after the task, and the README says so.
- files: src/cmd/dispatch.rs, tests/dispatch_tests.rs, README.md
- steps:
  1. In src/cmd/dispatch.rs `locate_worktree` fallback (no receipt): match a linked worktree whose folder name equals {id_lower} (as now) OR whose branch's last `/` segment equals {id_lower} (case-insensitive, exact segment, so `feat/t-001` matches t-001 but `feat/t-0011` and `feat/xt-001` do not). Prefer the folder-name match when both exist.
  2. Add tests in tests/dispatch_tests.rs for the branch-segment match and for the near-miss names that must not match.
  3. In README.md under `### Custom launchers` add one bullet: phase records the worker's worktree from a JSON receipt the launcher prints (`worktreePath`/`branch`), otherwise from a linked worktree whose folder or branch last segment is `{id_lower}`; only recorded worktrees are removed by `phase finish`.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings.
- accept: A custom launcher that names only the branch after the task gets its worktree recorded; near-miss names are not matched; README documents it.
- verify: cargo test --test dispatch_tests
- verified: 2026-12-15
- commit: 8de8f9d
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-066-claude): done — Fallback now matches a linked worktree by folder name or branch last segment (folder wins); tests added for branch match, case, folder preference and near misses; README bullet added. cargo fmt and clippy -D warnings pass; tests not run (CODE phase).

### T-067 · LIVE_TEST -> DONE gate requires a linked dossier finding for every task filed during LIVE_TEST (DEC-027)
- status: done
- owner: phase-T-067-claude
- priority: P1 · difficulty: 3 · type: feature · area: cli
- milestone: T-064
- why: DEC-027: the owner wants every bug found in LIVE_TEST recorded in both todo and the dossier, enforced by phase rather than left to the agent.
- summary: phase refuses to reach DONE while a bug filed during LIVE_TEST has no dossier finding linked to it.
- final: dossier client, DEC-027 DONE gate, wiring and tests
- files: src/dossier_cli.rs, src/lib.rs, src/gates.rs, src/cmd/lifecycle.rs, src/cmd/status.rs, tests/gates_tests.rs, tests/lifecycle_tests.rs, tests/dossier_cli_tests.rs, tests/e2e_lifecycle.rs
- read: DOSSIER/decisions/DEC-027-every-live-test-bug-is-filed-in-todo-and-recorded.md, src/todo_cli.rs, src/prereq.rs, src/error.rs
- steps:
  1. Add src/dossier_cli.rs (export it in src/lib.rs): a `DossierCli` like `TodoCli` (runs the `dossier` program directly, no shell, cwd = repo root) with `findings_for_task(id) -> Result<Vec<String>, PhaseError>` returning the IDs of dossier findings linked to that todo task, from `dossier list --kind finding --task <id> --json` (envelope `{ok, data: [ {id, kind, status, ...} ]}`). Findings of any status count, drafts included: check `dossier list --help` and pass whatever flag makes drafts appear if they are hidden by default. A missing `dossier` program or a non-zero exit is a PhaseError (fail closed in the gate).
  2. In src/gates.rs add a `DossierInspector` trait (one method, `findings_for_task`) implemented by DossierCli, and add a `dossier: &D` parameter (D: DossierInspector + ?Sized) to validate_advance, check_advance and check_advance_report, passed down to check_live_test_to_done. No default implementation that silently passes.
  3. In check_live_test_to_done, after the existing checks: when state.live_start_max_task_id is Some(baseline), for every task from todo.open_tasks() whose numeric ID (T-NNN) is greater than baseline, call dossier.findings_for_task; when it is empty push a blocker `task T-NNN (title) was filed during LIVE_TEST but has no dossier finding (DEC-027)` with fix `dossier found "<what was seen>" --task T-NNN --topic <topic> --evidence "<how it was seen>"`. Do not query the dossier when no task was filed during LIVE_TEST.
  4. Wire DossierCli::default().with_cwd(repo root) into the callers in src/cmd/lifecycle.rs and src/cmd/status.rs.
  5. Update the test fakes and every call in tests/gates_tests.rs and tests/lifecycle_tests.rs (a helper that passes a fake dossier is fine). Add tests: a task filed during LIVE_TEST without a finding blocks DONE with the exact fix; with a linked finding it passes; tasks at or below the baseline are not checked; a failing dossier query fails closed. Add tests/dossier_cli_tests.rs for the JSON parsing (empty list, entries, error envelope).
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
- accept: phase advance from LIVE_TEST to DONE is refused while a task filed during LIVE_TEST lacks a linked dossier finding, and allowed once `dossier found ... --task` links one; clippy clean.
- verify: cargo test --test gates_tests --test lifecycle_tests --test dossier_cli_tests
- verified: 2026-12-15
- commit: feb5da7
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, claude-opus-5.5): forced set (owner was phase-T-067-claude)
- note (2026-12-15, phase-T-067-claude): done — Gate blocks LIVE_TEST-filed tasks without a linked dossier finding (dossier list --all, fails closed); DossierCli + DossierInspector; lifecycle/status wired; tests added incl. dossier_cli_tests and e2e fake dossier list/found. fmt+clippy clean; tests not run (CODE).

### T-068 · Playbooks, skill, README and LIVE_TEST next steps say to record every bug in todo and as a linked dossier finding (DEC-027)
- status: done
- owner: phase-T-068-antigravity
- priority: P1 · difficulty: 2 · type: docs · area: cli
- milestone: T-064
- why: DEC-027: agents must know that every bug found in LIVE_TEST needs `todo add` and then `dossier found --task <id>`; the playbooks never mention dossier found today.
- summary: Every agent-facing text tells agents to record each LIVE_TEST bug in todo and in the dossier.
- final: playbooks, skill, README and LIVE_TEST hints name dossier found
- files: src/assets/orchestrator.md, src/assets/worker.md, src/assets/SKILL.md, src/next.rs, tests/next_help_tests.rs, README.md
- read: DOSSIER/decisions/DEC-027-every-live-test-bug-is-filed-in-todo-and-recorded.md
- steps:
  1. src/assets/orchestrator.md (LIVE_TEST step), src/assets/worker.md (the 'File every failure' line) and src/assets/SKILL.md (LIVE_TEST row): after `todo add`, record the same bug with `dossier found "<what was seen>" --task <new task id> --topic <topic> --evidence "<how it was seen>" --agent <name>`; say the DONE gate refuses until every task filed during LIVE_TEST has a linked finding (DEC-027). Keep the existing plain style.
  2. src/next.rs LIVE_TEST: where it pushes `todo add`, push `dossier found --task <id>` right after it (both when no live stamp exists and after a failed live-check). Update the doc comment.
  3. tests/next_help_tests.rs: update the expected LIVE_TEST next lists and assert both playbooks mention `dossier found`.
  4. README.md: in the LIVE_TEST part of the cycle description and the gates list, add the DEC-027 rule in one or two sentences.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings.
- accept: phase help orchestrator, phase help worker, the skill and README all name `dossier found --task`; LIVE_TEST next steps list it after `todo add`.
- verify: cargo test --test next_help_tests
- verified: 2026-12-15
- commit: 3dfe03c
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-15, phase-T-068-antigravity): done — Updated playbooks, SKILL.md, README.md, LIVE_TEST next steps, and next_help_tests for DEC-027; cargo fmt and clippy pass.

### T-069 · [M13] Task checks run in TEST, not CODE
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: Workers close CODE tasks without running tests, the guard enforces it, every deferred verify check runs once in TEST, and the guard reads PowerShell commands with PowerShell quoting (GitHub issue #1, DEC-028)
- why: GitHub issue #1: about 10 of 30 workers in one cycle got stuck because todo done ran their tests during CODE.
- summary: During CODE, closing a task used to run its test check. After this milestone the checks wait for TEST, and the guard stops both the mistake and a false alarm on PowerShell commands.
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — Task checks now wait for TEST: the guard enforces it, phase run test runs them, and PowerShell commands are read with PowerShell quoting

### T-070 · Guard refuses todo done without a deferred check, and todo verify, in CODE (DEC-029)
- status: done
- owner: phase-T-070-claude
- priority: P1 · difficulty: 3 · type: bug · area: guard
- milestone: T-069
- why: GitHub issue #1: todo done runs the task's tests, and the guard let it through in CODE because it only matched test-runner patterns.
- summary: In CODE the guard stops a command that would close a task and run its tests at once, and tells the agent the command that closes it with the check left for TEST.
- final: one guard rule with its tests; splitting would leave a rule without tests
- files: src/guard/rules.rs, src/guard/shell.rs, tests/guard_rules_tests.rs, tests/guard_cmd_tests.rs
- read: DOSSIER/decisions/DEC-029-in-code-a-task-is-closed-with-its-verify-check-def.md, src/guard/parse.rs, src/presets.rs, tests/guard_shell_tests.rs
- steps:
  1. In src/guard/rules.rs, before the blocked_in_code patterns in code_rule, check the command with a new function that finds a todo check run. Use shell::command_starts(command); when it returns None, judge the whole command text as one start. Split each start into words (split_whitespace, strip surrounding quotes from each word).
  2. The first word must be the program todo: its file name without directory and without a .exe/.cmd suffix, compared without case. Reuse shell::program_name (make it pub(crate)). The subcommand is the first later word that does not start with `-`; skip the value word after `--file`, `--agent` and `--session` (a `--file=x` form has no separate value).
  3. Subcommand `verify` blocks with reason "CODE blocks test runs: `<command>` runs a task's verify command (DEC-029)" and hint "the deferred task checks run in TEST: `phase run test` runs `todo verify --wave`".
  4. Subcommand `done` blocks when no word equals `--defer-verify` or `--no-verify`, with reason "CODE defers task checks to TEST: `<command>` would run the task's verify command (DEC-029)" and hint "finish with `todo done <id> --commit HEAD --defer-verify --agent <agent> --note \"<result>\"` (todo 1.3.0: `--no-verify --force` instead of `--defer-verify`); `phase run test` runs the check in TEST".
  5. Update the module doc comment at the top of rules.rs to describe the new CODE rule.
  6. In tests/guard_rules_tests.rs add tests. Blocked in CODE: `todo done T-1 --commit HEAD --agent a`, `todo.exe done T-1`, `cd x && todo done T-1`, `TODO_AGENT=a todo done T-1`, `todo --agent a done T-1`, `todo verify T-1`, `todo verify --wave --agent a`, `bash -c 'todo done T-1'`. Allowed in CODE: `todo done T-1 --commit HEAD --defer-verify --agent a`, `todo done T-1 --no-verify --force --agent a`, `todo add --title "x" --verify "cargo test"`, `todo stuck T-1 --note "todo done failed"`, `git commit -m "todo done later"`, `todo show T-1`. All of them allowed in TEST and DONE. One test checks that the reason names DEC-029 and the hint names `--defer-verify` and `--no-verify --force`.
  7. In tests/guard_cmd_tests.rs add one end-to-end test, following the existing ones, that `phase guard` denies `todo done T-1` in CODE and allows `todo done T-1 --defer-verify` there.
  8. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  9. Commit with a message starting with the task ID, then finish with `todo done <id> --commit HEAD --no-verify --force --agent <your agent> --note "<result>"` (DEC-029: the check runs in TEST). Never run `cargo test` or `todo verify` in CODE.
- accept: In CODE phase guard denies todo verify and a todo done with neither --defer-verify nor --no-verify, with a hint naming the right command; the deferred forms and other todo commands stay allowed; other phases are unchanged; clippy is clean.
- verify: cargo test --test guard_rules_tests --test guard_cmd_tests
- verified: 2026-12-16
- commit: 96a1902
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-16, phase-T-070-claude): forced done without verify
- note (2026-12-16, phase-T-070-claude): done — Guard blocks todo verify and todo done without --defer-verify/--no-verify in CODE; tests added in guard_rules_tests and guard_cmd_tests; fmt and clippy clean, tests run in TEST

### T-071 · Guard splits PowerShell commands with PowerShell quoting, so quoted test commands stop blocking (DEC-029)
- status: done
- owner: phase-T-071-claude
- priority: P1 · difficulty: 3 · type: bug · area: guard
- milestone: T-069
- why: GitHub issue #1, point 4: todo add --verify lines naming a test runner were refused in CODE; from PowerShell, backticks in quoted text were read as POSIX command substitutions.
- summary: The guard read every command with Linux shell rules, so text in backticks inside a PowerShell command looked like a test run and was refused. It now reads PowerShell commands the way PowerShell does.
- final: one dialect switch in the command splitter with its tests
- depends: T-070
- files: src/guard/shell.rs, src/guard/rules.rs, tests/guard_shell_tests.rs, tests/guard_rules_tests.rs
- read: DOSSIER/decisions/DEC-029-in-code-a-task-is-closed-with-its-verify-check-def.md, src/guard/parse.rs, src/presets.rs
- steps:
  1. In src/guard/shell.rs add `pub enum Dialect { Posix, PowerShell }` and `pub fn command_starts_in(command: &str, dialect: Dialect) -> Option<Vec<String>>`; keep `command_starts(command)` as the Posix form. Carry the dialect through the Parser and into nested scripts: the script of `bash -c`/`sh -c` and `cmd /c` is split as Posix, the script of `pwsh -Command`/`powershell` as PowerShell.
  2. PowerShell rules: a backtick escapes the next character, outside quotes and inside double quotes, and never starts a substitution; a backtick before a line break continues the line. Single-quoted text is literal and `''` inside it is one quote. In double-quoted text `""` and a backtick-quote are a quote, and `$(...)` is split like a substitution. Unquoted `$(...)` is split too. Here-strings `@'` ... `'@` (literal, ends at a line that starts with `'@`) and `@"` ... `"@` (only `$(...)` inside is split) are never command starts. `#` at a word start begins a line comment and `<#` ... `#>` is a block comment. There are no `<<` here-documents. `&` at a word start followed by a space is the call operator: the next word is the program, so `& "C:\tools\cargo.exe" test` gives `cargo test`. Separators stay as today: `;`, `|`, `&&`, `||`, line breaks, `(`, `)`, `{`, `}`.
  3. In src/guard/rules.rs choose the dialect from the ShellCommand tool name: lowercased without `_` and `-`, `powershell` or `pwsh` means PowerShell; every other tool (Bash, run_command, ...) means Posix. Use it in first_match and in the todo done/verify check that T-070 added.
  4. In tests/guard_shell_tests.rs add a test for each PowerShell rule above, and one showing a Posix backtick pair is still split as a substitution.
  5. In tests/guard_rules_tests.rs, with the python preset and the PowerShell tool: allowed in CODE: `todo add --title "x" --verify "uv run pytest tests/test_x.py -q"`; a `todo add` whose --summary holds a backtick pair around `uv run pytest`; a summary holding one backtick-n escape; a literal here-string holding `uv run pytest` piped into `todo add --from -`. Blocked in CODE: `uv run pytest`, `cd x; uv run pytest -q`, `& uv run pytest`, `pwsh -Command "uv run pytest"`. With the Bash tool the backtick-pair command stays blocked (a real substitution there).
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit with a message starting with the task ID, then finish with `todo done <id> --commit HEAD --no-verify --force --agent <your agent> --note "<result>"` (DEC-029: the check runs in TEST). Never run `cargo test` or `todo verify` in CODE.
- accept: With the PowerShell tool, quoted and here-string text that names a test runner no longer blocks in CODE, while real test runs from PowerShell still do; Bash behaviour is unchanged; clippy is clean.
- verify: cargo test --test guard_shell_tests --test guard_rules_tests
- verified: 2026-12-16
- commit: c6918c2
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-16, phase-T-071-claude): forced done without verify
- note (2026-12-16, phase-T-071-claude): done — shell::Dialect and command_starts_in split PowerShell quoting (backtick escape, '' and doubled quotes, here-strings, block comments, call operator); rules pick the dialect from the shell tool name in first_match and the todo check; tests added in guard_shell_tests and guard_rules_tests; fmt and clippy clean, tests run in TEST

### T-072 · phase run test runs the deferred task checks with todo verify --wave (DEC-029)
- status: done
- owner: phase-T-072-antigravity
- priority: P1 · difficulty: 3 · type: feature · area: cli
- milestone: T-069
- why: GitHub issue #1: when CODE defers each task's own check, something must still run it; TEST is the phase where tests run.
- summary: Task checks skipped in CODE now run once in TEST: the test step runs every deferred check after the main tests and stays open while one fails.
- final: todo wave client, run test wiring and tests belong together
- files: src/todo_cli.rs, src/cmd/run.rs, tests/run_tests.rs, tests/todo_cli_tests.rs, tests/e2e_lifecycle.rs
- read: DOSSIER/decisions/DEC-029-in-code-a-task-is-closed-with-its-verify-check-def.md, src/runner.rs, src/error.rs, src/gates.rs
- steps:
  1. In src/todo_cli.rs add `TodoCli::verify_wave(&self, agent: &str)` that runs `todo verify --wave --json --agent <agent>` and returns a result type. The todo contract (schema todo.verify.v1): success is `{"ok":true,"data":{"checked":N,"passed":[ids],"failed":[{"task","exit_code","last_line","timed_out","log"}],"given_back":[ids]}}`, exit 0 when nothing failed and exit 1 (still ok:true) when a check failed. Errors are `{"ok":false,"error":{"code","message"}}`: `ALREADY_CLAIMED` when a task is claimed, `VERIFY_NOT_RUN` (exit 5) when `verify = false` in todo.toml. Map them to: Ran { checked, passed, failed, given_back }; Off for VERIFY_NOT_RUN; a gate_refused PhaseError for ALREADY_CLAIMED (message names the claimed tasks, hint "finish or release the claimed tasks, then run `phase run test` again", fix `todo list`); a command_failed PhaseError for anything else (fail closed).
  2. In src/cmd/run.rs run_test: after test_cmd passes and before the stamp is written, run the deferred checks through a small trait (one method that runs the wave) so tests can fake it; production uses TodoCli::default().with_cwd(repo.root()) with the agent name `phase`. Say on the echo stream that the deferred task checks are running (`todo verify --wave`). Do not run the wave when test_cmd failed.
  3. When any check failed: write no stamp and return command_failed "deferred task checks failed: <id> (<last line>), ...; TEST remains open", hint "todo gave the failed tasks back as stuck: fix each one, reopen it with `todo unblock <id>`, finish it again, then run `phase run test`", with fixes `todo show <id>` for each failed task and `phase run test`.
  4. On success stamp as today and add `deferred_checks` to the JSON data ({"checked","passed"} or "off") and one line to the human report ("N deferred task checks passed" or "deferred task checks are off in todo.toml").
  5. In tests/run_tests.rs, with a fake wave: a pass stamps; a failure writes no stamp and the error names the task and the fixes; ALREADY_CLAIMED is refused without a stamp; Off stamps and the data says off; a failing test_cmd never calls the wave. In tests/todo_cli_tests.rs test the JSON mapping of each envelope with a fake todo program, the way the existing tests do. In tests/e2e_lifecycle.rs make the fake todo answer `verify --wave --json` with an empty passing wave so the full cycle still passes.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit with a message starting with the task ID, then finish with `todo done <id> --commit HEAD --no-verify --force --agent <your agent> --note "<result>"` (DEC-029: the check runs in TEST). Never run `cargo test` or `todo verify` in CODE.
- accept: phase run test stamps HEAD only when test_cmd passes and todo verify --wave reports no failed check; a failed check keeps TEST open and names the task and the fix; clippy is clean.
- verify: cargo test --test run_tests --test todo_cli_tests --test e2e_lifecycle
- verified: 2026-12-16
- commit: 9dd4130
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-16, phase-T-072-antigravity): forced done without verify
- note (2026-12-16, phase-T-072-antigravity): done — Added TodoCli::verify_wave, integrated deferred wave verification into phase run test via WaveVerifier, and added unit/integration/e2e test coverage; cargo fmt and clippy clean.

### T-073 · Worker brief, gate fix and playbooks close CODE tasks with the check deferred (DEC-029)
- status: done
- owner: phase-T-073-antigravity
- priority: P1 · difficulty: 2 · type: bug · area: docs
- milestone: T-069
- why: GitHub issue #1: the brief said never run tests in CODE and then told workers to finish with a command that runs them.
- summary: The instructions phase gives workers now tell them to close a task without running its tests in CODE, and to report a failing check instead of debugging it.
- final: brief, gate fix and docs must say the same thing; one small change
- depends: T-072
- files: src/todo_cli.rs, src/cmd/dispatch.rs, src/gates.rs, src/assets/worker.md, src/assets/orchestrator.md, src/assets/SKILL.md, README.md, CHANGELOG.md, tests/dispatch_tests.rs, tests/gates_tests.rs, tests/next_help_tests.rs, tests/skill_tests.rs
- read: DOSSIER/decisions/DEC-029-in-code-a-task-is-closed-with-its-verify-check-def.md
- steps:
  1. In src/todo_cli.rs add `TodoCli::supports_defer_verify(&self) -> bool`: run `todo done --help` and return true when its output contains `--defer-verify`; false on any error.
  2. In src/cmd/dispatch.rs, where the work order is built, ask once whether todo supports --defer-verify. Replace the finish rule in WORKER_RULES with a placeholder filled with `todo done {id} --commit HEAD --defer-verify --agent {agent} --note "<result>"` when supported, else `todo done {id} --commit HEAD --no-verify --force --agent {agent} --note "<result>"`. Add the rule: "Your task's verify check runs in TEST (`phase run test` runs `todo verify --wave`): in CODE never run `todo done` without that flag and never run `todo verify`. If a check fails during CODE, report it with `todo stuck` and do not debug it."
  3. In src/gates.rs (around the `("claimed", _)` fix) the fix for a claimed in-scope task becomes `todo done <id> --commit HEAD --no-verify --force --agent <agent>`, which works with every todo version.
  4. src/assets/worker.md: the finish line gets both forms (--defer-verify, or --no-verify --force on todo 1.3.0) and the todo stuck rule. src/assets/orchestrator.md: in CODE close tasks by hand only with the deferred form; in TEST `phase run test` also runs `todo verify --wave`, and a task it gives back as stuck is fixed, unblocked with `todo unblock <id>`, finished again, then `phase run test` runs again. src/assets/SKILL.md: the same if it names the finish line. README.md: the parts that describe finishing a task and `phase run test`. CHANGELOG.md: an Unreleased section listing the guard rule, the PowerShell splitting, the deferred checks in TEST and the brief change, with "Fixes #1".
  5. Update the tests that assert the changed texts: tests/dispatch_tests.rs (the work order has the --defer-verify form when todo supports it and the --no-verify --force form when not, using the fakes the tests already have), tests/gates_tests.rs, tests/next_help_tests.rs and tests/skill_tests.rs where they check playbook or fix text.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit with a message starting with the task ID, then finish with `todo done <id> --commit HEAD --no-verify --force --agent <your agent> --note "<result>"` (DEC-029: the check runs in TEST). Never run `cargo test` or `todo verify` in CODE.
- accept: A dispatched work order finishes with the --defer-verify form when todo supports it and with --no-verify --force otherwise, and says to report failing checks with todo stuck; the gate fix, playbooks, README and CHANGELOG match; clippy is clean.
- verify: cargo test --test dispatch_tests --test gates_tests --test next_help_tests --test skill_tests
- verified: 2026-12-16
- commit: 2767a57
- by: Reynan Henry Tandoyo
- note (2026-12-15, claude-opus-5.5): added
- note (2026-12-16, phase-T-073-antigravity): forced done without verify
- note (2026-12-16, phase-T-073-antigravity): done — Added TodoCli::supports_defer_verify, updated dispatch work order, gate fix, playbooks, docs, changelog, and tests; cargo fmt and clippy clean.

### T-074 · [M14] Follow-ups from the M13 live test
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: The bugs found by hand while live-testing M13 are fixed: the LIVE_TEST guard leaves files outside the repository alone, and the deferred-check report reads correctly.
- why: DEC-027: every bug found in LIVE_TEST is filed and fixed in the next cycle.
- summary: Two small problems seen while checking the M13 work for real, fixed before the next release.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — Both LIVE_TEST follow-ups of M13 are fixed and live-checked

### T-075 · LIVE_TEST guard leaves edits to files outside the repository and its worktrees alone
- status: done
- owner: phase-T-075-claude
- priority: P1 · difficulty: 3 · type: bug · area: guard
- milestone: T-074
- why: Found by hand in the M13 LIVE_TEST: a Write to a scratch script under AppData was refused as a source edit, so agents cannot keep notes or helper scripts outside the repository while live-testing.
- summary: During the live test, the guard refused to let an agent write a scratch file in a folder that has nothing to do with the project. It now only protects files of the project itself.
- final: one guard change across the rule helper and the guard command, with its tests
- files: src/cmd/guard.rs, src/guard/rules.rs, tests/guard_cmd_tests.rs, tests/guard_rules_tests.rs
- read: src/git.rs, src/guard/parse.rs, DOSSIER/decisions/DEC-019-five-state-cycle-with-head-stamps-that-stay-fresh.md
- steps:
  1. In src/guard/rules.rs add `pub fn is_inside(path: &str, root: &Path) -> bool`: true when the absolute `path` lies under `root`, using the same comparison as is_live_edit_allowed (repo_relative: `/` and `\` separators on Windows, names compared without case there, no `..` segment). A relative or empty path is never "inside" here.
  2. In src/cmd/guard.rs, before rules::evaluate, when the phase is LIVE_TEST and the action is a FileEdit whose path is absolute: collect the checkout roots of the repository from repo.worktrees() (the main checkout and every linked worktree; on an error use only repo.root()). When the path is inside none of them, allow the edit: it is not a file of this repository. Relative and empty paths are judged exactly as today, and so is every path inside a checkout.
  3. Update the LIVE_TEST lines of the module doc comment in src/guard/rules.rs to say that files outside the repository and its worktrees are never blocked.
  4. In tests/guard_rules_tests.rs test is_inside: a path under the root, a path outside it, a path with `..`, a relative path, and (on Windows) a path that differs only in case and separators.
  5. In tests/guard_cmd_tests.rs add end-to-end tests in LIVE_TEST following the existing ones: a Write to a file in a temporary folder outside the repository is allowed; a Write to `src/x.rs` of the repository is denied; a Write to `src/x.rs` inside a linked worktree made with `git worktree add` is denied; `TODO.md` stays allowed.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit with a message starting with the task ID, then finish with `todo done <id> --commit HEAD --defer-verify --agent <your agent> --note "<result>"`, or `--no-verify --force` instead of `--defer-verify` on todo 1.3.0 (DEC-029). Never run `cargo test` or `todo verify` in CODE.
- accept: In LIVE_TEST an edit to a file outside the repository and all its worktrees is allowed, while edits to source files in the main checkout or any linked worktree are still denied; clippy is clean.
- verify: cargo test --test guard_cmd_tests --test guard_rules_tests
- verified: 2026-12-16
- commit: 352e247
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-075-claude): forced done without verify
- note (2026-12-16, phase-T-075-claude): done — LIVE_TEST guard allows absolute edit paths outside every checkout (rules::is_inside + worktree roots in cmd/guard.rs); relative/empty/in-checkout paths unchanged; tests added in guard_rules_tests and guard_cmd_tests; fmt+clippy clean, tests run in TEST

### T-076 · phase run test says '1 deferred task check passed' in the singular
- status: done
- owner: phase-T-076-claude
- priority: P3 · difficulty: 1 · type: bug · area: cli
- milestone: T-074
- why: Found by hand in the M13 LIVE_TEST: the report line is read by people and should be correct English.
- summary: The test report said '1 deferred task checks passed'; it now uses the singular for one check.
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/cmd/run.rs
- steps:
  1. In src/cmd/run.rs, in run_test where the human line for passed deferred checks is built, write "1 deferred task check passed" when exactly one check ran and "N deferred task checks passed" otherwise (also "0 deferred task checks passed").
  2. In tests/run_tests.rs add a test with a fake wave of one passed check that asserts the human report holds "1 deferred task check passed", and keep the existing many-checks assertion.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit with a message starting with the task ID, then finish with `todo done <id> --commit HEAD --defer-verify --agent <your agent> --note "<result>"`, or `--no-verify --force` instead of `--defer-verify` on todo 1.3.0 (DEC-029). Never run `cargo test` or `todo verify` in CODE.
- accept: phase run test prints '1 deferred task check passed' for one check and 'N deferred task checks passed' otherwise; clippy is clean.
- verify: cargo test --test run_tests
- verified: 2026-12-16
- commit: 10900f7
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-076-claude): forced done without verify
- note (2026-12-16, phase-T-076-claude): done — Singular 'check' for one deferred check in run_test report; plural otherwise; added test run_test_uses_singular_noun_for_one_deferred_check. cargo fmt and clippy clean; cargo test deferred to TEST via todo verify --wave.

### T-077 · [M15] GitHub issues #2 and #3, and todo 1.5.0
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: Custom gate commands explain their refusals and no longer slow down phase status; the TEST to DONE findings of issue #3 are fixed; phase points at the todo 1.5.0 commands for tasks given back by a failed check.
- why: GitHub issues #2 and #3; todo 1.5.0 added done --defer-verify and verify --retry-given-back. Decisions: DEC-030 to DEC-036, approved by reyna on 2026-12-16.
- summary: Fixes the problems reported in GitHub issues #2 and #3 from a real cycle on a large repository, and brings phase in line with todo 1.5.0.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — M15 delivered in cycle cycle-20261216T132049Z; live-tested 2026-12-16

### T-078 · Custom gate command refusals name the exit code, the stdout rule and the last lines
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: gates
- milestone: T-077
- goal: Custom gate command refusals explain themselves: exit code, stdout rule, last lines, the command as the fix (DEC-031).
- why: GitHub issue #2: an unmerged_cmd that passed (exit 0) blocked CODE to TEST because it printed info lines; the refusal hid the exit code and the 'audit ok' verdict, and pointed at git merge. Decision: DEC-031.
- summary: When a custom check command blocked phase advance, the message only showed its first 5 lines and suggested git merge. It now says whether the command failed or only printed output, and shows the end of the output.
- accept: A custom gate command that exits 0 with stdout is refused with a message naming the stdout rule; a failing one names its exit code; the summary shows the last output lines; the fix is the command itself; clippy is clean.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): split into T-087, T-088
- note (2026-12-16, claude-opus-5.5): done — all tasks landed in cycle cycle-20261216T132049Z
- note (2026-12-16, claude-opus-5.5): reopened — closed again after the cycle: phase's CODE->TEST gate counts a done in-scope milestone as an undispatched task
- note (2026-12-16, claude-opus-5.5): done — M15 delivered in cycle cycle-20261216T132049Z; live-tested 2026-12-16

### T-087 · Gate command output summary keeps the first 2 and the last 3 lines
- status: done
- owner: phase-T-087-claude
- priority: P1 · difficulty: 1 · type: bug · area: gates
- milestone: T-078
- why: GitHub issue #2: a passing unmerged_cmd blocked CODE to TEST; the refusal showed only the first 5 lines, no exit code, and suggested git merge. Decision: DEC-031.
- summary: When a check command blocks, phase now shows the start and the end of its output, so the verdict line at the end is never cut off.
- files: src/gates.rs
- read: src/runner.rs, DOSSIER/decisions/DEC-031-custom-gate-commands-pass-on-exit-0-with-empty-std.md
- steps:
  1. In src/gates.rs replace `fn first_lines_summary(text: &str) -> String` with `fn summarize_output(text: &str) -> String`: collect the trimmed, non-empty lines; with 5 lines or fewer, join them all with "; "; with more, join the first 2 lines, then the text "... (K more)" where K is the number of lines left out (count minus 5), then the last 3 lines, all separated by "; ".
  2. Change the two calls in check_custom_command from first_lines_summary to summarize_output. Nothing else changes in this task.
  3. At the end of src/gates.rs add `#[cfg(test)] mod tests { use super::*; ... }` with three tests: three lines "a", "b", "c" give "a; b; c"; twenty lines "l1" to "l20" give "l1; l2; ... (15 more); l18; l19; l20"; blank and whitespace-only lines are skipped and do not count.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: summarize_output keeps up to 5 lines whole and otherwise the first 2 and last 3 with the count left out; check_custom_command uses it; clippy is clean.
- verify: cargo test --lib gates::tests
- verified: 2026-12-16
- commit: 91bb7e43600e2c4860c9b10abf2e2b0297395c30
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-087-claude): done — summarize_output keeps the first 2 and last 3 non-empty lines with a (K more) marker; three unit tests added in src/gates.rs; cargo fmt and clippy -D warnings clean; cargo test --lib gates::tests deferred to TEST

### T-088 · Custom gate command refusals name the exit code and the stdout rule, and give the command as the fix
- status: done
- owner: phase-T-088-claude
- priority: P1 · difficulty: 1 · type: bug · area: gates
- milestone: T-078
- why: GitHub issue #2: a passing unmerged_cmd blocked CODE to TEST; the refusal showed only the first 5 lines, no exit code, and suggested git merge. Decision: DEC-031.
- summary: A blocked check now says whether the command failed or only printed output, names its exit code, and suggests running the command itself instead of git merge. phase also says which check it is running.
- depends: T-087
- files: src/gates.rs, tests/gates_tests.rs
- read: src/runner.rs, DOSSIER/decisions/DEC-031-custom-gate-commands-pass-on-exit-0-with-empty-std.md, src/cmd/run.rs
- steps:
  1. In src/gates.rs, check_custom_command: before run_shell, write the line "Running <name> (`<command>`)..." to standard error with `writeln!(std::io::stderr().lock(), ...)`, ignoring a write error with `let _ =`, like echo_line in src/cmd/run.rs.
  2. When the command exits 0 but its trimmed stdout is not empty, the blocker reason is: "<name> (`<command>`) exited 0 but printed N line(s) on stdout; a passing check prints nothing on stdout (write summaries to stderr): <summary>", where N is the number of non-empty stdout lines and <summary> is summarize_output(stdout).
  3. When the command exits with a non-zero code, the reason is: "<name> (`<command>`) failed with exit code <code>: <summary>", with <summary> from stdout, or from stderr when stdout is empty; when both are empty, end the reason after the exit code.
  4. Remove the `fix` parameter of check_custom_command: the fix of every blocker it pushes (including the "failed to run" case) is the command text itself. Update the two callers in check_code_to_test (unmerged_cmd passed `git merge <branch> # into <target>`, open_tasks_cmd passed `todo list`).
  5. In tests/gates_tests.rs, next to code_to_test_honors_custom_unmerged_cmd_and_open_tasks_cmd, add tests built the same way: unmerged_cmd "echo hello" gives a reason containing "exited 0 but printed 1 line(s) on stdout" and a fix equal to "echo hello"; open_tasks_cmd "exit 3" gives "failed with exit code 3"; an unmerged_cmd that prints 20 lines and exits 1 gives a reason containing "line20". Pick that command with cfg!(windows) as other tests in the file do: on Windows "(for /L %i in (1,1,20) do @echo line%i) & exit 1", elsewhere "for i in $(seq 1 20); do echo line$i; done; exit 1".
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A custom gate command that exits 0 with stdout is refused naming the stdout rule; a failing one names its exit code; the fix is the command itself; phase prints which command it runs on stderr; clippy is clean.
- verify: cargo test --test gates_tests
- verified: 2026-12-16
- commit: 205398cdc9bb4248693e5c57e1868c5a18a8dcbe
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-088-claude): done — gates.rs: custom gate refusals name the exit code (non-zero) or the stdout rule (exit 0 with stdout), keep the first 2 and last 3 lines, give the command as the fix, and announce each run on stderr; three tests added in tests/gates_tests.rs; cargo fmt and clippy -D warnings clean; cargo test --test gates_tests deferred to TEST

### T-079 · phase status skips custom gate commands unless --gates is given
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: gates
- milestone: T-077
- goal: phase status stays fast: custom gate commands run only at phase advance or with phase status --gates (DEC-032).
- why: GitHub issue #2: an unmerged_cmd taking 4-5 minutes ran on every phase status, so every SessionStart hook stalled. Decision: DEC-032.
- summary: phase status runs at every session start; it no longer runs slow custom check commands there. They still run at phase advance, and phase status --gates runs them on request.
- depends: 
- accept: phase status does not run unmerged_cmd or open_tasks_cmd and says so; phase status --gates and phase advance run them; clippy is clean.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): split into T-089, T-090
- note (2026-12-16, claude-opus-5.5): done — all tasks landed in cycle cycle-20261216T132049Z
- note (2026-12-16, claude-opus-5.5): reopened — closed again after the cycle: phase's CODE->TEST gate counts a done in-scope milestone as an undispatched task
- note (2026-12-16, claude-opus-5.5): done — M15 delivered in cycle cycle-20261216T132049Z; live-tested 2026-12-16

### T-089 · Gates can skip the custom gate commands and leave a note instead
- status: done
- owner: phase-T-089-claude
- priority: P1 · difficulty: 1 · type: feature · area: gates
- milestone: T-079
- why: GitHub issue #2: an unmerged_cmd taking 4-5 minutes ran on every phase status, so every SessionStart hook stalled. Decision: DEC-032.
- summary: The gate check gets a mode that does not run the configured check commands and says so instead; phase advance keeps running them.
- depends: T-088
- files: src/gates.rs, tests/gates_tests.rs
- read: src/cmd/status.rs, DOSSIER/decisions/DEC-032-phase-status-does-not-run-custom-gate-commands-unl.md
- steps:
  1. In src/gates.rs add `pub enum CustomCommands { Run, Skip }` (derive Debug, Clone, Copy, PartialEq, Eq) with a doc comment: Skip is for phase status, which must stay fast (DEC-032).
  2. Add `pub fn check_advance_report_with(state, config, git, todo, dossier, custom: CustomCommands) -> Result<GateReport, PhaseError>` with the same generic bounds as check_advance_report. Move the body of check_advance_report into it; check_advance_report now calls it with CustomCommands::Run. Pass `custom` on to check_code_to_test as a new parameter.
  3. In check_code_to_test, where unmerged_cmd and open_tasks_cmd are run with check_custom_command: when custom is Skip and the command is configured, do not run it and push to report.notes "unmerged_cmd: not run (it runs at `phase advance`; `phase status --gates` runs it now)" (and the same text with open_tasks_cmd). The built-in check that the custom command replaces is not run in that case either. With Run nothing changes.
  4. In tests/gates_tests.rs add a test next to code_to_test_honors_custom_unmerged_cmd_and_open_tasks_cmd, built the same way, with unmerged_cmd set to a command that creates a file `marker.txt` in the repository root (pick it with cfg!(windows): "type nul > marker.txt", elsewhere "touch marker.txt"): check_advance_report_with(..., CustomCommands::Skip) creates no marker, has no unmerged_cmd blocker and has a note starting with "unmerged_cmd: not run"; check_advance (Run) creates the marker.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: check_advance_report_with with Skip does not run unmerged_cmd or open_tasks_cmd and leaves a note per command; Run and check_advance behave as before; clippy is clean.
- verify: cargo test --test gates_tests
- verified: 2026-12-16
- commit: fa05c21fa3de225f81056d40e24ea62390276796
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-089-claude): done — gates.rs: CustomCommands (Run, Skip) and check_advance_report_with; Skip notes unmerged_cmd and open_tasks_cmd instead of running them and skips the built-in check they replace; check_advance_report and all other gates run them. tests/gates_tests.rs: code_to_test_skip_leaves_unmerged_cmd_unrun_and_run_executes_it covers Skip (no marker, no blocker, one note) and Run (marker created). cargo fmt and clippy -D warnings clean; cargo test --test gates_tests deferred to TEST.

### T-090 · phase status skips custom gate commands unless --gates is given, and shows why
- status: done
- owner: phase-T-090-claude
- priority: P1 · difficulty: 1 · type: feature · area: status
- milestone: T-079
- why: GitHub issue #2: an unmerged_cmd taking 4-5 minutes ran on every phase status, so every SessionStart hook stalled. Decision: DEC-032.
- summary: phase status runs at every session start; it no longer runs slow custom check commands there and says so. phase status --gates runs them on request.
- depends: T-089
- files: src/cli.rs, src/cmd/status.rs, tests/lifecycle_tests.rs
- read: src/gates.rs, src/cmd/lifecycle.rs, DOSSIER/decisions/DEC-032-phase-status-does-not-run-custom-gate-commands-unl.md
- steps:
  1. In src/cli.rs add to StatusArgs: `#[arg(long)] pub gates: bool` with the doc comment "Also run the custom gate commands (unmerged_cmd, open_tasks_cmd); without it phase status lists them as not run (DEC-032)."
  2. In src/cmd/status.rs add `pub notes: Vec<String>` to GateStatus (empty when the gates were not checked) with a doc comment.
  3. Add `pub fn run_in_with_options<T, D>(repo: &Repo, todo: &T, dossier: &D, refresh_cache: bool, custom: gates::CustomCommands) -> Result<Report, PhaseError>` with the bounds of run_in_with_dossier; move the body of run_in_with_dossier into it, and make run_in_with_dossier call it with CustomCommands::Skip. In `run`, pass CustomCommands::Run when args.gates is set, else Skip. Pass `custom` through gather to gate_status; collect_with_dossier uses Skip.
  4. In gate_status call gates::check_advance_report_with(state, config, repo, todo, dossier, custom) instead of gates::check_advance; fill blockers from report.blockers and notes from report.notes; can_advance stays blockers.is_empty().
  5. In render_human, in the Gates part (the function that prints "Gates (... -> ...)" and the blockers), print every note on its own line as "  note: <note>", also when there are no blockers.
  6. In tests/lifecycle_tests.rs add a test using the same setup as the existing status tests, with unmerged_cmd added to phase.toml before the cycle starts, set to a command that creates `marker.txt` in the repository root (cfg!(windows): "type nul > marker.txt", elsewhere "touch marker.txt"): status::run_in_with_dossier in CODE creates no marker and its JSON data.gates.notes has an entry starting with "unmerged_cmd: not run"; status::run_in_with_options with CustomCommands::Run creates the marker.
  7. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  8. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase status does not run unmerged_cmd or open_tasks_cmd and prints a note for each; phase status --gates runs them; phase advance is unchanged; clippy is clean.
- verify: cargo test --test lifecycle_tests --test cache_size_tests
- verified: 2026-12-16
- commit: 09ce77aa8b58c1519652d4fd916a3df8fae20d40
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-090-claude): done — phase status skips unmerged_cmd and open_tasks_cmd unless phase status --gates is given (DEC-032); without it the gate notes say not run. Clippy -D warnings clean; cargo test --test lifecycle_tests deferred to TEST.

### T-080 · phase run test retries given-back tasks and runs the deferred checks before the test command
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone · area: run
- milestone: T-077
- goal: phase run test retries given-back tasks, runs the deferred checks, then the test command (DEC-030).
- why: GitHub issue #3 point 1: a 33-minute test command passed, then 25 broken deferred checks failed, and fixing them meant rerunning the whole 33-minute suite. Decision: DEC-030.
- summary: The deferred task checks are usually quick; phase run test now runs them first, so a broken check no longer costs a full run of a slow test command. It also retries tasks a failed check gave back, so fixing a check is just: fix it, run phase run test again.
- accept: phase run test retries given-back tasks (todo 1.5+), then runs the wave, then test_cmd; a failure in either refuses without running test_cmd, with one todo show fix for all failed tasks; clippy is clean.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): split into T-091, T-092, T-093
- note (2026-12-16, claude-opus-5.5): done — all tasks landed in cycle cycle-20261216T132049Z
- note (2026-12-16, claude-opus-5.5): reopened — closed again after the cycle: phase's CODE->TEST gate counts a done in-scope milestone as an undispatched task
- note (2026-12-16, claude-opus-5.5): done — M15 delivered in cycle cycle-20261216T132049Z; live-tested 2026-12-16

### T-091 · todo_cli runs todo verify --retry-given-back and detects whether todo has it
- status: done
- owner: phase-T-091-claude
- priority: P1 · difficulty: 1 · type: feature · area: todo
- milestone: T-080
- why: GitHub issue #3 point 1: a 33-minute test command passed, then 25 broken deferred checks failed, and getting the stamp meant rerunning the whole suite. todo 1.5.0 added verify --retry-given-back. Decision: DEC-030.
- summary: phase can ask todo to retry the tasks a failed check gave back, and can tell whether the installed todo knows that command.
- files: src/todo_cli.rs, tests/todo_cli_tests.rs
- read: src/cmd/run.rs, DOSSIER/decisions/DEC-030-in-code-a-task-is-closed-with-its-verify-check-def.md
- steps:
  1. In src/todo_cli.rs, move the parsing of TodoCli::verify_wave (envelope, VERIFY_NOT_RUN -> Off, ALREADY_CLAIMED -> already_claimed_error, other errors) into a private fn `parse_verify(output: &Output, what: &str) -> Result<VerifyWaveOutcome, PhaseError>`, where `what` names the command in error messages ("todo verify --wave"). verify_wave calls it.
  2. Add `pub fn retry_given_back(&self, agent: &str) -> Result<VerifyWaveOutcome, PhaseError>` that runs `todo verify --retry-given-back --json --agent <agent>` and parses it with parse_verify(.., "todo verify --retry-given-back"). todo 1.5.0 prints the same JSON shape as the wave: checked, passed (the tasks made done again), failed, given_back.
  3. Add `pub fn supports_retry_given_back(&self) -> bool`: true when `todo verify --help` succeeds and its output lists `--retry-given-back`, false on any error, written like supports_defer_verify.
  4. Add the module-level free function `pub fn retry_given_back(agent: &str)` next to `pub fn verify_wave`, using TodoCli::default().
  5. In tests/todo_cli_tests.rs, following the existing verify_wave tests, test retry_given_back with an ok envelope (one passed, one failed) and with a VERIFY_NOT_RUN error (gives Off), and test supports_retry_given_back true and false.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: TodoCli::retry_given_back parses todo 1.5 output like verify_wave, supports_retry_given_back detects the flag, and verify_wave behaves as before; clippy is clean.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: e1c7513ca0072ef6b01c63729e7b1a73b19fd5e7
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-091-claude): done — todo_cli: retry_given_back runs todo verify --retry-given-back; supports_retry_given_back detects the flag; parse_verify shared with verify_wave; tests added

### T-092 · phase run test runs the deferred task checks before the test command
- status: done
- owner: phase-T-092-claude
- priority: P1 · difficulty: 1 · type: feature · area: run
- milestone: T-080
- why: GitHub issue #3 point 1: a 33-minute test command passed, then 25 broken deferred checks failed, and getting the stamp meant rerunning the whole suite. todo 1.5.0 added verify --retry-given-back. Decision: DEC-030.
- summary: The deferred task checks are usually quick; phase run test now runs them first, so a broken check no longer costs a full run of a slow test command.
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/todo_cli.rs, DOSSIER/decisions/DEC-030-in-code-a-task-is-closed-with-its-verify-check-def.md
- steps:
  1. In src/cmd/run.rs, run_test: move the deferred-check block (the echo_line "Running deferred task checks...", verifier.verify_wave("phase"), the failure error and the computing of deferred_checks and deferred_human) before `runner::run_shell(cmd, ...)`. test_cmd runs only when the wave passed or is Off; a failed wave returns its error without running test_cmd.
  2. On a failed wave, the fixes are one `todo show <id1> <id2> ...` naming every failed task (todo 1.4+ takes several IDs), then `phase run test`. The hint is: "fix each failed check or its code (a wrong verify line: todo set <id> --verify \"<command>\"), finish the task again with `todo verify --retry-given-back`, then run `phase run test`".
  3. The human report of a passing run prints the deferred-check line first, then "Tests passed (exit 0) in N ms. Stamped HEAD <sha>.". The JSON data stays the same.
  4. Update the module doc comment and the WaveVerifier doc comment: the checks run before test_cmd (DEC-030).
  5. In tests/run_tests.rs update the wave tests: use a test_cmd that creates `marker.txt` (cfg!(windows): "type nul > marker.txt", elsewhere "touch marker.txt"); a failing FakeWave refuses without creating the marker and its fixes are exactly ["todo show T-002 T-003", "phase run test"] for two failed tasks; a passing FakeWave creates the marker and records the stamp; Off still runs test_cmd.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A failing wave refuses phase run test without running test_cmd, with one todo show fix for all failed tasks; a passing or off wave is followed by test_cmd and the stamp; clippy is clean.
- verify: cargo test --test run_tests
- verified: 2026-12-16
- commit: 8fd320ff05a1774983452b28bf8079d7a12c01ce
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-092-claude): done — phase run test runs the deferred task checks (todo verify --wave) before test_cmd; a failed wave refuses without running test_cmd (DEC-030). Tests in tests/run_tests.rs updated; cargo test deferred to TEST via todo verify --wave.

### T-093 · phase run test retries the tasks a failed check gave back before the deferred checks
- status: done
- owner: phase-T-093-claude
- priority: P1 · difficulty: 1 · type: feature · area: run
- milestone: T-080
- why: GitHub issue #3 point 1: a 33-minute test command passed, then 25 broken deferred checks failed, and getting the stamp meant rerunning the whole suite. todo 1.5.0 added verify --retry-given-back. Decision: DEC-030.
- summary: Fixing a broken check is now just: fix it, run phase run test again. phase retries the tasks a failed check gave back itself.
- depends: T-091, T-092
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/todo_cli.rs, DOSSIER/decisions/DEC-030-in-code-a-task-is-closed-with-its-verify-check-def.md
- steps:
  1. In src/cmd/run.rs add to the WaveVerifier trait: `fn retry_given_back(&self, agent: &str) -> Result<Option<VerifyWaveOutcome>, PhaseError> { Ok(None) }`, documented as None when the installed todo has no --retry-given-back. Implement it for TodoCli: when self.supports_retry_given_back() return Some(TodoCli::retry_given_back(self, agent)?), else None.
  2. In run_test, before the deferred-check block, echo "Retrying tasks given back by a failed check (`todo verify --retry-given-back`)..." and call verifier.retry_given_back("phase"). Some(Ran { passed, failed, .. }) with failed not empty: refuse exactly like a failed wave, with the message "given-back tasks still fail: <summary>; TEST remains open" (format_verify_failure per task), without running the wave or test_cmd. The passed IDs are the retried tasks. None and Some(Off) retry nothing.
  3. Add "retried": [ids] to the deferred_checks JSON object of a passing run (an empty list when nothing was retried; leave the "off" value as is), and print "Retried N given-back task(s): <ids>" before the deferred-check line when N > 0.
  4. Change the hint of a failed wave to: "fix each failed check or its code (a wrong verify line: todo set <id> --verify \"<command>\"), then run `phase run test` again; it retries the tasks a failed check gave back".
  5. In tests/run_tests.rs give FakeWave an optional retry outcome (default None). Tests: a retry with one passed task reports it in data.deferred_checks.retried and the human text; a retry with a failed task refuses without calling verify_wave and without running test_cmd (marker file as in the other tests); None behaves as before.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase run test retries given-back tasks when todo supports it, refuses when one still fails, reports retried tasks, then runs the wave and test_cmd; clippy is clean.
- verify: cargo test --test run_tests
- verified: 2026-12-16
- commit: 33a6cc9a6ceee52b5c33e4b9d6225d7c74beebc9
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-093-claude): done — phase run test retries the tasks a failed check gave back (todo verify --retry-given-back) before the deferred checks; a failed retry refuses without running test_cmd; the retried IDs are in deferred_checks.retried (DEC-030)

### T-081 · phase start and phase status report pending deferred checks, older ones by ID
- status: done
- owner: claude-opus-5.5
- priority: P2 · type: milestone · area: status
- milestone: T-077
- goal: Pending deferred checks are visible at phase start and in phase status (DEC-030).
- why: GitHub issue #3 point 2: 25 tasks finished a week earlier outside phase with --no-verify --force sat in the wave unseen until they blocked the TEST stamp. Decision: DEC-030.
- summary: Before TEST, phase now says how many finished tasks still wait for their deferred check, and which of them were finished before this cycle.
- depends: 
- accept: phase status and phase start show the number of pending deferred checks and the IDs of those finished before the cycle; nothing is shown when there are none or todo cannot answer; clippy is clean.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): split into T-094, T-095, T-096
- note (2026-12-16, claude-opus-5.5): done — all tasks landed in cycle cycle-20261216T132049Z
- note (2026-12-16, claude-opus-5.5): reopened — closed again after the cycle: phase's CODE->TEST gate counts a done in-scope milestone as an undispatched task
- note (2026-12-16, claude-opus-5.5): done — M15 delivered in cycle cycle-20261216T132049Z; live-tested 2026-12-16

### T-094 · todo_cli lists the done tasks whose deferred check has not run yet
- status: done
- owner: phase-T-094-claude
- priority: P2 · difficulty: 1 · type: feature · area: todo
- milestone: T-081
- why: GitHub issue #3 point 2: 25 tasks finished a week earlier outside phase with --no-verify --force sat in the wave unseen until they blocked the TEST stamp. Decision: DEC-030.
- summary: phase can ask todo which finished tasks still wait for their deferred check, in one call.
- depends: T-091, T-089
- files: src/todo_cli.rs, src/gates.rs, tests/todo_cli_tests.rs
- read: src/gates.rs, DOSSIER/decisions/DEC-030-in-code-a-task-is-closed-with-its-verify-check-def.md
- steps:
  1. In src/todo_cli.rs add `pub fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError>`: run `todo list --status done --json --fields verify,verified` and return, sorted, the IDs of the rows whose `values.verify` is a non-empty string other than "false" and whose `values.verified` is null or missing. Deserialize the rows with a new private struct (id plus `#[serde(default)] values: BTreeMap<String, Option<String>>`), not RawTask. An error envelope or a todo without --fields (non-zero exit) returns an error.
  2. In src/gates.rs add to the TodoInspector trait `fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> { Ok(Vec::new()) }` with a doc comment, and implement it for TodoCli by calling TodoCli::pending_deferred_checks.
  3. In tests/todo_cli_tests.rs, following the existing tests that feed todo JSON, test: rows with a verify and no verified are returned; rows with verified, with no verify, or with verify "false" are not.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: TodoCli::pending_deferred_checks returns the done tasks with a verify and no verified line; TodoInspector has it with an empty default; clippy is clean.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: 6c6761b683e1d61fa28b2b3a28987b624bb84fd1
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-094-claude): done — todo_cli: pending_deferred_checks lists the done tasks whose verify check has not run (verify set, not false; verified null or missing); TodoInspector gets a default method implemented for TodoCli; tests added in tests/todo_cli_tests.rs. cargo fmt and clippy -D warnings clean; cargo test deferred to TEST.

### T-095 · phase status shows pending deferred checks and those from before the cycle
- status: done
- owner: phase-T-095-claude
- priority: P2 · difficulty: 1 · type: feature · area: status
- milestone: T-081
- why: GitHub issue #3 point 2: 25 tasks finished a week earlier outside phase with --no-verify --force sat in the wave unseen until they blocked the TEST stamp. Decision: DEC-030.
- summary: phase status now says how many finished tasks still wait for their deferred check, and which of them were finished before this cycle.
- depends: T-094, T-090
- files: src/cmd/status.rs, tests/lifecycle_tests.rs
- read: src/state.rs, DOSSIER/decisions/DEC-030-in-code-a-task-is-closed-with-its-verify-check-def.md
- steps:
  1. In src/cmd/status.rs add `pub struct DeferredChecksStatus { pub pending: Vec<String>, pub before_cycle: Vec<String> }` (Serialize, documented) and `pub deferred_checks: Option<DeferredChecksStatus>` to StatusData.
  2. In gather, when the phase is not Off, call todo.pending_deferred_checks(): on Ok with a non-empty list set deferred_checks; before_cycle holds the pending IDs that are neither in state.open_at_start nor the task_id of any state.dispatches record (compare ignoring case). On Err or an empty list leave it None.
  3. In render_human, when deferred_checks is Some, print "Deferred checks pending: N (phase run test runs them)" and, when before_cycle is not empty, "  from tasks finished before this cycle: <ids>".
  4. In tests/lifecycle_tests.rs give FakeTodo a `pending` list returned by pending_deferred_checks. Test: in CODE with T-001 open at start and pending ["T-001", "T-009"], the JSON data.deferred_checks has pending both and before_cycle ["T-009"], and the human text has both lines; with an empty list there is no line and the field is null.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase status reports pending deferred checks and the ones from before the cycle, and nothing when there are none or todo cannot answer; clippy is clean.
- verify: cargo test --test lifecycle_tests
- verified: 2026-12-16
- commit: dce1766fe411c97b12b27fa7b4fcfa0706dac2e1
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-095-claude): done — phase status shows the pending deferred checks (DEC-030): data.deferred_checks lists pending and before_cycle IDs, and the human report prints the count and the before-cycle line. Lifecycle tests added for pending and empty lists; cargo fmt and clippy -D warnings clean; cargo test --test lifecycle_tests deferred to TEST.

### T-096 · phase start names the deferred checks still pending from earlier tasks
- status: done
- owner: phase-T-096-claude
- priority: P2 · difficulty: 1 · type: feature · area: lifecycle
- milestone: T-081
- why: GitHub issue #3 point 2: 25 tasks finished a week earlier outside phase with --no-verify --force sat in the wave unseen until they blocked the TEST stamp. Decision: DEC-030.
- summary: At the start of a cycle, phase now names the finished tasks whose deferred check has not run, so a broken one is fixed early instead of at the end of TEST.
- depends: T-094, T-095
- files: src/cmd/lifecycle.rs, tests/lifecycle_tests.rs
- read: src/cmd/status.rs, DOSSIER/decisions/DEC-030-in-code-a-task-is-closed-with-its-verify-check-def.md
- steps:
  1. In src/cmd/lifecycle.rs add `pub deferred_checks_pending: Vec<String>` to StartData with a doc comment.
  2. In start, after the open_at_start loop, set it from `todo.pending_deferred_checks().unwrap_or_default()`; every such task was finished before this cycle.
  3. In render_start, when the list is not empty, add the line "Deferred checks pending from tasks finished before this cycle (N): <ids>; phase run test runs them in TEST, so check their verify lines now (todo show <id>)".
  4. In tests/lifecycle_tests.rs test phase start with FakeTodo pending ["T-004"]: the report human text has the line and data.deferred_checks_pending is ["T-004"]; with none, no line.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase start lists the pending deferred checks from earlier tasks in text and JSON; clippy is clean.
- verify: cargo test --test lifecycle_tests
- verified: 2026-12-16
- commit: 25dbd590a79c21a673fa52e10d19eef283298f1f
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-096-claude): done — phase start names the pending deferred checks from earlier tasks: data.deferred_checks_pending and a human line; two lifecycle tests added; cargo fmt and clippy -D warnings clean; cargo test deferred to TEST

### T-082 · Run commands that change tracked files are reported; line-ending-only changes do not stale a stamp
- status: done
- owner: claude-opus-5.5
- priority: P2 · type: milestone · area: run
- milestone: T-077
- goal: Stamps are not staled by line endings, and run commands that change files say so (DEC-033).
- why: GitHub issue #3 point 3: flutter test/build rewrote a generated file with other line endings after every run, so each stamp was stale at the next phase status. Decision: DEC-033.
- summary: When a test or build rewrites a tracked file, phase now says so right away instead of reporting success and a stale stamp later. A file that only got different line endings no longer makes a stamp stale.
- depends: 
- accept: phase run test/build/live-check names tracked files the command changed and suggests git restore; a line-ending-only change keeps a stamp fresh while a content change stales it; clippy is clean.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): split into T-097, T-098
- note (2026-12-16, claude-opus-5.5): done — all tasks landed in cycle cycle-20261216T132049Z
- note (2026-12-16, claude-opus-5.5): reopened — closed again after the cycle: phase's CODE->TEST gate counts a done in-scope milestone as an undispatched task
- note (2026-12-16, claude-opus-5.5): done — M15 delivered in cycle cycle-20261216T132049Z; live-tested 2026-12-16

### T-097 · A path that differs from the stamp only in line endings does not make it stale
- status: done
- owner: phase-T-097-claude
- priority: P2 · difficulty: 1 · type: feature · area: git
- milestone: T-082
- why: GitHub issue #3 point 3: flutter test and build rewrote a tracked generated file with other line endings after every run, so each stamp was stale at the next phase status. Decision: DEC-033.
- summary: A file that only got different line endings no longer makes a test, build or live stamp stale.
- files: src/git.rs, tests/git_tests.rs
- read: DOSSIER/decisions/DEC-019-five-state-cycle-with-head-stamps-that-stay-fresh.md, DOSSIER/decisions/DEC-033-a-line-ending-only-change-keeps-a-stamp-fresh-run.md
- steps:
  1. In src/git.rs, Repo::stale_paths: after building the set of candidate paths, and only when it holds 50 paths or fewer, drop each path p for which both hold: `git cat-file -e <stamp_sha>:<p>` exits 0 (the file existed at the stamp), and `git diff --quiet --ignore-cr-at-eol <stamp_sha> -- <p>` exits 0 (the working file differs from the stamp only in line endings). Any git error keeps the path (fail closed). Use or add a private helper in git.rs that runs git in self.root and returns whether it exited 0.
  2. Update the doc comments of stale_paths and is_fresh: a line-ending-only difference is not a change (DEC-033).
  3. In tests/git_tests.rs, with the existing temporary-repository helpers and `git config core.autocrlf false` in the test repository: commit "a.txt" as "a\nb\n" and take HEAD as the stamp; rewrite it as "a\r\nb\r\n": stale_paths is empty; commit that rewrite: still empty; change the content: "a.txt" is listed; a new untracked file is listed; a deleted tracked file is listed.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: stale_paths leaves out paths whose only difference from the stamp is line endings and keeps real changes, new and deleted files; clippy is clean.
- verify: cargo test --test git_tests
- verified: 2026-12-16
- commit: 2aa06ee61441190850a815da6015acfb6728d140
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-097-claude): done — stale_paths ignores line-ending-only differences from the stamp (DEC-033); git_tests gained 6 tests; cargo fmt and clippy -D warnings clean; cargo test deferred to TEST

### T-098 · phase run reports the files the test, build or live-check command changed
- status: done
- owner: phase-T-098-claude
- priority: P2 · difficulty: 1 · type: feature · area: run
- milestone: T-082
- why: GitHub issue #3 point 3: flutter test and build rewrote a tracked generated file with other line endings after every run, so each stamp was stale at the next phase status. Decision: DEC-033.
- summary: When a test or build changes files in the repository, phase now says so right away and suggests restoring them, instead of reporting success and a stale stamp later.
- depends: T-097, T-093
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/git.rs, DOSSIER/decisions/DEC-033-a-line-ending-only-change-keeps-a-stamp-fresh-run.md
- steps:
  1. In src/cmd/run.rs add `fn changed_by_command(before: &[String], after: &[String], clean_ignore: &[String]) -> Vec<String>`: the paths in `after` that are not in `before` and not clean-ignored (crate::git::is_clean_ignored), sorted.
  2. In run_test, run_build and run_live_check: read `let before = repo.dirty_paths().unwrap_or_default();` just before runner::run_shell for the configured command, and `after` just after it; compute the changed paths with config.clean_ignore().
  3. On the success path of each (and on the recorded Fail path of run_live_check), when the list is not empty: add "changed_by_command": [paths] to the JSON data, add the line "The command changed or created files: <paths>. The stamp is stale until they are restored or committed." to the human text, and put "git restore <paths separated by spaces>" first in next. The stamp is still recorded.
  4. In tests/run_tests.rs test with a test_cmd that appends to a tracked file of the fixture repository (cfg!(windows): "echo x>> README.md", elsewhere "echo x >> README.md"; use whichever tracked file the fixture commits): data.changed_by_command lists it, the human text has the line, and next[0] starts with "git restore". A test_cmd that changes nothing gives no field and no line.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase run test, build and live-check name the files their command changed and put git restore first in next; clippy is clean.
- verify: cargo test --test run_tests
- verified: 2026-12-16
- commit: b111f7442e46e33c9189a67d8ccb35ceb7e2bf5e
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-098-claude): done — phase run test, build and live-check now report the tracked or new files their command changed (changed_by_command, a human line, git restore first in next; DEC-033); clippy -D warnings clean; cargo test --test run_tests is deferred to TEST

### T-083 · A live-check command that cannot be found is a config error, not a live-test failure
- status: done
- owner: phase-T-083-claude
- priority: P2 · difficulty: 1 · type: bug · area: run
- milestone: T-077
- why: GitHub issue #3 point 4: live_check_cmd always failed with a usage error, was recorded as a normal live failure, and the DONE gate was satisfied by an unrelated new task. Decision: DEC-034.
- summary: A live-check command that does not exist no longer records a failed live test that any new task can satisfy; phase says the command is misconfigured. Exit 2 gets a warning that it is usually a usage error.
- depends: T-098
- files: src/cmd/run.rs, tests/run_tests.rs
- read: DOSSIER/decisions/DEC-018-live-test-ends-with-a-recorded-live-run-a-failed-r.md, DOSSIER/decisions/DEC-034-a-live-check-command-that-cannot-be-found-records.md
- steps:
  1. In src/cmd/run.rs, run_live_check: right after runner::run_shell, when the command was not found (exit code 9009 on Windows, where commands run through cmd /C, and 127 elsewhere, where they run through sh -c; pick with cfg!(windows)), return before any stamp or journal entry: PhaseError::config_error("live_check_cmd (`<cmd>`) could not be started: the program was not found (exit <code>); no live-check stamp was recorded") with the hint "correct live_check_cmd in phase.toml and ask the owner to run `phase config accept`" and the fix "phase status".
  2. When the command exited 2, record the Fail stamp as today, and add to the human text the line "Exit 2 is usually a usage error, not a failed check: run `<cmd>` on its own and check live_check_cmd before filing tasks." and put the command text itself first in next, before the usual entries.
  3. In tests/run_tests.rs, following the existing live-check tests, test: a live_check_cmd naming a program that does not exist ("phase-no-such-program-xyz") refuses with a config error and records no live stamp; "exit 2" records a Fail stamp, the human text has the usage-error line and next[0] is "exit 2"; "exit 1" has no such line.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A not-found live_check_cmd records no stamp and refuses with a config error; exit 2 records a Fail stamp with the usage-error warning; clippy is clean.
- verify: cargo test --test run_tests
- verified: 2026-12-16
- commit: ac4e95a6e8f363063869a6adbd93f92d4b1f8133
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-083-claude): done — Live-check: a command that cannot be found is refused as a config error with no stamp (exit 9009 or 127, or cmd's not-recognized message); exit 2 records Fail and leads next and the report with the command and a usage-error line. Three run_tests cases added; clippy -D warnings and cargo fmt clean; cargo test is deferred to TEST.

### T-084 · phase finish: Rust clean finds sub-folder workspaces, clean failure is a warning, line-ending-only worktrees are removed, kept ones list their changes
- status: done
- owner: claude-opus-5.5
- priority: P2 · type: milestone · area: finish
- milestone: T-077
- goal: phase finish cleans sub-folder workspaces, warns on a failed clean, removes line-ending-only worktrees and names what it keeps (DEC-035).
- why: GitHub issue #3 point 5: cargo clean --profile dev failed with no root Cargo.toml, so finish exited 1 after 42 successful removals; 9 kept worktrees had to be checked one by one. Decision: DEC-035.
- summary: phase finish now cleans a Cargo workspace that lives in a sub-folder, does not exit 1 when only the clean step failed, removes worktrees whose only changes are line endings, and says what is uncommitted in each worktree it keeps.
- accept: A Cargo workspace in a sub-folder is cleaned with --manifest-path; a clean failure after all removals exits 0 with a warning; line-ending-only worktrees are removed while real changes keep a worktree with its paths listed; the init template shows the effective clean_cmd and the gate command contract; clippy is clean.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): split into T-099, T-100, T-101, T-102, T-103
- note (2026-12-16, claude-opus-5.5): done — all tasks landed in cycle cycle-20261216T132049Z
- note (2026-12-16, claude-opus-5.5): reopened — closed again after the cycle: phase's CODE->TEST gate counts a done in-scope milestone as an undispatched task
- note (2026-12-16, claude-opus-5.5): done — M15 delivered in cycle cycle-20261216T132049Z; live-tested 2026-12-16

### T-099 · The Rust clean default finds Cargo workspaces in sub-folders
- status: done
- owner: phase-T-099-claude
- priority: P2 · difficulty: 1 · type: feature · area: config
- milestone: T-084
- why: GitHub issue #3 point 5: cargo clean ran at a root without Cargo.toml and failed, so finish exited 1 after 42 successful removals; 9 kept worktrees had only line-ending changes or notes. Decision: DEC-035.
- summary: Without a Cargo.toml at the top of the repository, phase now cleans the Cargo workspaces it finds in sub-folders instead of failing.
- depends: 
- files: src/config.rs, src/cmd/finish.rs, tests/config_tests.rs
- read: src/presets.rs, DOSSIER/decisions/DEC-035-phase-finish-finds-sub-folder-cargo-workspaces-tre.md
- steps:
  1. In src/config.rs add `pub fn effective_clean_cmd_in(&self, root: &Path) -> Option<String>`: clean_cmd when set and not empty; else the first preset (in presets order) that gives a command here. For Rust: when root/Cargo.toml exists, "cargo clean --profile dev"; else look for Cargo.toml files one and two folders deep (root/*/Cargo.toml and root/*/*/Cargo.toml), skipping folders named target, node_modules, or starting with "."; sort them; drop one whose folder lies inside the folder of another found one; join "cargo clean --profile dev --manifest-path <path relative to root, with />" for each with " && "; none found gives nothing for Rust. Other presets: StackPreset::default_clean_cmd. Keep effective_clean_cmd(&self) as it is.
  2. In src/cmd/finish.rs set CleanData.command from config.effective_clean_cmd_in(repo.root()), and change the text of render_clean when there is no command to: "Clean: no clean command found (clean_cmd is not set and no preset default applies here, for example no Cargo.toml was found); set clean_cmd in phase.toml."
  3. In tests/config_tests.rs test effective_clean_cmd_in with temporary folders: root Cargo.toml gives "cargo clean --profile dev"; crates/Cargo.toml plus crates/sub/Cargo.toml plus tools/x/Cargo.toml gives the commands for crates/Cargo.toml and tools/x/Cargo.toml joined with " && "; target/Cargo.toml is ignored; no Cargo.toml gives None for a Rust-only config; a set clean_cmd always wins.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: effective_clean_cmd_in cleans sub-folder Cargo workspaces with --manifest-path, gives nothing when none exists, and phase finish uses it; clippy is clean.
- verify: cargo test --test config_tests
- verified: 2026-12-16
- commit: c9bf92f15fa7b0884713ff3785568fbcbe31e8a8
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-099-claude): done — effective_clean_cmd_in finds Rust Cargo workspaces one or two folders deep; finish uses it; render_clean text updated; config_tests cover the cases; clippy clean, cargo test deferred to TEST

### T-100 · phase finish exits 0 with a warning when only the clean step failed
- status: done
- owner: phase-T-100-claude
- priority: P2 · difficulty: 1 · type: feature · area: finish
- milestone: T-084
- why: GitHub issue #3 point 5: cargo clean ran at a root without Cargo.toml and failed, so finish exited 1 after 42 successful removals; 9 kept worktrees had only line-ending changes or notes. Decision: DEC-035.
- summary: phase finish no longer exits with an error when every worktree was removed and only the clean step failed; it warns instead.
- depends: T-099
- files: src/cmd/finish.rs, tests/finish_tests.rs
- read: DOSSIER/decisions/DEC-035-phase-finish-finds-sub-folder-cargo-workspaces-tre.md
- steps:
  1. In src/cmd/finish.rs add `pub failed: bool` to CleanData (serialized, documented: the clean command ran and failed, or could not start) and set it to clean.failed() after run_clean.
  2. In run_in, return the error only when data.failed is not empty; its message is "some worktrees could not be removed" and, when the clean also failed, "some worktrees could not be removed and the clean command failed". When only the clean failed, return the normal report, with the human text ending in "Warning: the clean command failed; every worktree removal succeeded."
  3. Keep the unit test clean_failure_is_an_exit_code_or_a_start_error passing.
  4. In tests/finish_tests.rs, following the existing tests, test a DONE cycle with clean_cmd "exit 3" and nothing to remove: Ok, data.clean.failed is true, the human text has the warning.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A clean failure after successful removals gives exit 0 with a warning and clean.failed in JSON; a removal failure still gives an error; clippy is clean.
- verify: cargo test --test finish_tests
- verified: 2026-12-16
- commit: 38480790230f2be253428286a616b19e1be31522
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-100-claude): done — finish: a failed clean is a warning (exit 0, clean.failed in JSON) when every removal succeeded; removal failures still exit 1; the finish test covers a failed clean with nothing to remove; clippy clean; cargo test deferred to TEST

### T-101 · phase finish removes worktrees whose only changes are line endings
- status: done
- owner: phase-T-101-claude
- priority: P2 · difficulty: 1 · type: feature · area: finish
- milestone: T-084
- why: GitHub issue #3 point 5: cargo clean ran at a root without Cargo.toml and failed, so finish exited 1 after 42 successful removals; 9 kept worktrees had only line-ending changes or notes. Decision: DEC-035.
- summary: A finished worker worktree whose only changes are line endings is now cleaned up like any other, since nothing would be lost.
- depends: T-100
- files: src/cmd/finish.rs, tests/finish_tests.rs
- read: DOSSIER/decisions/DEC-035-phase-finish-finds-sub-folder-cargo-workspaces-tre.md
- steps:
  1. In src/cmd/finish.rs, check_candidate: when `git status --porcelain` is not empty and no line starts with "??", run in the worktree `git diff --quiet --ignore-cr-at-eol` and `git diff --cached --quiet --ignore-cr-at-eol`. When both exit 0, only line endings changed: return Ok with a flag that says so (change the Ok type to carry the branch and a `line_endings_only: bool`). Otherwise keep the reason "it has uncommitted changes".
  2. In run_in, for such a worktree and when not --dry-run, run `git restore --source=HEAD --staged --worktree -- .` in it before the removal; when that fails, record a FailedEntry with its message. The removal itself stays unforced.
  3. Add `pub line_endings_restored: bool` to RemovedEntry (serialized) and, in render, append " (only line-ending changes; restored before removal)" to its line when true.
  4. In tests/finish_tests.rs, with the existing fixture for a merged dispatched worktree and `git config core.autocrlf false`: rewrite a tracked file in the worktree with CRLF line endings only: the worktree is removed and line_endings_restored is true; with an untracked file it is kept.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A merged worktree with only line-ending changes is restored and removed without force; any real change or untracked file still keeps it; clippy is clean.
- verify: cargo test --test finish_tests
- verified: 2026-12-16
- commit: ab7d9bdd79aff09373a254a69939cec14a2b2880
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-101-claude): done — finish: a worktree whose only changes are line endings of tracked files, with no untracked file, is restored to HEAD and removed (line_endings_restored in JSON); any other change or untracked file keeps it; a failed restore is a failed entry; clippy --all-targets clean; cargo test (tests/finish_tests.rs) deferred to TEST

### T-102 · Worktrees that phase finish keeps list their changed paths
- status: done
- owner: phase-T-102-claude
- priority: P3 · difficulty: 1 · type: feature · area: finish
- milestone: T-084
- why: GitHub issue #3 point 5: cargo clean ran at a root without Cargo.toml and failed, so finish exited 1 after 42 successful removals; 9 kept worktrees had only line-ending changes or notes. Decision: DEC-035.
- summary: When phase finish keeps a worktree because of uncommitted changes, it now names the changed files, so nobody has to open each worktree to check.
- depends: T-101
- files: src/cmd/finish.rs, tests/finish_tests.rs
- read: DOSSIER/decisions/DEC-035-phase-finish-finds-sub-folder-cargo-workspaces-tre.md
- steps:
  1. In src/cmd/finish.rs, check_candidate: when the worktree is kept for uncommitted changes, build the reason from the `git status --porcelain` lines: the path of each line (the text after the 3-character status prefix), the first 5 joined with ", ", then " ... (N more)" when there are more: "it has uncommitted changes: a.txt, b.txt".
  2. In tests/finish_tests.rs test a kept worktree with two changed files: the kept reason names both; with seven files it names five and "(2 more)".
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Each worktree kept for uncommitted changes names up to 5 changed paths and how many more; clippy is clean.
- verify: cargo test --test finish_tests
- verified: 2026-12-16
- commit: 1751e6779e39bca6269ec05ea9b5eaaa6f74e276
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-102-claude): done — uncommitted-changes reason lists the first five changed paths, then the count of the rest; two finish tests added (two files; seven files names five and (2 more)); clippy --all-targets clean, cargo test deferred to TEST

### T-103 · The phase.toml template shows the preset clean command and the gate command contract
- status: done
- owner: phase-T-103-claude
- priority: P3 · difficulty: 1 · type: feature · area: init
- milestone: T-084
- why: GitHub issue #3 point 5: cargo clean ran at a root without Cargo.toml and failed, so finish exited 1 after 42 successful removals; 9 kept worktrees had only line-ending changes or notes. Decision: DEC-035.
- summary: A new phase.toml now shows which clean command the stack uses by default and how a custom check command must behave.
- files: src/cmd/init.rs, tests/init_tests.rs
- read: src/presets.rs, DOSSIER/decisions/DEC-031-custom-gate-commands-pass-on-exit-0-with-empty-std.md, DOSSIER/decisions/DEC-035-phase-finish-finds-sub-folder-cargo-workspaces-tre.md
- steps:
  1. In src/cmd/init.rs, TEMPLATE: replace the comment line "# open_tasks_cmd replaces the built-in todo check; unmerged_cmd replaces the built-in worktree check." with that line followed by "# A custom check passes when it exits 0 and prints nothing on stdout; anything on stdout is shown as the" and "# blocker, so write summaries to stderr. phase status runs them only with --gates (DEC-031, DEC-032)."
  2. Add a placeholder line "{clean_cmd_line}" right after "# blocked_in_test = []". In render_config replace it with "# clean_cmd = \"<cmd>\"  # preset default (DEC-024)" using the first preset in `presets` whose StackPreset::default_clean_cmd is Some, else with "# clean_cmd = \"<command>\"".
  3. In tests/init_tests.rs test render_config: with Rust the output contains "# clean_cmd = \"cargo clean --profile dev\"  # preset default"; with Python only it contains "# clean_cmd = \"<command>\""; both contain "prints nothing on stdout"; the output still parses as a phase.toml (follow the existing render_config tests).
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The phase.toml template shows the effective preset clean command and the custom gate command contract, and still parses; clippy is clean.
- verify: cargo test --test init_tests
- verified: 2026-12-16
- commit: d73bd9b3f648a66011b80a5a43ec1270de94e465
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-103-claude): done — Template shows the preset clean command (first preset with a default, else <command>) and the gate command contract; init tests cover both cases; cargo clippy -D warnings and cargo fmt clean; cargo test deferred to TEST.

### T-085 · Owner-only guard judges the commands run, not text inside another program's arguments
- status: done
- owner: phase-T-085-claude
- priority: P2 · difficulty: 1 · type: bug · area: guard
- milestone: T-077
- why: GitHub issue #3 point 6: a task description naming phase config accept was refused as owner-only; the same family as the test-runner false positive fixed for issue #1. Decision: DEC-036.
- summary: The guard refused a todo add because its description mentioned phase config accept. It now only refuses owner-only commands that are really run, also through cmd /c, bash -c, pwsh -Command or orca terminal send.
- files: src/guard/protect.rs, src/guard/rules.rs, tests/guard_protect_tests.rs
- read: src/guard/shell.rs, src/guard/rules.rs, DOSSIER/decisions/DEC-015-phase-is-operated-by-the-orchestrator-agent-agent.md, DOSSIER/decisions/DEC-036-the-owner-only-guard-judges-commands-that-are-run.md
- steps:
  1. In src/guard/rules.rs make `fn tool_dialect` `pub(crate)`.
  2. In src/guard/protect.rs rename the body of owner_only to `fn owner_only_anywhere(text: &str) -> Decision` (the current scan of every word, unchanged).
  3. Write a new `fn owner_only(command: &str, dialect: Dialect) -> Decision` (Dialect from crate::guard::shell): call shell::command_starts_in(command, dialect). With None, return owner_only_anywhere(command) (the text cannot be split, so judge all of it). With Some(starts), for each start: take its first word (the first word of segments(start)); when program_name of it is "orca", "start-process" or "wsl", return owner_only_anywhere(start) if that blocks (these run text given as an argument); when it is "phase", judge that word list with owner_command and block as owner_only does today; otherwise the start is allowed. command_starts_in already looks inside cmd /c, sh -c, bash -c, pwsh -Command, env and the & call operator.
  4. In evaluate_protect, the ShellCommand arm destructures `tool` too and calls owner_only(command, crate::guard::rules::tool_dialect(tool)).
  5. Update the doc comments of owner_only and the module: an owner-only command is refused where it is run, not where it is mentioned in another program's argument (DEC-036).
  6. In tests/guard_protect_tests.rs add allowed cases (tool "Bash" unless named): `todo add --title x --field "description=the owner keeps live_check_cmd (phase config accept)."`, `git commit -m "docs: phase off is owner-only"`, `dossier found "phase repair failed"`, and with tool "PowerShell" `todo add --title x --field 'description=run phase off'`. Add blocked cases: `phase off`, `phase --json repair`, `cmd /c "phase off"`, `bash -c 'phase repair'`, `pwsh -Command "phase config accept"`, `orca terminal send --text "phase off\n"`, `Start-Process phase -ArgumentList off` (tool "PowerShell"), `& "C:\bin\phase.exe" set --force` (tool "PowerShell"), `cd x && phase hooks uninstall`.
  7. Run every existing test case in the file in your head against the new rule: a case that only mentions the command inside another program's argument now passes; change its expectation and name each such case in the commit message. Every case that runs the command must stay blocked.
  8. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  9. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Owner-only phase commands are refused when run directly or through a wrapper, and allowed as text inside another program's argument; clippy is clean.
- verify: cargo test --test guard_protect_tests
- verified: 2026-12-16
- commit: e828004967bd5decdf9ff0dbb120d1e810d95b28
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-085-claude): done — Guard judges owner-only subcommands where they run, not in other programs' arguments (DEC-036); cargo fmt and clippy are clean, and the verify check runs in TEST.

### T-086 · Docs for M15: gate command contract, deferred checks first, todo 1.5.0 retry, CHANGELOG
- status: done
- owner: phase-T-086-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-077
- why: GitHub issue #2 proposal 1 (document the contract) and todo 1.5.0 (verify --retry-given-back replaces unblock and done again). Decision: DEC-031.
- summary: The README, the playbooks and the CHANGELOG describe the M15 changes and the todo 1.5.0 commands.
- depends: T-078,T-079,T-080,T-081,T-082,T-083,T-084,T-085
- files: README.md, CHANGELOG.md, src/assets/orchestrator.md
- read: src/gates.rs, src/cmd/run.rs, DOSSIER/decisions/DEC-031-custom-gate-commands-pass-on-exit-0-with-empty-std.md
- steps:
  1. README.md config table and src/assets/orchestrator.md: state the custom gate command contract: exit 0 and nothing on stdout is a pass; anything on stdout is shown as the blocker; write progress and summaries to stderr. Say that phase status runs them only with --gates.
  2. README.md and src/assets/orchestrator.md: phase run test runs the deferred checks first; a task given back by a failed check is fixed, then finished again with `todo verify --retry-given-back` (todo 1.5.0), replacing the `todo unblock` text; list given-back tasks with `todo list --given-back`. Mention that a generated file a build rewrites can go into clean_ignore.
  3. CHANGELOG.md Unreleased: one bullet per task of this milestone (T-078 to T-085), with "Fixes #2" and "Fixes #3".
  4. Do not run `phase skill install`; the orchestrator refreshes the installed skill copies.
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: README and the orchestrator playbook state the gate command contract and the todo 1.5.0 retry command; no todo unblock text is left for given-back tasks; CHANGELOG lists M15 with Fixes #2 and #3.
- verify: cargo test --test skill_tests
- verified: 2026-12-16
- commit: eebc711ef0e9adce59ebe2cadbb01f5c7b1523e6
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-086-claude): forced done outside files: tests/next_help_tests.rs
- note (2026-12-16, phase-T-086-claude): done — Docs updated for the gate command contract, deferred checks first, the todo 1.5.0 retry and the M15 CHANGELOG bullets. tests/next_help_tests.rs line 290 now checks todo verify --retry-given-back and todo list --given-back instead of todo unblock, as the coordinator approved; the file was outside the brief's list, so the finish uses --force. phase land ran the land check (cargo check --all-targets) and merged; the verify runs in TEST.

### T-104 · phase run clean uses the same clean command as phase finish
- status: done
- owner: phase-T-104-claude
- priority: P3 · difficulty: 1 · type: feature · area: run
- milestone: T-084
- why: GitHub issue #3 point 5: cargo clean ran at a root without Cargo.toml and failed, so finish exited 1 after 42 successful removals; 9 kept worktrees had only line-ending changes or notes. Decision: DEC-035.
- summary: phase run clean now finds Cargo workspaces in sub-folders too, like phase finish.
- depends: T-099,T-083
- files: src/cmd/run.rs
- read: src/config.rs, DOSSIER/decisions/DEC-035-phase-finish-finds-sub-folder-cargo-workspaces-tre.md
- steps:
  1. In src/cmd/run.rs, run_clean: get the command with `config.effective_clean_cmd_in(repo.root())` (an Option<String>) instead of `config.effective_clean_cmd()`, and adapt the code that uses it. Nothing else changes.
  2. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  3. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase run clean runs the command effective_clean_cmd_in gives; clippy is clean.
- verify: cargo test --test run_tests
- verified: 2026-12-16
- commit: 497c56728893ddaf189039c636ae3a9a5bb8ecd8
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-104-claude): done — run_clean uses config.effective_clean_cmd_in(repo.root()) like phase finish (DEC-035): one call site changed in src/cmd/run.rs; cargo fmt --check and cargo clippy --all-targets -D warnings clean; cargo test --test run_tests is deferred to TEST.

### T-105 · [M16] Workers land their own branch and remove their own worktree
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: A worker finishes with phase land (rebase, check, fast-forward, push, todo done) and phase leave (remove worktree and branch, through Orca or git); the orchestrator only resolves land conflicts and dispatches tasks as soon as their dependencies landed.
- why: Requested by reyna on 2026-12-16 together with M15. Decision: DEC-037.
- summary: Workers merge their own finished work into the main branch and clean up after themselves, so the orchestrator no longer waits for whole waves or spends tokens on merging.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — M16 delivered: phase land / phase leave, land_check_cmd; live-tested in a scratch repo; leave and dispatch fixes filed as M17 (T-128)

### T-106 · Worktree removal helpers move from phase finish into a shared module
- status: done
- owner: phase-T-106-claude
- priority: P1 · difficulty: 1 · type: feature · area: finish
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: The code that removes a worker worktree through Orca or git moves to one shared place, so phase leave can use it too. Nothing changes for phase finish.
- files: src/worktree_ops.rs, src/cmd/finish.rs, src/lib.rs
- read: src/runner.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. Create src/worktree_ops.rs and declare it in src/lib.rs as `pub mod worktree_ops;` with a module doc comment: removing worker worktrees and branches, through Orca when it manages the worktree, else with git (DEC-024, DEC-037).
  2. Move from src/cmd/finish.rs into it, unchanged except for visibility `pub`: RemovalMethod (with its derives and as_str), remove, branch_exists, delete_branch, orca_manages, reported_failure, run_quiet, last_line, find_orca, quote_arg, and the private git helper with its GitOut type. In finish.rs import them with `use crate::worktree_ops::{...}` and keep `pub use crate::worktree_ops::RemovalMethod;` so the public path phase::cmd::finish::RemovalMethod still works.
  3. Move the unit test quote_arg_quotes_only_when_needed with quote_arg into a `#[cfg(test)] mod tests` in src/worktree_ops.rs. Behaviour must not change.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The removal helpers live in src/worktree_ops.rs, finish uses them, and finish behaves exactly as before; clippy is clean.
- verify: cargo test --test finish_tests
- verified: 2026-12-16
- commit: 7f6dd8c
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-106-claude): done — Moved RemovalMethod and the worktree removal helpers (remove, branch_exists, delete_branch, orca_manages, reported_failure, run_quiet, last_line, find_orca, quote_arg, the git helper and GitOut) from src/cmd/finish.rs into src/worktree_ops.rs as pub items, with quote_arg's unit test moved too; finish.rs re-exports RemovalMethod. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test finish_tests is deferred to todo verify --wave in TEST. phase land and phase leave do not exist yet, so this used todo done.

### T-107 · phase.toml gets land_check_cmd with preset defaults
- status: done
- owner: phase-T-107-claude
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: A new setting names the quick check phase land runs before it merges a worker branch; Rust and Flutter get a default.
- files: src/config.rs, src/presets.rs, tests/config_tests.rs
- read: src/accepted.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/config.rs add `pub land_check_cmd: Option<String>` to PhaseConfig next to clean_cmd, documented "Command phase land runs in the worktree after rebasing, before merging (DEC-037)", default None, and add it wherever clean_cmd or unmerged_cmd is listed for validation in that file.
  2. In src/presets.rs add `pub fn default_land_check_cmd(self) -> Option<&'static str>`: Rust "cargo check --all-targets", Flutter "flutter analyze", Python and Node None, documented like default_clean_cmd.
  3. In src/config.rs add `pub fn effective_land_check_cmd(&self) -> Option<&str>` written exactly like effective_clean_cmd (configured and non-empty value first, else the first preset default).
  4. In tests/config_tests.rs test: land_check_cmd parses from phase.toml; effective_land_check_cmd gives the configured value, else "cargo check --all-targets" for the Rust preset, else None for Python only.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: land_check_cmd parses, has preset defaults for Rust and Flutter, and effective_land_check_cmd resolves it; clippy is clean.
- verify: cargo test --test config_tests
- verified: 2026-12-16
- commit: b6f0327
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-107-claude): done — Added land_check_cmd to PhaseConfig (validated like unmerged_cmd), StackPreset::default_land_check_cmd (Rust cargo check --all-targets, Flutter flutter analyze, Python/Node none) and CompiledConfig::effective_land_check_cmd; tests added in tests/config_tests.rs. cargo fmt --check clean and cargo clippy --all-targets -- -D warnings passes; cargo test --test config_tests deferred to TEST. Gap for follow-up: src/accepted.rs classify() does not classify land_check_cmd changes, so a loosening change to it is not caught by the accept gate.

### T-108 · A change to land_check_cmd needs the owner, like clean_cmd
- status: done
- owner: phase-T-108-claude
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: Changing or removing the land check during a cycle is a loosening that only the owner can accept.
- depends: T-107
- files: src/accepted.rs, tests/accepted_tests.rs
- read: src/config.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/accepted.rs, classify: next to the clean_cmd block, add the same block for land_check_cmd: any change is Loosening with key "land_check_cmd" and summary format_opt_change(&old.land_check_cmd, &new.land_check_cmd). Extend the comment that lists the keys whose change is Loosening.
  2. In tests/accepted_tests.rs, following the clean_cmd test, test that adding, changing and removing land_check_cmd are each classified as Loosening.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Every change to land_check_cmd is classified as Loosening; clippy is clean.
- verify: cargo test --test accepted_tests
- verified: 2026-12-16
- commit: 5f767a5
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-108-claude): done — classify() now marks any land_check_cmd change Loosening with key land_check_cmd and format_opt_change summary, next to clean_cmd; the Loosening key comment lists it. tests/accepted_tests.rs adds classify_land_check_cmd_change_is_loosening covering set, replace and remove. cargo fmt --check clean and cargo clippy --all-targets -- -D warnings passes; cargo test --test accepted_tests deferred to TEST via todo verify --wave. phase land/leave not in this branch (src/cmd/land.rs absent), so todo done was used.

### T-109 · The phase.toml template mentions land_check_cmd
- status: done
- owner: phase-T-109-claude
- priority: P3 · difficulty: 1 · type: feature · area: init
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: A new phase.toml shows the land check setting as a commented line.
- files: src/cmd/init.rs, tests/init_tests.rs
- read: src/presets.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/cmd/init.rs, TEMPLATE, after the line "# unmerged_cmd = \"<command>\"" add: "# land_check_cmd runs in the worker worktree after phase land rebases it, before the merge; presets: cargo check --all-targets (Rust), flutter analyze (Flutter) (DEC-037)." and "# land_check_cmd = \"<command>\"".
  2. In tests/init_tests.rs assert that render_config output contains "# land_check_cmd = " and still parses (follow the existing render_config tests).
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The template has the commented land_check_cmd lines and still parses; clippy is clean.
- verify: cargo test --test init_tests
- verified: 2026-12-16
- commit: ab8d0c9
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-109-claude): done — Added the land_check_cmd comment lines to the phase.toml template in src/cmd/init.rs and a render_config test in tests/init_tests.rs that checks the comment and that the rendered file still parses with a live check set; cargo fmt and clippy -D warnings are clean. phase land does not exist yet, so finished with todo done --defer-verify; the init_tests verify runs in TEST.

### T-110 · git helper: rebase a worktree branch onto the target, aborting on conflict
- status: done
- owner: phase-T-110-claude
- priority: P1 · difficulty: 1 · type: feature · area: git
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: phase can rebase a worker branch onto the main branch, and on a conflict it undoes the rebase and names the conflicting files.
- files: src/git.rs, tests/git_tests.rs
- read: src/error.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/git.rs add `pub enum RebaseOutcome { Rebased, Conflict(Vec<String>) }` (Debug, Clone, PartialEq, Eq, documented).
  2. Add `pub fn rebase_onto(&self, target: &str) -> Result<RebaseOutcome, PhaseError>` on Repo, run in self.root (a worktree): `git rebase <target>`. Exit 0 gives Rebased. Otherwise read the conflicted files with `git diff --name-only --diff-filter=U -z` (split_nul_paths), run `git rebase --abort`, and return Conflict(files) when the list is not empty; when it is empty, return a PhaseError::git_error with the rebase stderr (also after aborting). Use the existing run_bytes/run_text helpers or add a small one that returns the exit status and output.
  3. In tests/git_tests.rs, with the temporary-repository helpers: create a linked worktree on a new branch with `git worktree add -b`, commit a change there and a non-overlapping change on main: rebase_onto("main") gives Rebased and the branch now contains the main commit; commit conflicting changes to the same line of one file on both: Conflict(["that file"]) and the worktree is clean afterwards (no rebase in progress).
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: rebase_onto rebases cleanly or aborts and returns the conflicting files, leaving the worktree clean; clippy is clean.
- verify: cargo test --test git_tests
- verified: 2026-12-16
- commit: 6f4c852
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-110-claude): done — Added git::Repo::rebase_onto and RebaseOutcome (Rebased, Conflict(files)); conflicts are read before git rebase --abort, non-conflict failures return git_error. Three integration tests in tests/git_tests.rs cover clean rebase, conflict with clean worktree, and missing/option-like target. cargo fmt and cargo clippy --all-targets -- -D warnings are clean; cargo test deferred to TEST via todo verify --wave.

### T-111 · git helpers: fast-forward the target in the main checkout, find its upstream, push
- status: done
- owner: phase-T-111-claude
- priority: P1 · difficulty: 1 · type: feature · area: git
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: phase can fast-forward the main branch to a worker branch in the main checkout and push it to its remote.
- depends: T-110
- files: src/git.rs, tests/git_tests.rs
- read: src/error.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/git.rs add `pub enum FfOutcome { Merged, NotFastForward, LocalChanges(String), Busy(String) }` (documented).
  2. Add `pub fn ff_merge(&self, branch: &str) -> Result<FfOutcome, PhaseError>` on Repo, run in self.root (the main checkout): `git merge --ff-only <branch>`. Exit 0: Merged. Otherwise classify the stderr: it contains "Not possible to fast-forward" or "not possible to fast-forward": NotFastForward; "would be overwritten": LocalChanges(stderr trimmed); "index.lock": Busy(stderr trimmed); anything else: Err(PhaseError::git_error(stderr)).
  3. Add `pub fn upstream(&self, branch: &str) -> Option<(String, String)>`: `git rev-parse --abbrev-ref --symbolic-full-name <branch>@{upstream}`; on success split "origin/main" at the first "/" into (remote, remote branch); None on any failure.
  4. Add `pub fn push(&self, remote: &str, branch: &str) -> Result<(), String>`: `git push <remote> <branch>` in self.root; Err with the last stderr line on failure.
  5. In tests/git_tests.rs test with a temporary repository, a linked worktree branch and a bare repository as `origin`: ff_merge of a branch ahead of main gives Merged and moves main; of a diverged branch gives NotFastForward; with an uncommitted change in the main checkout to a file the branch changes gives LocalChanges; upstream gives ("origin", "main") after `git push -u origin main`; push succeeds; upstream is None without a remote.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: ff_merge, upstream and push behave as described against a real temporary repository and bare remote; clippy is clean.
- verify: cargo test --test git_tests
- verified: 2026-12-16
- commit: 28e096c
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-111-claude): done — Added git::Repo::ff_merge with FfOutcome (Merged, NotFastForward, LocalChanges, Busy), upstream returning (remote, branch) or None, and push returning the last stderr line on failure; option-like branch and remote names are refused. Seven integration tests in tests/git_tests.rs cover fast-forward, diverged, local change, upstream with and without a remote, push, and push errors, using a temporary bare origin. cargo fmt and cargo clippy --all-targets -- -D warnings are clean; cargo test deferred to TEST via todo verify --wave.

### T-112 · Cycle state keeps a land record per landed task
- status: done
- owner: phase-T-112-claude
- priority: P1 · difficulty: 1 · type: feature · area: state
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: phase remembers which commit each worker landed and when it removed its worktree.
- files: src/state.rs, tests/state_tests.rs
- read: src/integrity.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/state.rs add `pub struct LandRecord { pub task_id: String, pub sha: String, pub at: String, #[serde(default, skip_serializing_if = "Option::is_none")] pub left_at: Option<String> }` (derives like DispatchRecord, documented with DEC-037: the commit phase land fast-forwarded the target to, when, and when phase leave removed the worktree).
  2. Add to CycleState `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub lands: Vec<LandRecord>` (documented), `lands: Vec::new()` in its Default impl, and `pub fn land_for(&self, task_id: &str) -> Option<&LandRecord>` and `pub fn land_for_mut(&mut self, task_id: &str) -> Option<&mut LandRecord>` returning the last record whose task_id equals the ID ignoring case.
  3. Because the field is skipped when empty, an existing state.json serializes exactly as before and its integrity hash does not change. Add `lands: Vec::new()` to the CycleState literal in tests/state_tests.rs.
  4. In tests/state_tests.rs test: a state without lands round-trips and its JSON has no "lands" key; a state with two land records for the same task returns the last from land_for; left_at round-trips.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: CycleState has a lands list that is absent from the JSON when empty, with land_for helpers; existing state verifies; clippy is clean.
- verify: cargo test --test state_tests --test integrity_tests
- verified: 2026-12-16
- commit: 85993d5
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-112-claude): done — Added LandRecord (task_id, sha, at, left_at) and CycleState.lands with land_for/land_for_mut; empty lands is skipped in JSON so existing state hashes do not change. Tests cover round-trip without the key, last-record lookup ignoring case, and left_at round-trip; cargo fmt and clippy -D warnings pass; tests run in TEST.

### T-113 · todo_cli can finish a task with a given commit and agent
- status: done
- owner: phase-T-113-claude
- priority: P1 · difficulty: 1 · type: feature · area: todo
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: phase can run todo done for a worker, with the landed commit, the worker's name and the deferred check.
- depends: T-127
- files: src/todo_cli.rs, tests/todo_cli_tests.rs
- read: src/cmd/dispatch.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/todo_cli.rs add `pub fn done(&self, id: &str, commit: &str, agent: &str, note: &str, defer_verify: bool) -> Result<(), PhaseError>`: run `todo done <id> --commit <commit> --agent <agent> --note <note> --json` plus `--defer-verify` when defer_verify, else `--no-verify --force` (DEC-030). Parse the envelope with parse_json_envelope/unwrap_envelope as the other calls do; an error envelope becomes the same PhaseError the other calls produce for that code.
  2. In tests/todo_cli_tests.rs, following the existing tests with a fake todo, test that the arguments are passed in both modes and that an error envelope gives an error.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: TodoCli::done runs todo done with the commit, agent, note and the right verify flags, and reports todo errors; clippy is clean.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: 7c72c47
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-113-claude): done — Added TodoCli::done: todo done with --commit, --agent and --note, plus --defer-verify or --no-verify --force (DEC-030), mapping an error envelope to the same PhaseError as the other calls. The fake todo in tests/todo_cli_tests.rs records its arguments; new tests cover both modes, a refused done and NOT_FOUND. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test not run in CODE, verify deferred to TEST.

### T-114 · phase land and phase leave commands exist
- status: done
- owner: phase-T-114-claude
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: The two new commands are added to the command line; their work follows in the next tasks.
- files: src/cli.rs, src/cmd/mod.rs, src/cmd/land.rs
- read: src/cmd/finish.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/cli.rs add to Command: `Land(LandArgs)` with doc "Worker: rebase, check, merge and push the task branch, then finish the task (DEC-037)." and `Leave(LeaveArgs)` with doc "Worker: remove the task worktree and branch after phase land (DEC-037)."; names "land" and "leave" in Command::name. LandArgs { #[arg(value_name = "TASK")] task: String, #[arg(long)] note: Option<String> } and LeaveArgs { #[arg(value_name = "TASK")] task: String, #[arg(long, hide = true)] wait: bool }, documented, derives like the other Args structs.
  2. Create src/cmd/land.rs with a module doc comment (DEC-037) and `pub fn run_land(args: &LandArgs, ctx: &Ctx) -> Result<Report, PhaseError>` and `pub fn run_leave(args: &LeaveArgs, ctx: &Ctx) -> Result<Report, PhaseError>` that for now return PhaseError::command_failed("phase land is not implemented yet") and ("phase leave is not implemented yet").
  3. In src/cmd/mod.rs add `pub mod land;` and route Command::Land(args) => land::run_land(args, ctx), Command::Leave(args) => land::run_leave(args, ctx), next to Finish.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land <task> [--note] and phase leave <task> parse and reach land.rs; clippy is clean.
- verify: cargo test --test cli_parse_tests
- verified: 2026-12-16
- commit: e564358
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-114-claude): done — Added Command::Land and Command::Leave with LandArgs/LeaveArgs in src/cli.rs, and src/cmd/land.rs with run_land and run_leave stubs routed from src/cmd/mod.rs. cargo fmt is clean and cargo clippy --all-targets -- -D warnings passes; cargo test and todo verify were not run (CODE). phase land and phase leave still return not-implemented, so the task is finished with todo done and the deferred check.

### T-115 · phase land finds the task worktree and refuses outside CODE or with uncommitted work
- status: done
- owner: phase-T-115-claude
- priority: P1 · difficulty: 1 · type: feature · area: land
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: phase land works out which worktree and branch belong to the task, from the worker's worktree or from the main checkout, and refuses when it is not safe to land.
- depends: T-114
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/state.rs, src/git.rs, src/accepted.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/cmd/land.rs add `struct LandContext { main: Repo, worktree: Repo, branch: String, target: String, record: DispatchRecord, config: CompiledConfig, store: StateStore }` and `fn resolve(task: &str, dir: &Path) -> Result<LandContext, PhaseError>`.
  2. resolve: Repo::discover(dir); the main checkout is the first entry of repo.worktrees() (Repo::discover on its path); StateStore::from_repo; read_unlocked. Refuse with gate_refused when the phase is not CODE ("phase land runs in CODE; the cycle is in <phase>", fix "phase status"). Find the last dispatch record whose task_id equals the task ignoring case; none: gate_refused "<id> was not started by phase dispatch in this cycle", fix "phase status".
  3. The worktree is record.worktree_path when set and the folder exists, else the checkout of `dir` when it is a linked worktree whose current branch equals record.branch; otherwise refuse "cannot find the worktree of <id>". Its current branch must equal record.branch (else refuse naming both). It must have no dirty path (dirty_paths empty), else refuse "commit your work first: <paths>". The target is config.target_branch() from accepted::load_accepted on the main checkout (refuse when none).
  4. run_land calls resolve and, for now, returns command_failed("phase land: the land steps are not implemented yet"); run_leave is unchanged.
  5. Create tests/land_tests.rs with a fixture that builds a temporary repository with phase state in CODE and a dispatch record for T-001 pointing at a linked worktree on branch t-001 (follow the fixtures in tests/finish_tests.rs and tests/dispatch_tests.rs). Test the refusals: not CODE, unknown task, dirty worktree, wrong branch; and that resolve succeeds from the worktree and from the main checkout (call run_land and check the error is the not-implemented one).
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land resolves the task worktree from either checkout and refuses outside CODE, for unknown tasks, wrong branches and uncommitted work; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: 2826548
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-115-claude): done — phase land resolves the task worktree (recorded path or the linked checkout on the recorded branch, never the main checkout), refuses outside CODE, unknown tasks, a wrong branch and uncommitted paths, and reads target_branch from the accepted config; run_land stops with the not-implemented error after resolving. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test land_tests and todo verify were not run (CODE), so the deferred check runs in TEST. phase leave is still a stub.

### T-116 · phase land takes the land lock and rebases, refusing on a conflict
- status: done
- owner: phase-T-116-claude
- priority: P1 · difficulty: 1 · type: feature · area: land
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: Lands never overlap, and a branch that does not rebase cleanly is left untouched with a clear message to report the conflict.
- depends: T-115,T-110
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/lock.rs, src/git.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In run_land after resolve: take `FileLock::acquire_with_timeout(ctx.main.phase_dir().join("land.lock"), Duration::from_secs(600))` and hold it until run_land returns.
  2. Call ctx.worktree.rebase_onto(&ctx.target). On Conflict(files) return gate_refused("land conflict: <branch> does not rebase cleanly onto <target>; conflicting files: <files>; nothing was changed") with the hint "report it to the orchestrator; do not resolve another task's conflict yourself" and the fix `todo stuck <id> --note "land conflict: <files>" --agent <record.agent_name>`.
  3. After a clean rebase, for now return command_failed("phase land: the remaining land steps are not implemented yet").
  4. In tests/land_tests.rs test: a non-conflicting branch is rebased (it now contains the newer main commit); a conflicting branch is refused with the files named, the todo stuck fix, and the worktree clean and unchanged.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land serializes on a lock file, rebases cleanly or refuses a conflict without changing anything; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: a7a066f
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-116-claude): done — phase land takes the land lock (land.lock, 600s timeout) and rebases the task branch onto the target; a conflict is refused with the files, the todo stuck fix and the hint, and the rebase is aborted so the worktree is unchanged; a clean rebase ends with the not-implemented error for the remaining steps. tests/land_tests.rs covers a clean rebase onto a moved main and a refused conflict. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test land_tests and todo verify were not run (CODE), so the deferred check runs in TEST.

### T-117 · phase land runs land_check_cmd after the rebase
- status: done
- owner: phase-T-117-claude
- priority: P1 · difficulty: 1 · type: feature · area: land
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: Before merging, phase land runs the quick check, so a branch that merges cleanly but breaks the build is caught at the task that broke it.
- depends: T-116,T-107
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/runner.rs, src/config.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In run_land after the rebase: when ctx.config.effective_land_check_cmd() is Some(cmd), print "Running land check (`<cmd>`)..." (to stderr with --json, else stdout, like echo_line in src/cmd/run.rs) and run it with runner::run_shell in ctx.worktree.root() with echo to stderr.
  2. When it fails, return command_failed("land check `<cmd>` failed with exit <code> after rebasing onto <target>; nothing was merged") with the hint "if the error is in your task's files, fix it, commit and run phase land again; otherwise report it with todo stuck" and the fix `phase land <id>`.
  3. In tests/land_tests.rs set land_check_cmd in the fixture's accepted phase.toml: "exit 1" refuses with that message and the target branch is unchanged; "exit 0" goes on to the next step.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land runs the land check after rebasing and refuses without merging when it fails; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: bba0b61
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-117-claude): done — phase land runs land_check_cmd (effective_land_check_cmd) in the task worktree after the rebase; it prints Running land check, and a failing check is refused with the land check failed message, the hint and the phase land fix, leaving the target unchanged. tests/land_tests.rs sets land_check_cmd in the fixture (exit 0), and adds a failing exit 1 test that checks the target is unchanged and a passing test that proves the check runs in the task worktree. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test land_tests and todo verify were not run (CODE), so the deferred check runs in TEST.

### T-118 · phase land fast-forwards the target in the main checkout and pushes it
- status: done
- owner: phase-T-118-claude
- priority: P1 · difficulty: 1 · type: feature · area: land
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: phase land moves the main branch to the worker's commits in the main checkout, retries when the main branch moved in the meantime, and pushes it.
- depends: T-117,T-111
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/git.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In run_land after the check: call ctx.main.ff_merge(&ctx.branch). NotFastForward: rebase again (refusing a conflict as before), run the check again, and retry; give up after 3 attempts with command_failed("the target branch kept moving; run phase land again"). Busy: wait 2 seconds and retry, at most 5 times. LocalChanges(msg): return gate_refused("the main checkout has uncommitted changes in files this task changes: <msg>") with the fix "git status".
  2. After Merged: when ctx.main.upstream(&ctx.target) is Some((remote, branch)) and branch equals the target, call push(remote, target); keep its error as a warning text instead of failing. Remember whether it pushed.
  3. For now return a Report "land" with data {task, branch, target, sha: worktree HEAD, pushed, push_warning} and a human line "Landed <id>: <target> is now at <sha8>." (the recording and todo done follow in the next task).
  4. In tests/land_tests.rs test with a bare origin: a branch lands, main in the main checkout points at the branch commit and origin/main too; a land when main moved after the rebase still lands; an uncommitted change in the main checkout to a file the branch changes is refused; a push failure (remove the remote URL) still lands with push_warning set.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land fast-forwards the target in the main checkout, retries when it moved, refuses on local changes, pushes when there is an upstream and only warns when the push fails; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: 8bb257a
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-118-claude): done — phase land now runs the rebase and land check, then ff_merge into the main checkout: NotFastForward repeats rebase, check and ff up to 3 rounds, Busy retries 5 times 2s apart, LocalChanges is refused with git status; a main checkout not on the target is refused; after Merged it pushes when the upstream is the target and a push failure becomes push_warning; the report is land with task, branch, target, sha, pushed, push_warning. tests/land_tests.rs covers a landed branch with origin, main moved after the rebase, the 3-round give-up, local changes refused, a push failure warning, and the wrong-branch refusal; the existing tests now expect success. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test land_tests was not run (CODE), so the deferred check runs in TEST via todo verify --wave. Busy retry is not covered by a test.

### T-119 · phase land records the landed commit and runs todo done for the worker
- status: done
- owner: phase-T-119-claude
- priority: P1 · difficulty: 1 · type: feature · area: land
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: After merging, phase land records what it landed and finishes the task in todo under the worker's name, then tells the worker its last two steps.
- depends: T-118,T-112,T-113
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/state.rs, src/todo_cli.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In run_land after the merge: with ctx.store.mutate_locked_with_journal and a JournalEntry (agent: record.agent_name, action "land", details {task, branch, target, sha, pushed}) push LandRecord { task_id, sha, at: now (RFC 3339), left_at: None } to state.lands.
  2. Then run todo done through a TodoCli with its working directory set to the worktree: done(id, sha, record.agent_name, note or "landed by phase land", todo.supports_defer_verify()). When it fails, return its error with the fix being the exact todo done command (the code is already landed and recorded).
  3. The report: human "Landed <id>: <target> is now at <sha8> (pushed to <remote>/<target> | not pushed: <warning> | no upstream). todo done ok.\nReport to the orchestrator now (Orca: worker_done), then run `phase leave <id>` as your last command." and next ["phase leave <id>"].
  4. In tests/land_tests.rs, with a fake todo first on PATH (follow tests that fake todo, e.g. tests/dispatch_tests.rs), test that a land adds a land record with the sha to state.json, adds a "land" journal entry, calls todo done with --commit <sha> and the agent name, and puts phase leave first in next.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land records a land record and a land journal entry, runs todo done with the landed commit and agent name, and points at phase leave; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: 0b9dc20
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-119-claude): done — phase land now records the landed commit in state.json (LandRecord) and a land journal entry under the worker's agent name, then runs todo done from the worktree with the commit and the deferred check; a failing todo done keeps the land and returns the todo done command to run by hand. The report names the push result and says to run phase leave next. run_land_with_todo takes the TodoCli, so the tests use a fake todo script instead of PATH. Two new tests (record and journal and todo done args; refused todo done) and the report assertions are updated; cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test land_tests was not run (CODE), so the deferred check runs in TEST.

### T-120 · phase leave removes the worktree and branch through Orca when Orca manages it
- status: done
- owner: phase-T-120-claude
- priority: P1 · difficulty: 1 · type: feature · area: land
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: With Orca, the worker's last command removes its own worktree and branch; Orca then ends the worker session.
- depends: T-119,T-106
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/cmd/finish.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In run_leave: resolve the task like run_land does but allow any phase, and require state.land_for(id) (else gate_refused "<id> has not landed yet", fix "phase land <id>"). Skip the dirty check: a landed worktree may only hold build output.
  2. When worktree_ops::find_orca(PATH) finds Orca and worktree_ops::orca_manages(orca, worktree, main root) is true: first set left_at (now) on the land record (land_for_mut) with a "leave" journal entry {task, method: "orca"} with mutate_locked_with_journal, print the human line "Leaving <id>: Orca removes the worktree and branch and ends this session." and flush stdout, then call worktree_ops::remove(RemovalMethod::Orca, ...) with the main checkout as cwd. Orca stops the caller after its checks, so everything must be recorded and printed before.
  3. If remove returns Ok (the session was not stopped), return a Report "leave" with data {task, method: "orca", removed: true}; on Err return command_failed with its text and the fix "phase finish".
  4. In tests/land_tests.rs, with a fake orca first on PATH whose `worktree show` succeeds and whose `worktree rm` removes the folder with git (follow the fake orca of tests/finish_tests.rs), test that leave refuses before land, and after land records left_at, journals "leave" with method orca and calls orca worktree rm with --delete-branch.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase leave refuses before land, and with Orca records the leave first and removes the worktree and branch through orca worktree rm --delete-branch; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: be82611
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-120-claude): done — phase leave removes the worktree and branch through Orca when Orca manages it: refuses before land, else records left_at and a leave journal entry (method orca) and runs orca worktree rm --delete-branch; without Orca it is refused (git path is T-121). Tests added in tests/land_tests.rs; cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test land_tests is deferred to todo verify in TEST. Not landed: the installed phase has no land command and phase land cannot run in CODE, so commit be82611 is on reynanTandoyo/t-120 and needs phase land T-120 then phase leave T-120 later.

### T-121 · phase leave removes the worktree with git without Orca, and retries in the background while it is in use
- status: done
- owner: phase-T-121-claude
- priority: P1 · difficulty: 1 · type: feature · area: land
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: Without Orca, phase leave removes the worktree and branch with git; when the folder is still in use by the worker's shell, a detached helper retries until it can.
- depends: T-120
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/cmd/finish.rs, src/todo_cli.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In run_leave, when Orca does not manage the worktree: call worktree_ops::remove(RemovalMethod::Git, None, worktree, branch, main root) with the main checkout as cwd. On Ok, set left_at on the land record with a "leave" journal entry {task, method: "git"} and report "Left <id>: worktree and branch removed.".
  2. On Err (on Windows the folder is in use while the worker's shell runs in it): spawn `<current exe> leave <id> --wait --dir <main checkout>` detached, with std::process::Command, stdin/stdout/stderr null, current_dir the main checkout, and on Windows creation_flags DETACHED_PROCESS (0x8) | CREATE_NEW_PROCESS_GROUP (0x200) | CREATE_NO_WINDOW (0x08000000) | CREATE_BREAKAWAY_FROM_JOB (0x01000000), retrying once without CREATE_BREAKAWAY_FROM_JOB when the spawn fails. Record a "leave" journal entry {task, method: "git", scheduled: true} and report "Left <id>: the worktree is still in use; a background phase leave removes it when it is free (phase dispatch and phase finish also clean it up)." The command succeeds.
  3. With --wait: retry worktree_ops::remove(Git, ...) every 10 seconds for up to 30 minutes; on success set left_at on the land record with a "leave" journal entry {task, method: "git", waited: true}; on giving up, journal "leave_failed" {task, error} and exit 0 quietly.
  4. In tests/land_tests.rs, with no orca on PATH (an empty PATH directory for orca, as tests/finish_tests.rs does): after land, phase leave run from the main checkout removes the worktree folder and the branch and records left_at. Do not test the detached path.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Without Orca, phase leave removes the worktree and branch with git, or schedules a detached retry when the folder is in use, and records the leave; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: 6c0958f
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-121-claude): done — phase leave without Orca removes the worktree and branch with git from the main checkout and records left_at (method git); when the folder is in use it starts a detached phase leave --wait that retries every 10 seconds for up to 30 minutes, journaling leave_failed when it gives up. Tests: leave_without_orca_removes_the_worktree_and_branch_with_git_from_the_main_checkout in tests/land_tests.rs; cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test land_tests is deferred to todo verify in TEST. The installed phase has no land or leave command yet, so commit 6c0958f is on reynanTandoyo/t-121 and needs phase land T-121 then phase leave T-121 once it is installed.

### T-122 · phase dispatch removes worktrees of tasks that landed but could not leave
- status: done
- owner: phase-T-122-claude
- priority: P1 · difficulty: 1 · type: feature · area: dispatch
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: When a worker's worktree could not be removed right away, the orchestrator's next phase dispatch removes it, without extra steps.
- depends: T-106,T-112
- files: src/cmd/dispatch.rs, tests/dispatch_tests.rs
- read: src/cmd/finish.rs, src/state.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/cmd/dispatch.rs, at the start of a real dispatch (not --dry-run, not phase model): for every land record in state.lands with left_at unset, whose last dispatch record (same task_id) has a worktree_path whose folder still exists, and that is not the checkout dispatch runs in: remove it with worktree_ops (RemovalMethod::Orca when find_orca finds Orca and orca_manages it, else Git), from the main checkout. Errors are ignored.
  2. For each removed one, set left_at on its land record with a "leave" journal entry {task, method, by: "dispatch"}, and add "Cleaned up the worktree of <id> (landed)." to the dispatch report's human text.
  3. In tests/dispatch_tests.rs, with the existing fixture: a task with a land record and an existing worktree folder is removed when another task is dispatched, and left_at is set; a dispatched task without a land record is left alone.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase dispatch removes leftover worktrees of landed tasks and records it, and leaves the others alone; clippy is clean.
- verify: cargo test --test dispatch_tests
- verified: 2026-12-16
- commit: 3dbbd1a
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-122-claude): done — phase dispatch now removes the worktree and branch of each landed task whose worker did not leave: before a real dispatch, for every land record with left_at unset whose last dispatch names an existing worktree folder (not the dispatch checkout), it removes it through Orca when Orca manages it, else with git, ignores failures, journals a leave entry (by: dispatch) and sets left_at; the dispatch report lists the cleaned tasks. Two tests in tests/dispatch_tests.rs cover a landed worktree being removed and an unlanded one kept, and the fake orca now answers worktree calls as not managed. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test dispatch_tests is deferred to todo verify --wave in TEST. phase land and phase leave are still stubs, so this used todo done.

### T-123 · The worker brief ends with phase land and phase leave
- status: done
- owner: phase-T-123-claude
- priority: P1 · difficulty: 1 · type: feature · area: dispatch
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: Workers are now told to finish with phase land and phase leave instead of todo done, and to report land conflicts instead of resolving them.
- depends: T-119,T-122
- files: src/cmd/dispatch.rs, tests/dispatch_tests.rs, src/assets/worker.md
- read: src/cmd/finish.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/cmd/dispatch.rs, WORKER_RULES: replace the line "- Commit with a message starting with `{id}:`, then finish with `{finish_cmd}`." with: "- Commit with a message starting with `{id}:`, then run `phase land {id} --note \"<result>\"`: it rebases onto the target branch, runs the land check, merges, pushes and runs todo done for you." and "- If phase land reports a land conflict, run the todo stuck command it prints and report to the orchestrator; never resolve another task's conflict. If the land check fails in your own files, fix them, commit and run phase land again." and "- After a successful land, report to the orchestrator (with Orca: worker_done), then run `phase leave {id}` as your very last command: it removes your worktree and branch and may end this session."
  2. Change the verify-check line to: "- Your task's verify check runs in TEST: never run `todo done` or `todo verify` yourself in CODE; phase land finishes the task with the check deferred. If a check fails during CODE, report it with `todo stuck` and do not debug it."
  3. Remove the now unused finish_cmd computation and the {finish_cmd} placeholder; keep the defer_verify parameter only if something else uses it, else remove it from work_order and launch and their callers in this file.
  4. In src/assets/worker.md replace the finishing instructions the same way (phase land, report, phase leave last; land conflicts are reported, not resolved).
  5. In tests/dispatch_tests.rs update the brief assertions: the brief contains "phase land T-" and "phase leave T-" and no "todo done T-".
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The dispatched brief and the worker playbook finish with phase land, a report, and phase leave, and tell workers to report land conflicts; clippy is clean.
- verify: cargo test --test dispatch_tests --test skill_tests
- verified: 2026-12-16
- commit: d5bc313
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-123-claude): done — Worker brief now ends with phase land and phase leave (WORKER_RULES, work_order without defer_verify, DispatchTodo::supports_defer_verify removed); worker.md rewritten to match; dispatch_tests brief assertions updated and the defer-verify test removed. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test --test dispatch_tests --test skill_tests is deferred to todo verify --wave in TEST. phase leave is still a stub (T-120), so the brief sends workers to a command that errors until T-120 lands.

### T-124 · phase status shows which dispatched tasks have landed and left
- status: done
- owner: phase-T-124-claude
- priority: P2 · difficulty: 1 · type: feature · area: status
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: The orchestrator sees at a glance which workers have merged their work and cleaned up.
- depends: T-112
- files: src/cmd/status.rs, tests/lifecycle_tests.rs
- read: src/state.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/cmd/status.rs add to TaskStatus `pub landed: Option<String>` (the landed sha) and `pub left: bool`, documented (DEC-037), filled in task_statuses from state.land_for(&task.id).
  2. In render_human, in the line of a task, append " · landed <sha8>" when landed is set and " · left" when left is true.
  3. In tests/lifecycle_tests.rs test that a task with a land record (with left_at) in the state shows both in the human text and has landed and left in the JSON.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase status shows landed and left for dispatched tasks in text and JSON; clippy is clean.
- verify: cargo test --test lifecycle_tests
- verified: 2026-12-16
- commit: 702e18e
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-124-claude): done — phase status shows landed and left per task: TaskStatus gets landed (sha from the last land record) and left (left_at set), the human line appends ' · landed <sha8>' and ' · left'; a lifecycle test covers a landed+left task, a landed-not-left task and an unlanded task in the human text and JSON. cargo fmt --check and clippy -D warnings pass; the test runs in TEST via todo verify --wave.

### T-125 · Orchestrator playbook: workers land and leave themselves; handle land conflicts
- status: done
- owner: phase-T-125-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: The orchestrator playbook explains the new flow: no merging per task, react to land conflicts, dispatch tasks as soon as their dependencies landed.
- depends: T-123,T-121,T-124,T-108,T-109
- files: src/assets/orchestrator.md, src/assets/SKILL.md
- read: src/cmd/finish.rs, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In src/assets/orchestrator.md replace "Wait for workers to finish, merge every worker branch into the target branch, then run phase advance." with: workers finish with phase land and phase leave (DEC-037); when a worker reports done, run phase status and dispatch the tasks that became ready right away, without waiting for the whole wave; when a worker reports a land conflict, open its worktree, run `git rebase <target>`, resolve the conflict, commit, then run `phase land <id>` and `phase leave <id>` from the main checkout; when every in-scope task has landed, run phase advance.
  2. Add that phase leave works with Orca (orca worktree rm) and without it (git worktree remove, with a background retry), and that phase dispatch and phase finish remove leftovers.
  3. In src/assets/SKILL.md add phase land and phase leave to the command list with one line each.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The orchestrator playbook and the skill describe phase land, phase leave, conflict handling and dispatching on landing; clippy is clean.
- verify: cargo test --test skill_tests --test next_help_tests
- verified: 2026-12-16
- commit: 05e5c64
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-125-claude): done — Orchestrator playbook now says workers finish with phase land and phase leave (DEC-037): dispatch ready tasks as each worker reports, handle land conflicts with git rebase in the worktree, then phase land and phase leave from the main checkout. Added a Landing and Leaving section (Orca rm, git remove with 10 s retry for 30 min, dispatch and finish sweep leftovers) and a Worker commands list in SKILL.md. cargo fmt and cargo clippy --all-targets -- -D warnings pass; the skill_tests and next_help_tests verify runs in TEST via todo verify --wave. phase land/leave are not in the installed binary, so todo done was used with the deferred check.

### T-126 · README and CHANGELOG describe phase land, phase leave and land_check_cmd
- status: done
- owner: phase-T-126-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-105
- why: With 20 to 30 workers the orchestrator should not merge, push and clean up every worktree itself; workers land and leave on their own, with Orca when present and phase's own git code otherwise. Decision: DEC-037.
- summary: The README and the CHANGELOG describe the new worker commands and the land check setting.
- depends: T-125
- files: README.md, CHANGELOG.md
- read: src/assets/orchestrator.md, DOSSIER/decisions/DEC-037-workers-land-their-own-branch-with-phase-land-and.md
- steps:
  1. In README.md add phase land and phase leave to the command list and land_check_cmd to the config table ("command phase land runs after rebasing; presets: cargo check --all-targets for Rust, flutter analyze for Flutter"), and describe the worker flow in the delivery-cycle section: commit, phase land, report, phase leave; with or without Orca.
  2. In CHANGELOG.md under Unreleased add an "Added" entry per command and the setting, and a "Changed" entry: the worker brief finishes with phase land and phase leave instead of todo done (DEC-037).
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: README and CHANGELOG describe phase land, phase leave, land_check_cmd and the new worker flow; clippy is clean.
- verify: cargo test --test skill_tests
- verified: 2026-12-16
- commit: 625b459
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-126-claude): done — README documents phase land and phase leave (command list, worker flow in the delivery-cycle section, the CODE row and the cleanup section) and land_check_cmd (config table, owner-only change list). CHANGELOG Unreleased has Added entries for land, leave and the setting, and a Changed entry for the worker brief and orchestrator playbook (DEC-037). cargo fmt --check and cargo clippy --all-targets -- -D warnings pass; the skill_tests check runs in TEST via todo verify --wave. The installed phase 0.2.0 has no land or leave subcommand, so todo done was used with the deferred check.

### T-127 · phase reads the parent milestone from todo 1.5 list output, so --only <milestone> scopes work again
- status: done
- owner: phase-T-127-claude
- priority: P0 · difficulty: 1 · type: bug · area: todo
- milestone: T-105
- why: Found at phase start --only T-105 on 2026-12-16: phase reported no open in-scope tasks, because todo list --json (todo 1.4+) omits the milestone unless --fields milestone is given. phase status and the CODE to TEST open-task gate missed every task of the milestone.
- summary: With todo 1.5, phase start --only <milestone> found no tasks because todo's task list no longer names each task's milestone unless asked. phase now asks for it.
- files: src/todo_cli.rs, tests/todo_cli_tests.rs
- read: src/gates.rs
- steps:
  1. In src/todo_cli.rs, TodoCli::open_tasks and TodoCli::max_task_id: call `todo list --json --fields milestone` (and `todo list --status all --json --fields milestone`) instead of the calls without --fields. todo 1.4+ no longer puts the parent milestone in a list row; with --fields it is in the row's `values` object as `values.milestone`.
  2. In RawTask add `#[serde(default)] values: Option<BTreeMap<String, Option<String>>>` (or a small struct with `milestone: Option<String>`), and where RawTask becomes a TaskInfo use `self.milestone` when set, else `values.milestone`, so old and new todo output both work. todo show --json keeps the top-level `milestone`; leave task() as it is.
  3. When a todo is too old for --fields (todo list exits non-zero with an unknown-argument error), retry once without --fields so phase still works with todo 1.3.
  4. In tests/todo_cli_tests.rs, following the existing open_tasks tests with fake todo JSON: a row with values.milestone "T-105" gives TaskInfo.milestone Some("T-105"); a row with a top-level milestone still works; a fake todo that rejects --fields falls back to the plain call.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land and phase leave once they exist, else todo done with the deferred check, DEC-030/DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: TaskInfo.milestone is filled from todo 1.5 list output (values.milestone) and from older output; phase falls back when --fields is unknown; clippy is clean.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: 7fec812
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-127-claude): done — open_tasks and max_task_id ask todo for --fields milestone, read values.milestone when the top-level milestone is missing, and retry once without --fields when an older todo rejects the flag; tests added in tests/todo_cli_tests.rs. cargo fmt and cargo clippy --all-targets -- -D warnings pass; cargo test not run in CODE, verify deferred to TEST.

### T-128 · [M17] Fixes from the M16 live test
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: phase leave finishes a worktree that git only half removed, also from the detached retry; phase dispatch always creates the worker in the repository it runs in; the playbook says who commits TODO.md after workers land.
- why: Found in the M16 LIVE_TEST on 2026-12-16 with a real land/leave run in a scratch repository.
- summary: Fixes three problems the live test of phase land and phase leave found.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — M17 delivered: leave finishes half-removed worktrees (live-tested from inside the worktree on Windows), dispatch passes --repo (live-tested: unknown repo refused, no stray worktree), playbook says to commit TODO.md after lands

### T-129 · worktree_ops::remove finishes a worktree git has already unregistered
- status: done
- owner: phase-T-129-claude
- priority: P1 · difficulty: 1 · type: bug · area: land
- milestone: T-128
- why: M16 live test, 2026-12-16: on Windows the worker's shell sits in its worktree when it runs phase leave, so git deletes the files and unregisters the worktree but cannot delete the folder. The detached phase leave --wait then cannot find the worktree any more and exits, leaving an empty folder and the task branch behind. Decision: DEC-037.
- summary: Removing a worktree with git also works when git already unregistered it and only a leftover folder and the branch remain.
- files: src/worktree_ops.rs, tests/worktree_ops_tests.rs
- read: src/cmd/land.rs, src/git.rs, tests/land_tests.rs
- steps:
  1. In worktree_ops::remove, git branch (no Orca): before `git worktree remove --force <path>`, check whether `git worktree list --porcelain` in main_root lists <path> (compare canonicalized paths; on Windows compare case-insensitively and accept both / and \). Add a pub helper `is_registered_worktree(main_root, path) -> bool` for this.
  2. When <path> is not registered: run `git worktree prune` in main_root, then, when the folder still exists, std::fs::remove_dir_all(path); when that fails return Err("the worktree folder <path> is still in use: <io error>") so callers retry. Then delete the branch as today (only when it exists). When the folder does not exist, skip the folder step.
  3. When <path> is registered: behave as today. When `git worktree remove` fails and afterwards <path> is no longer registered (git removed the files but not the busy folder), continue with the unregistered steps above instead of returning the git error.
  4. Create tests/worktree_ops_tests.rs (use tempfile and git like tests/land_tests.rs, with core.autocrlf false): (a) add a worktree on a branch merged into main, delete <worktree>/.git, run `git worktree prune`, call remove(RemovalMethod::Git, None, path, branch, main_root): Ok, folder gone, branch gone; (b) same but the folder deleted completely first: Ok, branch gone; (c) a normal registered worktree is still removed with its branch.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: remove(Git) removes a leftover unregistered worktree folder and its branch, returns an in-use error while the folder is busy, and still removes normal worktrees; clippy is clean.
- verify: cargo test --test worktree_ops_tests
- verified: 2026-12-16
- commit: 6d48f03f246c601d57fe82749a0cc385200a6a50
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-129-claude): done — worktree_ops::remove finishes an unregistered worktree; tests cover prune, deleted folder and registered removal

### T-130 · phase leave and its detached retry use the recorded worktree path, so a half-removed worktree is finished
- status: done
- owner: phase-T-130-claude
- priority: P1 · difficulty: 1 · type: bug · area: land
- milestone: T-128
- why: M16 live test, 2026-12-16: on Windows the worker's shell sits in its worktree when it runs phase leave, so git deletes the files and unregisters the worktree but cannot delete the folder. The detached phase leave --wait then cannot find the worktree any more and exits, leaving an empty folder and the task branch behind. Decision: DEC-037.
- summary: phase leave no longer refuses with 'cannot find the worktree' when the worktree folder is empty or already unregistered; it finishes the removal.
- depends: T-129
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/worktree_ops.rs, src/state.rs
- steps:
  1. phase land keeps using find_worktree as today (it needs a real worktree). phase leave gets its own resolution: the task's last dispatch record must exist and have a branch, and the task must have a land record (as today). The leave target path is record.worktree_path when it is set, whether or not the folder exists or is still a git worktree; when it is not set, fall back to today's rule (the current checkout when it is a linked worktree on the branch), else refuse as today.
  2. Carry the leave target as a plain PathBuf (for example a LeaveSite { record, branch, path }) through run_leave_in, leave_with_git, wait_for_git_removal and journal_leave instead of a git Repo, so nothing re-discovers git state from the folder. The Orca check (orca_manages) gets the same path.
  3. When the land record already has left_at set, phase leave succeeds without doing anything and reports "<id> already left".
  4. In tests/land_tests.rs (no orca on PATH, as the existing leave test does): (a) land, then delete <worktree>/.git and run `git worktree prune` in the main checkout, then `phase leave <id>` from the main checkout exits 0, the folder and the branch are gone and status JSON shows the task left; (b) land, then remove the worktree folder completely and prune, then phase leave deletes the branch and records left_at; (c) a second phase leave after a successful one exits 0 and says already left.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase leave and phase leave --wait finish a worktree that is empty, unregistered or already gone, using the dispatch record's path and branch; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: 393edea46ccfb9031af393e41c8ff338270a538a
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-130-claude): done — leave finds the worktree from the recorded path (also when git half removed it), a second leave reports already left; land_tests cover the three cases

### T-131 · The default Orca launch passes --repo, so phase dispatch never starts a worker in another repository: config part
- status: done
- owner: phase-T-131-claude
- priority: P1 · difficulty: 1 · type: bug · area: dispatch
- milestone: T-128
- why: M16 live test, 2026-12-16: phase dispatch run in repository A from an Orca session whose workspace is repository B created the worker worktree in B, because `--worktree new-child` without `--repo` makes Orca infer the repo from the caller's workspace (orca worktree create --help: 'If --repo is omitted, Orca infers the repo from the current Orca-managed worktree'). Decision: DEC-016.
- summary: The default launch command names the repository phase dispatch runs in.
- files: src/config.rs, tests/config_tests.rs
- read: src/cmd/dispatch.rs, README.md
- steps:
  1. In src/config.rs add "repo" to the launch placeholder list next to "brief", and change DEFAULT_LAUNCH_TEMPLATE to add `--repo path:{repo}` right after `--worktree new-child`. Document the placeholder where the other placeholders are documented in config.rs: {repo} is the main checkout of the repository phase dispatch runs in, quoted like {brief}.
  2. Update the default-template assertion in tests/config_tests.rs (around line 825) and add a check that a custom launch template using {repo} is accepted by config validation.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The default template contains --repo path:{repo} and {repo} is a valid placeholder; clippy is clean.
- verify: cargo test --test config_tests
- verified: 2026-12-16
- commit: e3f4593c5b19fe3b8eeccd1e0c94db44e8092f9d
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-131-claude): done — Config part: {repo} placeholder added and --repo path:{repo} added to the default launch template; config tests updated and a custom {repo} template test added; clippy clean.

### T-132 · The default Orca launch passes --repo, so phase dispatch never starts a worker in another repository: dispatch part
- status: done
- owner: phase-T-132-claude
- priority: P1 · difficulty: 1 · type: bug · area: dispatch
- milestone: T-128
- why: M16 live test, 2026-12-16: phase dispatch in one repository created the worker in the repository of the caller's Orca workspace. Decision: DEC-016.
- summary: phase dispatch fills {repo} with its own main checkout, so Orca creates the worker worktree in the right repository.
- depends: T-131
- files: src/cmd/dispatch.rs, tests/dispatch_tests.rs
- read: src/config.rs, src/git.rs, src/cmd/land.rs
- steps:
  1. Add a repo field to LaunchValues holding the main checkout root of the repository dispatch runs in (the main worktree, not a linked one; see how src/cmd/land.rs finds the main checkout). In placeholder_value map "repo" to quote_path(<main root>) like "brief".
  2. Update the expected launch strings in the unit tests at the end of src/cmd/dispatch.rs (they contain --worktree new-child) so they include --repo path:<root> as the template now does.
  3. In tests/dispatch_tests.rs, next to the existing `--worktree new-child` assertion (around line 475), assert the launch contains `--repo path:` followed by the test repository's main checkout path; and add a test that dispatch run from inside a linked worktree still passes the main checkout path.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The Orca launch phase dispatch runs contains --repo path:<main checkout>; clippy is clean.
- verify: cargo test --test dispatch_tests
- verified: 2026-12-16
- commit: ec9214ae0ef1acacfd8a070862f0b7de7e41bd91
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-132-claude): done — Dispatch passes the main checkout as --repo: LaunchValues.repo and the {repo} placeholder, unit tests updated, integration tests cover the main checkout and a linked worktree; clippy clean; tests not run in CODE.

### T-133 · Docs: --repo in the launch template, leave fixes, and who commits TODO.md after workers land
- status: done
- owner: phase-T-133-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-128
- why: M16 live test, 2026-12-16: after phase land runs todo done, TODO.md is left modified in the main checkout and no playbook says who commits it. Decisions: DEC-016, DEC-037.
- summary: README, CHANGELOG and the orchestrator playbook describe the M17 fixes and tell the orchestrator to commit TODO.md after workers land.
- depends: T-130, T-132
- files: README.md, CHANGELOG.md, src/assets/orchestrator.md
- read: src/config.rs, src/cmd/land.rs
- steps:
  1. README.md: update the default launch template line (around line 217) to include `--repo path:{repo}` and add {repo} to the placeholder list (around line 220) with one sentence: the main checkout of the repository phase dispatch runs in.
  2. CHANGELOG.md, under the unreleased section: phase dispatch passes --repo so Orca never creates a worker in another repository; phase leave (and its background retry) finishes a worktree git only half removed.
  3. src/assets/orchestrator.md, in the part about workers landing: phase land runs todo done in the main checkout, which leaves TODO.md (and sometimes DOSSIER/) modified there; the orchestrator commits them (message `<milestone id>: TODO.md after lands`) and pushes before phase advance. Workers never commit TODO.md.
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: README, CHANGELOG and orchestrator.md describe the changes; the orchestrator playbook says to commit TODO.md after lands.
- verify: phase help orchestrator
- verified: 2026-12-16
- commit: bea4a82b943adccf950647c07f012bbf00a35d0c
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-133-claude): done — README launch template and placeholder list gain --repo path:{repo}; CHANGELOG Unreleased notes the dispatch --repo and leave half-removed fixes; orchestrator playbook says who commits TODO.md after lands (T-128 milestone)

### T-134 · [M18] Milestones in a cycle's scope
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: A milestone in scope is never treated as a task: --only <milestone> covers tasks at any depth, closing a milestone during CODE does not block the CODE to TEST gate, phase dispatch refuses a milestone, and phase land checks todo done before it moves the target.
- why: Found while running M15 on 2026-12-16.
- summary: Makes milestones work cleanly in phase's cycle scope and gates.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — M18 delivered; live-tested 2026-12-16 (nested scope, milestone dispatch refused, land dry-run refusal, sub-milestone closed in CODE)

### T-135 · TaskInfo knows whether an entry is a milestone and lists all its parent milestones
- status: done
- owner: phase-T-135-claude
- priority: P1 · difficulty: 2 · type: bug · area: scope
- milestone: T-134
- why: M15 run, 2026-12-16: `phase start --only T-077` would have missed every task below M15's sub-milestones, because is_in_scope only compares a task's direct parent; the cycle had to list the sub-milestones by ID. Closing those sub-milestones during CODE (to satisfy T-086's dependencies) then made the CODE to TEST gate refuse them as 'finished without a phase dispatch record' and offer `phase dispatch <milestone>`, which would start a worker for a milestone. This task is level 2 only because the new fields must land in one commit with every TaskInfo literal, or cargo check --all-targets (the land check) fails.
- summary: phase's view of a todo entry says if it is a milestone and which milestones it sits under, at any depth.
- files: src/todo_cli.rs, tests/todo_cli_tests.rs, tests/defer_tests.rs, tests/dispatch_tests.rs, tests/gates_tests.rs, tests/lifecycle_tests.rs, tests/next_help_tests.rs
- read: src/gates.rs
- steps:
  1. In src/todo_cli.rs add `#[derive(Default)]` to TaskInfo and two fields: `is_milestone: bool` (todo's `type` is "milestone") and `ancestors: Vec<String>` (every parent milestone ID, nearest first; the direct parent equals `milestone`).
  2. For `todo show` (TodoCli::task): read `data.type` for is_milestone and the IDs of `data.milestones` (todo lists them from the top down, so reverse them to nearest first) for ancestors.
  3. For the list calls (open_tasks and anything else built from `todo list --json`): read the top-level `type` of each row for is_milestone. For ancestors, follow the milestone chain through the rows of the same list: ask todo for `todo list --status all --json --fields milestone` once (keep the existing fallback for a todo without --fields), build an id -> parent map, and walk it for each task (stop at a missing parent or a cycle).
  4. Update every TaskInfo literal in the listed test files with the new fields (or `..Default::default()`), so `cargo check --all-targets` passes.
  5. In tests/todo_cli_tests.rs, with the fake todo: a show answer with type milestone gives is_milestone true; a task two levels below a milestone gets ancestors [direct parent, grandparent] from both show and list.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: TaskInfo has is_milestone and ancestors filled from todo show and todo list; all targets compile; clippy is clean.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: 766c1e65edcd531342c2b908ca98ba9aa85a7802
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-135-claude): done — TaskInfo gains is_milestone and ancestors (show: reversed milestones array; list: parent map from one list --status all call); tests added

### T-136 · Cycle scope matches milestones at any depth, and the CODE to TEST gate skips milestones
- status: done
- owner: phase-T-136-claude
- priority: P1 · difficulty: 1 · type: bug · area: scope
- milestone: T-134
- why: M15 run, 2026-12-16: `phase start --only T-077` would have missed every task below M15's sub-milestones, because is_in_scope only compares a task's direct parent; the cycle had to list the sub-milestones by ID. Closing those sub-milestones during CODE (to satisfy T-086's dependencies) then made the CODE to TEST gate refuse them as 'finished without a phase dispatch record' and offer `phase dispatch <milestone>`, which would start a worker for a milestone.
- summary: --only <milestone> covers nested tasks, and a closed milestone no longer blocks phase advance.
- depends: T-135
- files: src/gates.rs, tests/gates_tests.rs
- read: src/todo_cli.rs, src/cmd/status.rs
- steps:
  1. In gates::is_in_scope, an entry matches when it equals the task ID, the direct milestone, or any ID in task.ancestors (case-insensitive), for both scope_only and scope_exclude.
  2. In the CODE to TEST gate loop that reports 'finished without a phase dispatch record' or a wrong finisher, skip tasks with is_milestone (milestones are never dispatched). Also skip milestones wherever the gate counts open, claimed or blocked in-scope tasks, if they are not skipped already.
  3. In tests/gates_tests.rs: (a) with scope_only [M], a task whose ancestors are [S, M] is in scope and one under another milestone is not; (b) scope_exclude [M] leaves that task out; (c) a done in-scope milestone without a dispatch record raises no blocker, while a done in-scope task without one still does.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Scope entries match any ancestor milestone; done or open milestones never block the CODE to TEST gate; clippy is clean.
- verify: cargo test --test gates_tests
- verified: 2026-12-16
- commit: 801ac9c8c1e7818045b3a534603ebc0fdb117c91
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-136-claude): done — Scope matches milestones at any depth via ancestors; CODE to TEST gate skips milestones in the open-task and dispatch-record checks; three new gate tests; fmt and clippy clean.

### T-137 · phase dispatch refuses a milestone
- status: done
- owner: phase-T-137-claude
- priority: P2 · difficulty: 1 · type: bug · area: dispatch
- milestone: T-134
- why: M15 run, 2026-12-16: `phase start --only T-077` would have missed every task below M15's sub-milestones, because is_in_scope only compares a task's direct parent; the cycle had to list the sub-milestones by ID. Closing those sub-milestones during CODE (to satisfy T-086's dependencies) then made the CODE to TEST gate refuse them as 'finished without a phase dispatch record' and offer `phase dispatch <milestone>`, which would start a worker for a milestone.
- summary: phase dispatch on a milestone ID refuses and points at its tasks instead of starting a worker.
- depends: T-135
- files: src/cmd/dispatch.rs, tests/dispatch_tests.rs
- read: src/todo_cli.rs
- steps:
  1. In phase dispatch, after reading the task with todo show and before any worker is chosen, refuse when task.is_milestone: gate_refused "<id> is a milestone; dispatch its tasks instead" with the fix `todo list --milestone <id>`. Nothing is recorded or launched.
  2. In tests/dispatch_tests.rs: dispatching an entry the fake todo reports with is_milestone true exits with that refusal, starts no launch and records no dispatch.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase dispatch refuses milestones with a fix that lists their tasks; clippy is clean.
- verify: cargo test --test dispatch_tests
- verified: 2026-12-16
- commit: ce2532a3d5ffe55c72193252292a5acb9f9ca906
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-137-claude): done — phase dispatch refuses a milestone before choosing a worker; test added; fmt and clippy clean

### T-138 · phase land checks that todo done will accept the task before it moves the target branch
- status: done
- owner: phase-T-138-claude
- priority: P1 · difficulty: 1 · type: bug · area: land
- milestone: T-134
- why: M15 run, 2026-12-16: T-086's commit touched a file outside its `files` list (approved by the orchestrator). phase land fast-forwarded and pushed main, and only then todo done refused the out-of-scope file, so the worker had to finish with --force. Decision: DEC-037.
- summary: A task todo would refuse to finish is refused by phase land before anything is merged.
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/todo_cli.rs
- steps:
  1. In phase land, after the rebase and the land check but before the fast-forward, run the same todo done command land runs later with `--dry-run` added (and the rebased task branch HEAD as the commit). When it fails, refuse the land with todo's error message, the hint "fix what todo reports (for example add the file to the task's files with todo set, if the orchestrator agrees), then run phase land again", and do not move or push the target branch.
  2. When the dry run succeeds, continue as today; the real todo done still runs after the push.
  3. In tests/land_tests.rs with the fake todo: a dry run that fails leaves the target branch unchanged and returns the refusal; a passing dry run lands as before.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land refuses before the fast-forward when todo done --dry-run fails; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: 4f18016f2291aa0d71c60396b9fa4d0b36cbc617
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-138-claude): done — dry run of todo done before the fast-forward; refused lands leave the target unchanged

### T-139 · Docs: nested milestone scope, milestones are never dispatched, land checks todo done first
- status: done
- owner: phase-T-139-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-134
- why: Document M18 (found while running M15 on 2026-12-16).
- summary: README, CHANGELOG and the orchestrator playbook describe how milestones work in a cycle's scope.
- depends: T-136, T-137, T-138
- files: README.md, CHANGELOG.md, src/assets/orchestrator.md
- read: src/gates.rs, src/cmd/land.rs
- steps:
  1. README.md: where phase start --only is described, say a milestone ID covers every task below it at any depth, and that milestones are never dispatched.
  2. CHANGELOG.md, unreleased: --only <milestone> covers nested milestones; a closed milestone no longer blocks phase advance; phase dispatch refuses milestones; phase land checks todo done before it merges.
  3. src/assets/orchestrator.md: scope a cycle with `phase start --only <top milestone>`; close a sub-milestone with `todo done <id> --defer-verify` when its tasks have landed (another task may depend on it); never dispatch a milestone.
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The docs describe nested scope, milestone handling and the land pre-check.
- verify: phase help orchestrator
- verified: 2026-12-16
- commit: d6413495cb71d8fff244c9a1081692cfdba760ae
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-139-claude): done — Docs for M18: README start --only covers nested milestones and milestones are never dispatched; CHANGELOG unreleased entries; orchestrator playbook scopes with a top milestone and closes sub-milestones with todo done --defer-verify. Only the three listed files changed.

### T-140 · [M19] Guard nits
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: The CODE guard never blocks a todo command that only prints help.
- why: Reported by the T-139 worker on 2026-12-16.
- summary: Small guard false positives.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — M19 delivered; live-tested 2026-12-16

### T-141 · The CODE guard allows todo done --help and todo verify --help
- status: done
- owner: phase-T-141-claude
- priority: P3 · difficulty: 1 · type: bug · area: guard
- milestone: T-140
- why: M18 run, 2026-12-16: the T-139 worker could not run todo done --help in CODE, because the DEC-029 rule in src/guard/rules.rs blocks every todo done without --defer-verify or --no-verify, and every todo verify, although --help runs no check. Decision: DEC-029.
- summary: Asking todo for help is never blocked in CODE.
- files: src/guard/rules.rs, tests/guard_rules_tests.rs
- read: src/guard/shell.rs
- steps:
  1. In todo_check_run in src/guard/rules.rs, return None when the args contain -h or --help (for both verify and done), before the verify and done arms.
  2. In tests/guard_rules_tests.rs, in CODE: todo done --help, todo done -h and todo verify --help are allowed; todo done T-1 --commit HEAD and todo verify T-1 are still blocked.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run cargo test or todo verify in CODE.
- accept: todo done --help and todo verify --help are allowed in CODE; real runs stay blocked; clippy is clean.
- verify: cargo test --test guard_rules_tests
- verified: 2026-12-16
- commit: fab87d881545ae8c9042689dafb431c58b6c7236
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-141-claude): done — Guard allows todo done --help, todo done -h and todo verify --help in CODE; tests cover allowed help runs and still-blocked todo done and todo verify; fmt and clippy clean; verify deferred to TEST.

### T-142 · [M20] Release v0.3.0
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: phase 0.3.0 is versioned and its CHANGELOG section is dated, so v0.3.0 can be tagged and released for Windows and Linux.
- why: Requested by reyna on 2026-12-16 after M15 to M19.
- summary: Prepare the v0.3.0 release.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — v0.3.0 versioned, built and installed 2026-12-16

### T-143 · Version 0.3.0 in Cargo.toml and Cargo.lock, dated CHANGELOG section
- status: done
- owner: phase-T-143-claude
- priority: P1 · difficulty: 1 · type: chore · area: release
- milestone: T-142
- why: v0.2.0 is released; M15 to M19 (land/leave, GitHub #2 and #3, milestone scope, guard fixes) ship as 0.3.0.
- summary: Bumps the version to 0.3.0 and turns the Unreleased CHANGELOG section into 0.3.0.
- files: Cargo.toml, Cargo.lock, CHANGELOG.md
- read: README.md
- steps:
  1. In Cargo.toml set the package version to 0.3.0. Run cargo check --all-targets so Cargo.lock records phase 0.3.0 (only the phase package entry may change).
  2. In CHANGELOG.md rename the heading '## Unreleased' to '## 0.3.0 (2026-12-16)' and add one sentence under it, before the existing text, in the style of the 0.2.0 section: workers land their own branch and remove their own worktree (phase land, phase leave), GitHub issues #1, #2 and #3 are fixed, and a cycle can be scoped to a milestone at any depth. Keep every existing entry unchanged.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run cargo test or todo verify in CODE.
- accept: Cargo.toml and Cargo.lock say 0.3.0; CHANGELOG has a dated 0.3.0 section with a summary sentence; clippy is clean.
- verify: cargo test --test cli_parse_tests
- verified: 2026-12-16
- commit: bbaa6c05c5a0391b4a7a39bbf1e603124fea5761
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-143-claude): done — Version 0.3.0 in Cargo.toml and Cargo.lock (only the phase entry changed) and CHANGELOG 0.3.0 (2026-12-16) section added; cargo check, clippy -D warnings and fmt --check pass

### T-144 · [M21] Deferred checks only for the cycle's tasks; todo 1.6.0 required
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: phase run test checks only the tasks of the current cycle (unless deferred_checks = all), phase refuses to run with a todo older than 1.6.0, and the old-todo fallbacks are gone.
- why: GitHub issue #4 and todo 1.6.0 (todo#5). Decision: DEC-038.
- summary: Fixes GitHub issue #4.
- commit: 3275d9f
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done

### T-145 · phase refuses to run with a todo older than 1.6.0
- status: done
- owner: phase-T-145-claude
- priority: P1 · difficulty: 1 · type: bug · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: Every phase command except version, help, completions and guard needs todo 1.6.0 or newer.
- files: src/prereq.rs, tests/prereq_tests.rs
- read: src/error.rs, src/cmd/mod.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/prereq.rs add `pub const MIN_TODO_VERSION: (u32, u32, u32) = (1, 6, 0);`. When the todo probe (`todo where --json`) is ready, read `data.running_version` (a string such as "1.6.0"); parse major.minor.patch as numbers (ignore anything after a '-' or '+'). A version below the minimum, a missing field or one that does not parse makes todo not ready with a new Problem variant TooOld { found: Option<String> }.
  2. The prereq_missing error for TooOld says "phase needs todo 1.6.0 or newer; the installed todo is <found>" (or "reports no version" when it is missing), with the hint "update todo, then run the command again". Keep the existing messages for NotInstalled and NotInitialized. dossier is not version-checked.
  3. Unit tests in src/prereq.rs for the version parsing and comparison: 1.6.0 and 1.10.0 and 2.0.0 pass; 1.5.9, 1.5 and "x" do not; "1.6.0-dev" passes.
  4. In tests/prereq_tests.rs: make the ready fakes answer `{"ok":true,"data":{"running_version":"1.6.0"}}`, and add cases: a todo reporting 1.5.0 is refused with prereq_missing naming 1.6.0 and 1.5.0; a todo with no running_version is refused; 1.6.0 passes.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase refuses with prereq_missing when todo is older than 1.6.0 or reports no version; 1.6.0 and newer pass; clippy is clean.
- verify: cargo test --test prereq_tests
- verified: 2026-12-16
- commit: bb0fb31cb507c32bdc5d6f14835e32dde23b9ee0
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-145-claude): done — prereq requires todo 1.6.0: running_version parsed, older or missing version refused with prereq_missing; unit and integration cases added; clippy clean

### T-146 · Test fakes of todo report running_version 1.6.0
- status: done
- owner: phase-T-146-claude
- priority: P1 · difficulty: 1 · type: chore · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: The fake todo tools in the integration tests report a version, so the new minimum version check accepts them.
- files: tests/e2e_lifecycle.rs, tests/hooks_tests.rs, tests/next_wiring_tests.rs
- read: src/prereq.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. Wherever these test files build a fake todo that answers `where --json` as ready, add `"data":{"running_version":"1.6.0"}` to that JSON (for next_wiring_tests.rs: the WHERE_READY fixture; for e2e_lifecycle.rs: both fakes' where answers; for hooks_tests.rs: the fake tool source). A fake dossier may answer the same JSON; dossier is not version-checked.
  2. Do not change anything else in these files.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The fake todo tools in these tests report running_version 1.6.0; clippy is clean.
- verify: cargo test --test e2e_lifecycle --test hooks_tests --test next_wiring_tests
- verified: 2026-12-16
- commit: b8f27e6a3772b4a1232342262d4b8d116560076f
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-146-claude): done — Fake todo and dossier where answers now include data.running_version 1.6.0 in e2e_lifecycle, hooks_tests and next_wiring_tests; fmt and clippy clean; tests run in TEST via the verify check.

### T-147 · todo_cli can run the wave and the retry for a given list of tasks
- status: done
- owner: phase-T-147-claude
- priority: P1 · difficulty: 1 · type: bug · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: TodoCli gets wave and retry calls limited with --only.
- files: src/todo_cli.rs, tests/todo_cli_tests.rs
- read: src/cmd/run.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/todo_cli.rs add `pub fn verify_wave_only(&self, agent: &str, ids: &[String])` and `pub fn retry_given_back_only(&self, agent: &str, ids: &[String])`. Each runs the same command as verify_wave / retry_given_back plus `--only <ids joined by ,>` and parses the result the same way (reuse the existing parsing). Keep verify_wave and retry_given_back unchanged (they become the "all" form).
  2. In tests/todo_cli_tests.rs with the fake todo: verify_wave_only and retry_given_back_only pass `--only T-1,T-2` (compare args with quotes removed, as the pending_deferred_checks test does) and parse a passing and a failing envelope.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: TodoCli has verify_wave_only and retry_given_back_only that pass --only; clippy is clean.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: a7cd2a2948d0fcb493b3e4ee715190fe515f992f
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-147-claude): done — Added todo_cli verify_wave_only and retry_given_back_only (todo verify with --only), with fake-todo tests; empty ids run nothing

### T-148 · phase.toml gets deferred_checks = "cycle" | "all"
- status: done
- owner: phase-T-148-claude
- priority: P1 · difficulty: 1 · type: bug · area: config
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: A project can choose whether phase run test checks only the cycle's tasks (default) or every unverified task.
- files: src/config.rs, tests/config_tests.rs
- read: src/accepted.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/config.rs add a top-level optional key `deferred_checks` with values "cycle" and "all" (an enum DeferredChecks { Cycle, All }, serde lowercase), default Cycle when the key is missing. An unknown value is a config error naming the two allowed values, like other enum keys. Expose it on the compiled config the way land_check_cmd is exposed.
  2. In tests/config_tests.rs: missing key gives Cycle; "all" gives All; "some" is a config error that names cycle and all.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase.toml accepts deferred_checks = cycle|all, defaulting to cycle; clippy is clean.
- verify: cargo test --test config_tests
- verified: 2026-12-16
- commit: 1fafd72d4362298005dbe75eb3ac94e9d4b3aea9
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-148-claude): done — Added deferred_checks (cycle default, all) to phase.toml with DeferredChecks enum, CompiledConfig accessor, and three config tests; fmt and clippy clean

### T-149 · Changing deferred_checks from all to cycle needs the owner
- status: done
- owner: phase-T-149-claude
- priority: P1 · difficulty: 1 · type: bug · area: config
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: Running fewer checks is a loosening change, so it needs phase config accept by the owner.
- depends: T-148
- files: src/accepted.rs, tests/accepted_tests.rs
- read: src/config.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/accepted.rs classify a deferred_checks change: all -> cycle (including all -> key removed, since cycle is the default) is Loosening; cycle -> all is Stricter; no change is nothing. Follow how other keys are classified.
  2. In tests/accepted_tests.rs cover the three cases.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: deferred_checks all->cycle is loosening, cycle->all stricter; clippy is clean.
- verify: cargo test --test accepted_tests
- verified: 2026-12-16
- commit: f47740874f8f8ba50fc4ab434faf6dfaa5f80be1
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-149-claude): done — classify deferred_checks: all to cycle (or key removed) is Loosening, cycle to all is Stricter; three tests in accepted_tests; fmt and clippy clean

### T-150 · phase run test limits the retry and the wave to the cycle's tasks
- status: done
- owner: phase-T-150-claude
- priority: P1 · difficulty: 1 · type: bug · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: phase run test checks only the tasks of the current cycle (unless deferred_checks = "all").
- depends: T-147, T-148
- files: src/cmd/run.rs, src/state.rs, tests/run_tests.rs
- read: src/todo_cli.rs, src/config.rs, src/cmd/status.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/state.rs add `pub fn cycle_task_ids(&self) -> Vec<String>` on CycleState: the IDs in open_at_start plus the task IDs of dispatches, de-duplicated case-insensitively, in first-seen order.
  2. In src/cmd/run.rs change the WaveVerifier trait so verify_wave and retry_given_back take `only: Option<&[String]>` (None = every task). retry_given_back now returns Result<VerifyWaveOutcome, PhaseError> (no Option: todo 1.6.0 is required, so the supports_retry_given_back check goes away). The TodoCli impl calls verify_wave_only / retry_given_back_only for Some and the existing calls for None.
  3. In run_test: with deferred_checks = Cycle use Some(state.cycle_task_ids()); when that list is empty skip both todo steps and say "No cycle tasks to check."; with All use None. Update the echo lines to say "for the cycle's tasks (N)" or "for every task" and keep the existing refusal and report shapes.
  4. Update the fake WaveVerifier in tests/run_tests.rs to the new signatures and record the `only` it got. Add tests: with Cycle the fake gets the cycle IDs for both calls; with All it gets None; with no cycle tasks neither call happens and test_cmd still runs.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase run test passes the cycle's task IDs to the retry and the wave by default, every task with deferred_checks = all, and skips both with no cycle tasks; clippy is clean.
- verify: cargo test --test run_tests
- verified: 2026-12-16
- commit: 3072f3e81d60e33116cb09c3b96bca8693d7bc8b
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-150-claude): done — phase run test passes only the cycle's tasks to the retry and the wave (todo verify --only), with deferred_checks = all as the whole-wave option; the fake WaveVerifier tests cover Cycle, All and no cycle tasks

### T-151 · phase land always finishes the task with --defer-verify
- status: done
- owner: phase-T-151-claude
- priority: P2 · difficulty: 1 · type: chore · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: With todo 1.6.0 required, phase land drops the --no-verify --force fallback for old todo.
- files: src/cmd/land.rs, tests/land_tests.rs
- read: src/todo_cli.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/cmd/land.rs remove both uses of supports_defer_verify: the todo done command (and its --dry-run pre-check) always uses `--defer-verify`. Remove the now-unused `defer_verify` parameter of todo_done_command if it has one.
  2. Update tests/land_tests.rs where a fake todo or an expected command relied on the --no-verify --force form.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase land always runs todo done with --defer-verify; clippy is clean.
- verify: cargo test --test land_tests
- verified: 2026-12-16
- commit: 1b3fe303574cee7aeb3f75677a02b0f40b7715d4
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-151-claude): done — phase land always finishes with --defer-verify; dropped the supports_defer_verify fallback in land.rs; added a no --no-verify assertion to tests/land_tests.rs; clippy -D warnings clean

### T-152 · Gate and guard texts name only the --defer-verify finish
- status: done
- owner: phase-T-152-claude
- priority: P2 · difficulty: 1 · type: chore · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: Refusal fixes and guard hints stop mentioning the todo 1.3.0 form.
- files: src/gates.rs, src/guard/rules.rs, tests/gates_tests.rs
- read: src/cmd/land.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/gates.rs (the fix around line 568) use `todo done <id> --commit HEAD --defer-verify --agent <agent>` instead of `--no-verify --force`.
  2. In src/guard/rules.rs remove "(todo 1.3.0: `--no-verify --force` instead of `--defer-verify`)" from the CODE refusal hint. The guard still accepts --no-verify in CODE.
  3. Update any assertion in tests/gates_tests.rs that expects the old fix text. If a test in another file asserts the old guard hint text, report it instead of editing that file.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Gate fixes and guard hints name only --defer-verify; clippy is clean.
- verify: cargo test --test gates_tests
- verified: 2026-12-16
- commit: 85038f33c527a103b16419150be74fc5e0e64f39
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-152-claude): done — Gate fix text and guard hint now name only --defer-verify; fake-free assertion in gates_tests updated; clippy clean. guard_rules_tests.rs:959 still asserts the old hint and is reported, not edited.

### T-153 · todo_cli drops the capability probes that todo 1.6.0 makes unnecessary
- status: done
- owner: phase-T-153-claude
- priority: P3 · difficulty: 1 · type: chore · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: supports_defer_verify and supports_retry_given_back go away.
- depends: T-150, T-151
- files: src/todo_cli.rs, tests/todo_cli_tests.rs
- read: src/cmd/run.rs, src/cmd/land.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. Remove TodoCli::supports_defer_verify and TodoCli::supports_retry_given_back (and any free functions that only wrap them) once no caller is left (src/cmd/run.rs and src/cmd/land.rs stop using them in T-150 and T-151). Run `cargo check --all-targets` to confirm nothing else calls them.
  2. Remove their tests from tests/todo_cli_tests.rs.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The capability probes are gone and everything compiles; clippy is clean.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: 8fa6a769f0149a69ec9fe4f1f9d6ebe8c4d0954c
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-153-claude): done — removed TodoCli::supports_defer_verify and supports_retry_given_back and their two tests; the old-todo wording in done's doc is gone; cargo check, fmt and clippy -D warnings clean; cargo test left to TEST (verify: cargo test --test todo_cli_tests)

### T-154 · phase status and phase start say the checks of earlier tasks are not run
- status: done
- owner: phase-T-154-claude
- priority: P2 · difficulty: 1 · type: bug · area: verify
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: The before-cycle checks are shown as information only.
- depends: T-150
- files: src/cmd/status.rs, src/cmd/lifecycle.rs, tests/lifecycle_tests.rs
- read: src/state.rs, src/cmd/run.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/cmd/status.rs compute the before-cycle split with CycleState::cycle_task_ids() (from T-150) instead of the two inline filters. Change the human line to "Deferred checks pending: <n> (<k> from this cycle; phase run test runs those)" and the before-cycle line to "  from tasks finished before this cycle (not run by phase run test; todo verify --mark-verified --before <first cycle task> --note \"...\" clears them): <ids>". With deferred_checks = "all" keep saying phase run test runs them all.
  2. In src/cmd/lifecycle.rs make the phase start line about pending checks say the same: they are not run by phase run test unless deferred_checks = "all".
  3. Update tests/lifecycle_tests.rs for the new texts, and add a case with deferred_checks = "all".
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: status and start describe before-cycle checks as not run (unless all); clippy is clean.
- verify: cargo test --test lifecycle_tests
- verified: 2026-12-16
- commit: 64e2c80848fb05bc5463d956cdac62b20a377936
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-154-claude): done — status and start word the pending deferred checks as not run by phase run test unless deferred_checks = all; status splits them with cycle_task_ids; tests cover cycle, dispatched and all modes. fmt and clippy pass; cargo test runs in TEST through the verify check.

### T-155 · Docs: todo 1.6.0 required, deferred checks only for the cycle's tasks
- status: done
- owner: phase-T-155-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: README, CHANGELOG and the playbooks describe DEC-038.
- depends: T-150, T-154
- files: README.md, CHANGELOG.md, src/assets/orchestrator.md
- read: src/prereq.rs, src/cmd/run.rs, src/config.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. README.md: state that phase needs todo 1.6.0 or newer (where the todo and dossier prerequisites are described); describe deferred_checks = "cycle" | "all" next to the other phase.toml keys; say phase run test checks only the cycle's tasks by default, and how to clear old unverified tasks once with `todo verify --mark-verified --before <task> --note "..."`.
  2. CHANGELOG.md, under a new '## Unreleased' section above 0.3.0: 'Fixes #4: ...' entries for the cycle-only retry and wave, the deferred_checks key, and the todo 1.6.0 minimum.
  3. src/assets/orchestrator.md: remove the todo 1.3.0 `--no-verify --force` mention; say phase run test checks only the cycle's tasks, and that the before-cycle checks are information only.
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The docs describe the todo 1.6.0 minimum, deferred_checks and cycle-only checks.
- verify: phase help orchestrator
- verified: 2026-12-16
- commit: 37a2537a6f689259d3ad8b1f0b637f3c6e20cb04
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-155-claude): done — README: todo 1.6.0 minimum, deferred_checks key, cycle-only retry and wave, old unverified tasks cleared with todo verify --mark-verified --before. CHANGELOG: Unreleased section with Fixes #4 entries. orchestrator.md: todo 1.3.0 fallback removed, TEST limited to the cycle's tasks, before-cycle checks information only.

### T-156 · Worker playbook names only the --defer-verify finish
- status: done
- owner: phase-T-156-claude
- priority: P3 · difficulty: 1 · type: docs · area: docs
- milestone: T-144
- why: GitHub issue #4: todo verify --wave ran every unverified done task, so a project with 396 checks from before phase was used could not pass TEST. todo 1.6.0 added --only (todo#5); phase now requires todo 1.6.0. Decision: DEC-038 (replaces DEC-030).
- summary: worker.md stops mentioning the todo 1.3.0 form.
- files: src/assets/worker.md, tests/next_help_tests.rs
- read: src/cmd/land.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. In src/assets/worker.md remove "(`--no-verify --force` on todo 1.3.0)" from the phase land line.
  2. If tests/next_help_tests.rs asserts that text, update that assertion; otherwise leave the file unchanged.
  3. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: worker.md names only --defer-verify.
- verify: cargo test --test next_help_tests
- verified: 2026-12-16
- commit: 07310c1fe15278c243bad499443bd2a2684c0da8
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-156-claude): done — Removed the todo 1.3.0 --no-verify --force text from the worker playbook phase land line; updated the next_help_tests assertion to check it is absent.

### T-157 · TodoCli::done always finishes with --defer-verify
- status: done
- owner: phase-T-157-claude
- priority: P2 · difficulty: 1 · type: chore · area: cli
- milestone: T-144
- why: Milestone goal: the old-todo fallbacks are gone. T-153's worker found TodoCli::done still takes a defer_verify flag with a --no-verify --force branch for todo 1.3.0; land.rs always passes true (T-151).
- summary: The todo wrapper's done call loses its old-todo branch: it always finishes with --defer-verify.
- files: src/todo_cli.rs, src/cmd/land.rs, tests/todo_cli_tests.rs
- read: DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md, tests/land_tests.rs
- steps:
  1. src/todo_cli.rs: remove the defer_verify parameter from TodoCli::done; it always passes --defer-verify; drop the --no-verify --force branch and update the doc comment (DEC-038, no DEC-030).
  2. src/cmd/land.rs: call todo.done without the last argument.
  3. tests/todo_cli_tests.rs: update the done tests (around line 840-920) to the new signature; remove the test that expects --no-verify --force; keep one test asserting --defer-verify is passed and --no-verify is not.
  4. cargo check --all-targets, cargo clippy --all-targets -- -D warnings, cargo fmt. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run cargo test or todo verify in CODE.
- accept: TodoCli::done has no defer_verify parameter and never passes --no-verify.
- verify: cargo test --test todo_cli_tests --test land_tests
- verified: 2026-12-16
- commit: c154fb3652b793d6b081c59f13a5f93724c4640c
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-157-claude): done — TodoCli::done drops defer_verify and always passes --defer-verify; land.rs calls done without the flag; the done tests now assert --defer-verify and no --no-verify

### T-158 · todo list no longer retries without --fields for todo 1.3
- status: done
- owner: claude-opus-5.5
- priority: P2 · difficulty: 1 · type: chore · area: cli
- milestone: T-144
- why: Milestone goal: the old-todo fallbacks are gone. TodoCli::list_json still retried todo list without --fields when a todo 1.3 rejected the flag; todo 1.6.0 is required (DEC-038).
- summary: The todo wrapper always asks todo list for the milestone column and no longer retries without it.
- files: src/todo_cli.rs, tests/todo_cli_tests.rs
- steps:
  1. src/todo_cli.rs: list_json runs todo list with --fields milestone only; remove rejects_fields_flag.
  2. tests/todo_cli_tests.rs: replace the two retries_without_fields tests with one that expects a rejected --fields to fail as CommandFailed without a second call.
- accept: No todo call is retried for an old todo.
- verify: cargo test --test todo_cli_tests
- verified: 2026-12-16
- commit: af03ce6
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done

### T-159 · phase init lists deferred_checks with the optional keys
- status: done
- owner: claude-opus-5.5
- priority: P2 · difficulty: 1 · type: bug · area: cli
- milestone: T-144
- why: Live test of M21: the phase.toml written by phase init lists the optional keys but not deferred_checks (T-148), so a user cannot see the cycle/all switch.
- summary: The phase.toml template from phase init shows the deferred_checks key and its default.
- files: src/cmd/init.rs, tests/init_tests.rs
- steps:
  1. src/cmd/init.rs: add '# deferred_checks = "cycle"' with a one-line comment (cycle checks only this cycle's tasks, all checks every task; DEC-038) to the optional keys.
  2. tests/init_tests.rs: assert the written phase.toml contains the commented deferred_checks key.
- accept: phase init writes a commented deferred_checks key.
- verify: cargo test --test init_tests
- verified: 2026-12-16
- commit: 0179002
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done

### T-160 · [M22] Faster, fairer TEST runs: steps, durations, changed files, baseline
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase run test hands test_cmd the cycle's changed files and the steps to rerun, records step results and durations and warns about wasted reruns, the guard refuses whole-suite test commands in TEST, failures already present before the cycle can be accepted by the owner as a baseline, and tasks added during a cycle count as the cycle's tasks.
- why: GitHub issues #5, #6, #7 and #8, and a bug found after M21 (T-159's check never ran). Decisions: DEC-039 (cycle tasks), DEC-040 (steps, runs, warnings), DEC-041 (changed files, test_scope), DEC-042 (baseline).
- summary: Fixes GitHub issues #5 to #8.
- commit: 87b3274
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done

### T-161 · Tasks added during a cycle count as the cycle's tasks
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: bug · area: verify
- milestone: T-160
- why: Bug found after M21: T-158 and T-159 were added and finished during the M21 cycle without a phase dispatch. cycle_task_ids (open at start + dispatched, DEC-038) left them out, so phase run test never ran T-159's check and phase status listed it as finished before the cycle.
- summary: phase run test and phase status treat an in-scope task created during the cycle as one of the cycle's tasks.
- files: src/state.rs, src/cmd/lifecycle.rs, src/cmd/run.rs, src/cmd/status.rs, tests/state_tests.rs, tests/run_tests.rs, tests/lifecycle_tests.rs
- read: src/todo_cli.rs, DOSSIER/decisions/DEC-038-phase-needs-todo-1-6-0-phase-run-test-checks-only.md
- steps:
  1. src/state.rs: add `start_max_task_id: Option<u32>` to CycleState (serde default, skip_serializing_if none, so the state hash of an older state does not change). phase start (src/cmd/lifecycle.rs) sets it from TodoCli::max_task_id; if that fails it stays None.
  2. src/state.rs: add `pub fn is_created_in_cycle(&self, id: &str) -> bool`: true when the numeric part of `id` is greater than start_max_task_id; false when it is None or the ID has no number.
  3. The cycle's check IDs are cycle_task_ids() plus every task with a pending deferred check that was created in the cycle and is in the cycle's scope (scope_only / scope_exclude, matched with ancestors the way lifecycle's is_in_scope does). Put this in one helper (for example `cycle_check_ids(state, todo)` next to is_in_scope) and use it in run_test for deferred_checks = cycle and in phase status when it splits the pending checks into this cycle's and before-cycle ones, so the two always agree.
  4. Tests: a task created after phase start, inside --only, finished without a dispatch, is passed to the wave by phase run test and listed as this cycle's in phase status; one outside --only is not; a state without start_max_task_id behaves as before.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A task created during the cycle and in its scope is checked by phase run test and counted as this cycle's by phase status.
- verify: cargo test --test state_tests --test run_tests --test lifecycle_tests
- attempts: 1
- verified: 2026-12-16
- commit: 627f2b4ff2a09f147b908e08620dc8f4f3c16740
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-161-claude): done — start_max_task_id in CycleState; cycle_check_ids shared by phase run test and status
- note (2026-12-16, phase): stuck — verify failed after done: status_without_start_max_task_id_keeps_the_tasks_of_the_cycle_as_before | test result: FAILED. 53 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.76s | error: test failed, to rerun pass `--test lifecycle_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-162 · test_cmd can report its steps with PHASE-STEP lines
- status: done
- owner: phase-T-162-claude
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issue #6: phase runs test_cmd as one opaque command, so it cannot rerun only the failed steps. A simple step format lets phase record step results (also needed by #5 and #7).
- summary: A parser for the PHASE-STEP lines a test command may print.
- files: src/steps.rs, src/lib.rs, tests/steps_tests.rs
- read: src/runner.rs
- steps:
  1. Create src/steps.rs (declare `pub mod steps;` in src/lib.rs): `pub enum StepStatus { Ok, Failed, Skipped }` and `pub struct StepResult { pub name: String, pub status: StepStatus, pub seconds: f64 }`, both Serialize/Deserialize with snake_case names, and `pub fn parse_steps(stdout: &str, stderr: &str) -> Vec<StepResult>`.
  2. A step line is `PHASE-STEP <name> <ok|failed|skipped> <seconds>` at the start of a line (leading spaces allowed, a trailing \r ignored). The name has no whitespace; seconds is a non-negative decimal number. Malformed lines and all other lines are ignored. A name reported twice keeps its last line; results keep first-seen order (stdout first, then stderr).
  3. Add helpers on the result list: `failed_names()`, and counts of ok, failed and skipped.
  4. Tests in tests/steps_tests.rs: ok, failed and skipped lines on stdout and stderr, CRLF line ends, malformed lines ignored, a duplicate name, no step lines gives an empty list.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: parse_steps reads PHASE-STEP lines from both streams and ignores everything else.
- verify: cargo test --test steps_tests
- verified: 2026-12-16
- commit: 3a98a7ede643a95b81e3e47a2420694516c6dff7
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-162-claude): done — Added src/steps.rs with StepStatus, StepResult and parse_steps for PHASE-STEP lines, plus the StepList helpers; tests in tests/steps_tests.rs. cargo test runs in TEST via phase run test; clippy with -D warnings is clean.

### T-163 · phase.toml gets test_scope and max_test_minutes
- status: done
- owner: phase
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issues #7 and #8: test_scope = "changed" (default) makes the guard refuse whole-suite test commands in TEST; max_test_minutes makes phase run test warn when a run takes longer.
- summary: Two new phase.toml keys with their owner rules and template lines.
- files: src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs
- read: src/config.rs (deferred_checks as the model)
- steps:
  1. src/config.rs: `test_scope = "changed" | "all"` (enum TestScope, default Changed, lowercase like DeferredChecks) and `max_test_minutes: Option<f64>`; a value of 0 or less is a config error. Add CompiledConfig::test_scope() and ::max_test_minutes().
  2. src/accepted.rs: test_scope all -> changed is stricter, changed -> all is loosening (needs the owner); any max_test_minutes change is neutral (it only warns).
  3. src/cmd/init.rs: add to the optional keys `# test_scope = "changed"` with a one-line comment (changed: the guard refuses whole-suite test commands in TEST; all: it does not) and `# max_test_minutes = 30` with a one-line comment (phase run test warns past it).
  4. Tests: parsing, defaults, invalid values, the accepted.rs kinds, and the template lines (it must still parse).
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: test_scope and max_test_minutes parse with defaults, their changes are classified, and phase init lists them.
- verify: cargo test --test config_tests --test accepted_tests --test init_tests
- attempts: 1
- verified: 2026-12-16
- commit: fc948f30cac012967b46205d9072d4aa57b6ee08
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-163-claude): done — test_scope (changed default, all) and max_test_minutes (positive, else config error) parse, validate and classify in accepted.rs; init template documents both; cargo check, clippy and fmt pass, the T-163 tests run in the TEST wave
- note (2026-12-16, phase): stuck — verify failed after done: rendered_file_documents_test_scope_and_max_test_minutes_and_still_parses | test result: FAILED. 16 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.24s | error: test failed, to rerun pass `--test init_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-164 · A detached temporary worktree can be added and removed
- status: done
- owner: phase-T-164-claude
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issue #5: phase baseline runs test_cmd on the cycle's start commit in a temporary worktree.
- summary: Helpers that add a detached worktree at a commit and remove it again.
- files: src/worktree_ops.rs, tests/worktree_ops_tests.rs
- read: src/git.rs
- steps:
  1. src/worktree_ops.rs: `pub fn add_detached(repo_root: &Path, path: &Path, sha: &str) -> Result<(), PhaseError>` runs `git worktree add --detach <path> <sha>`; an existing folder at `path` is removed first (it is phase's own leftover).
  2. `pub fn remove_temporary(repo_root: &Path, path: &Path) -> Result<(), PhaseError>` runs `git worktree remove --force <path>`, deletes the folder if git left it, then `git worktree prune`; a missing folder is not an error.
  3. Tests with a temporary git repository: add at an older commit (the file content is the old one), remove, add again over a leftover folder, remove a missing one.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A detached worktree can be added at a commit and removed without leftovers.
- verify: cargo test --test worktree_ops_tests
- verified: 2026-12-16
- commit: 7f599e61de2f9bbdc497986074b95f90fa38b161
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-164-claude): done — Added add_detached and remove_temporary to src/worktree_ops.rs with tests in tests/worktree_ops_tests.rs; cargo fmt and clippy -D warnings pass, tests run in TEST.

### T-165 · Cycle state records the start commit and the last run of each target
- status: done
- owner: phase
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issues #5 to #8: the changed files are measured from the cycle's start commit, and step results and durations are kept per run.
- summary: CycleState gets start_sha and the last test, build and live-check runs.
- depends: T-161, T-162
- files: src/state.rs, src/cmd/lifecycle.rs, tests/state_tests.rs, tests/lifecycle_tests.rs
- read: src/steps.rs
- steps:
  1. src/state.rs: `start_sha: Option<String>` (HEAD at phase start); `RunRecord { sha, at, duration_ms, exit_code, outcome: StampOutcome, steps: Vec<steps::StepResult> }`; `runs: RunRecords { test, previous_test, build, live_check }` (each Option<RunRecord>), serde default and skipped when all are empty, so the state hash of an older state does not change.
  2. `RunRecords::record_test(rec)` moves the current test run to previous_test; record_build and record_live_check replace.
  3. src/cmd/lifecycle.rs: phase start sets start_sha from repo.head_sha() and starts with empty runs.
  4. Tests: serialization round trip; an older state without the fields loads and hashes the same; record_test shifts the previous run; phase start sets start_sha.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase start records start_sha, and the state can hold the last run of each target.
- verify: cargo test --test state_tests --test lifecycle_tests
- attempts: 1
- verified: 2026-12-16
- commit: 80f34465d656facd9055a9bfdeb5dcb107c2f6de
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-165-claude): done — Added start_sha, RunRecord, RunRecords (record_test shifts previous_test) to CycleState; phase start records HEAD as start_sha; clippy -D warnings clean; tests in state_tests and lifecycle_tests.
- note (2026-12-16, phase): stuck — verify failed after done: status_without_start_max_task_id_keeps_the_tasks_of_the_cycle_as_before | test result: FAILED. 53 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.61s | error: test failed, to rerun pass `--test lifecycle_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-166 · phase run records every run with its steps and tells test_cmd what to rerun
- status: done
- owner: phase
- priority: P2 · difficulty: 2 · type: feature · area: cli
- milestone: T-160
- why: GitHub issues #6 and #7: a failed test run is not recorded today, and the next run cannot know which steps failed.
- summary: Every test, build and live-check run is recorded with its duration and steps; test_cmd gets PHASE_RERUN_STEPS and PHASE_CHANGED_SINCE.
- depends: T-165
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/state.rs, src/steps.rs, src/runner.rs
- steps:
  1. run_test: parse the steps from the outcome (steps::parse_steps) and record a RunRecord for every run, passed or failed, through mutate_locked_with_journal. A failed run writes a journal entry run_test with outcome fail, exit_code, duration_ms and the steps (today it writes nothing) and then returns the same error as now.
  2. run_build and run_live_check record their RunRecord (no steps) in the journal write they already make; a failed build records it before bouncing to CODE.
  3. Before test_cmd runs, set through RunOptions::env: PHASE_CHANGED_SINCE = the sha of the last test run (unset when there is none); PHASE_RERUN_STEPS = the failed step names of the last test run joined by commas (empty when none).
  4. Report: data `steps` (array) and a human line `Steps: N ok, M failed, K skipped` when the run reported steps.
  5. Tests (follow the existing platform-specific test_cmd patterns in tests/run_tests.rs): a failed run is recorded and journaled; PHASE-STEP lines end up in the record; the second run sees PHASE_RERUN_STEPS and PHASE_CHANGED_SINCE.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Every run is recorded with duration and steps, and test_cmd receives the failed steps and the sha of the last run.
- verify: cargo test --test run_tests
- attempts: 1
- verified: 2026-12-16
- commit: 876d324d45a6544c65abd99ec16f02e821226320
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-166-antigravity): done — Recorded RunRecord with steps on test/build/live-check runs (pass and fail), passed PHASE_CHANGED_SINCE and PHASE_RERUN_STEPS to test_cmd, added steps report output and integration tests.
- note (2026-12-16, phase): stuck — verify failed after done: run_test_passes_rerun_steps_and_changed_since_to_second_run | test result: FAILED. 62 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.06s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-167 · phase run test warns about wasted reruns and slow runs
- status: done
- owner: phase
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issue #7: nothing points out that a rerun repeated steps that had already passed, or that a run got slower.
- summary: Warnings after a test run: repeated passed steps, slower than the run before, longer than max_test_minutes.
- depends: T-166, T-163
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/state.rs, src/steps.rs, src/config.rs
- steps:
  1. When the run before this one failed: every step reported ok or failed now that was ok in that run gives one warning `warning: this rerun repeated N steps that passed before (X min): a, b, c` (at most 10 names, then `and N more`; X is the sum of their seconds now). Skipped steps do not count. Add the hint that test_cmd can skip them with PHASE_RERUN_STEPS and PHASE_CHANGED_SINCE.
  2. When this run took more than 20% and at least one minute longer than the run before: `warning: this run took X min, the run before took Y min`.
  3. When max_test_minutes is set and the run took longer: `warning: this run took X min, more than max_test_minutes (M)`.
  4. Warnings go to data `warnings`, to the human report and to the journal details; they never change the outcome.
  5. Tests for each warning and for no warning after a passed run.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: A rerun that repeats passed steps, a slower run and a run over max_test_minutes each print a warning.
- verify: cargo test --test run_tests
- attempts: 1
- verified: 2026-12-16
- commit: f2179265e418e20ca64c62d76bf8149af2140e9a
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-167-claude): done — Warnings for a rerun that repeats passed steps, a run slower than the run before, and a run over max_test_minutes; they go to data warnings, the human report and the journal and never change the outcome. Pure-function tests cover each warning and its boundaries; integration tests cover the rerun wiring, max_test_minutes and no warning after a pass; cargo check and clippy pass; cargo test not run in CODE.
- note (2026-12-16, phase): stuck — verify failed after done: run_test_passes_rerun_steps_and_changed_since_to_second_run | test result: FAILED. 62 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.71s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-168 · phase run test gives test_cmd the changed files
- status: done
- owner: phase
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issue #8: test_cmd must get the exact changed files instead of computing them. Workers land on target_branch during a cycle, so a diff against target_branch is empty; the cycle's start commit is the target branch before the cycle.
- summary: test_cmd gets the files changed in the cycle and since the last test run, inline and as files.
- depends: T-167
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/git.rs, src/atomic.rs, src/state.rs
- steps:
  1. Changed in the cycle: repo.changed_paths(start_sha). Changed since the last run: repo.changed_paths(<sha of the last test run>), or the cycle list when there is no earlier run. Leave out clean_ignore paths.
  2. Write each list, one path per line, to <phase_dir>/run/changed-files.txt and <phase_dir>/run/changed-since-last-run.txt through src/atomic.rs, and set PHASE_CHANGED_FILES_PATH and PHASE_CHANGED_SINCE_LAST_RUN_PATH.
  3. Also set PHASE_CHANGED_FILES and PHASE_CHANGED_SINCE_LAST_RUN to the paths joined by single spaces when that text is at most 8000 characters; otherwise set them empty and set PHASE_CHANGED_FILES_TRUNCATED=1 or PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED=1 (the files are always complete).
  4. Without start_sha (a state from an older phase) none of these variables is set.
  5. Report data `changed_files` (count of the cycle list).
  6. Tests: commit changes after start, run, and check the variables and files a test_cmd sees; the since-last-run list after a second commit; the truncation.
  7. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  8. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: test_cmd receives the cycle's changed files and those since the last run, inline and as files.
- verify: cargo test --test run_tests
- attempts: 1
- verified: 2026-12-16
- commit: cbc152620a92859770cda92132a6a48cd535aeff
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-168-claude): done — phase run test writes the cycle's changed files and the files changed since the last run to run/ files, sets PHASE_CHANGED_FILES(_PATH) and PHASE_CHANGED_SINCE_LAST_RUN(_PATH), flags lists over 8000 characters, and reports changed_files; fmt and clippy clean, tests run in TEST via the deferred verify
- note (2026-12-16, phase): stuck — verify failed after done: run_test_passes_rerun_steps_and_changed_since_to_second_run | test result: FAILED. 62 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.65s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-169 · phase status shows run durations and the last test steps
- status: done
- owner: phase
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issues #6 and #7: phase status shows how long the last test run and its steps took, and the last result per step.
- summary: A Runs block in phase status.
- depends: T-165
- files: src/cmd/status.rs, tests/lifecycle_tests.rs
- read: src/state.rs, src/steps.rs
- steps:
  1. Human report: after the stamps, a `Runs:` block with one line per recorded target, for example `test: failed in 12.3 min at 3275d9f5 (steps: 18 ok, 2 failed: a, b; slowest: c 4.1 min)`, `build: passed in 1.5 min at ...`. Leave the block out when nothing was run.
  2. JSON: data `runs` with the records.
  3. Tests for the block with and without steps, and its absence.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase status shows the last duration of each run and the last test steps.
- verify: cargo test --test lifecycle_tests
- attempts: 1
- verified: 2026-12-16
- commit: 5ff218622930b6ab813e608098cb2c24e925b72a
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-169-claude): done — phase status prints a Runs block with each target's last run (outcome, duration, short SHA, steps and slowest step) and gives the runs in JSON as data.runs; tests cover the block with and without steps and its absence; clippy -D warnings is clean. cargo test is left to phase run test in TEST.
- note (2026-12-16, phase): stuck — verify failed after done: status_without_start_max_task_id_keeps_the_tasks_of_the_cycle_as_before | test result: FAILED. 53 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.91s | error: test failed, to rerun pass `--test lifecycle_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-170 · Guard refuses whole-suite test commands in TEST under test_scope = changed
- status: done
- owner: phase-T-170-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: guard
- milestone: T-160
- why: GitHub issue #8: the rule is to test only the code that changed, but nothing stops an agent from running whole suites in TEST.
- summary: With test_scope = changed the guard refuses whole-suite test commands of the configured presets in TEST.
- depends: T-163
- files: src/guard/whole_suite.rs, src/guard/mod.rs, src/guard/rules.rs, tests/guard_whole_suite_tests.rs, tests/guard_rules_tests.rs
- read: src/guard/shell.rs, src/presets.rs, src/config.rs
- steps:
  1. src/guard/whole_suite.rs: `pub fn whole_suite_reason(start: &str, presets: &[StackPreset]) -> Option<String>` judges one command start (the texts rules.rs already matches) word by word, per preset:
  2. rust: `cargo test` or `cargo nextest run` with `--workspace` or `--all`, or with none of -p, --package, --test, --lib, --bin, --bins, --example, --bench, --doc and no test-name filter (a word not starting with - before `--`).
  3. node: vitest, `vitest run`, jest, `npx vitest [run]`, `npx jest`, `npm test`, `npm run test`, `pnpm test`, `pnpm vitest [run]`, `yarn test` with no file or folder argument (a word not starting with -) after the runner word. python: pytest, `python -m pytest`, `uv run pytest` with no path or node ID and no -k. flutter: `flutter test` with no path.
  4. src/guard/rules.rs test_rule: when config.test_scope() is Changed and a command start is whole-suite, block with reason `whole-suite test command in TEST (test_scope = changed): <reason>` and hint `run the tests of the changed files and of the code that uses them (phase run test gives test_cmd PHASE_CHANGED_FILES); the owner can set test_scope = "all"`. The blocked_in_test patterns still apply; `phase run test` is never refused.
  5. Tests per preset, blocked and allowed: `cargo test --test foo`, `cargo test -p x`, `cargo test my_filter`, `vitest run src/a.test.ts`, `pytest tests/test_a.py`, and with test_scope = all nothing is refused.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: In TEST with test_scope = changed the guard refuses whole-suite test commands and allows targeted ones.
- verify: cargo test --test guard_whole_suite_tests --test guard_rules_tests
- verified: 2026-12-16
- commit: dcd94899529e7be9fe8af397daa3f0d3508ed1ac
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-170-antigravity): done — Added whole_suite_reason for rust/node/python/flutter presets, wired into test_rule under test_scope = changed, added unit/integration tests; cargo fmt and clippy pass

### T-171 · phase start and status warn when test_cmd itself runs the whole suite
- status: done
- owner: phase
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issue #8: a test_cmd that runs the whole suite defeats targeted tests even though the guard never sees it (phase runs it).
- summary: A warning when test_cmd is a whole-suite command under test_scope = changed.
- depends: T-170, T-169
- files: src/cmd/lifecycle.rs, src/cmd/status.rs, tests/lifecycle_tests.rs
- read: src/guard/whole_suite.rs
- steps:
  1. With test_scope = changed, when whole_suite_reason(test_cmd) is Some and test_cmd does not mention PHASE_CHANGED_FILES, PHASE_CHANGED_SINCE_LAST_RUN or PHASE_RERUN_STEPS, phase start and phase status print `warning: test_cmd runs the whole suite (<reason>); give it PHASE_CHANGED_FILES to test only the changed code (README)`. A warning only; JSON data `warnings`.
  2. Tests: warned for `cargo test`, not for a script or a test_cmd that uses PHASE_CHANGED_FILES, not with test_scope = all.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase start and phase status warn about a whole-suite test_cmd.
- verify: cargo test --test lifecycle_tests
- attempts: 1
- verified: 2026-12-16
- commit: 355a9b50d5cd0913bf17281bda5f62e056e52250
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-171-claude): done — phase start and phase status warn when test_cmd runs the whole suite under test_scope = changed, unless it names a changed-file variable (also PHASE_CHANGED_SINCE); warning only, JSON data.warnings; tests cover cargo test warned, script and changed-file test_cmd not warned, test_scope = all not warned, status warned; fmt, check and clippy clean; cargo test left to the TEST gate
- note (2026-12-16, phase): stuck — verify failed after done: status_without_start_max_task_id_keeps_the_tasks_of_the_cycle_as_before | test result: FAILED. 53 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.81s | error: test failed, to rerun pass `--test lifecycle_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-172 · phase baseline records the failures of the cycle's start commit
- status: done
- owner: phase-T-172-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: cli
- milestone: T-160
- why: GitHub issue #5: failures already on the target branch block TEST. phase baseline runs test_cmd on the commit the cycle started from and records the failing steps, so the owner can accept them.
- summary: New command phase baseline: run test_cmd at start_sha in a temporary worktree and record the failing steps as a proposed baseline.
- depends: T-162, T-164, T-165
- files: src/cli.rs, src/cmd/mod.rs, src/cmd/baseline.rs, src/state.rs, src/cmd/lifecycle.rs, tests/baseline_tests.rs, tests/cli_parse_tests.rs, tests/state_tests.rs
- read: src/cmd/run.rs, src/worktree_ops.rs, src/steps.rs
- steps:
  1. src/cli.rs: `phase baseline` (record) and `phase baseline accept` (T-173 fills it in; here it may return not-implemented); both take --json. Add them to the tables in tests/cli_parse_tests.rs.
  2. src/state.rs: `baseline: Option<Baseline { sha, at, failed_steps: Vec<String>, step_count, duration_ms, accepted_at: Option<String> }>` (skipped when None). phase start clears it (src/cmd/lifecycle.rs).
  3. src/cmd/baseline.rs record: allowed in CODE and TEST only (it tests the code from before the cycle); needs start_sha and test_cmd. Add a detached worktree at start_sha under <phase_dir>/baseline-worktree (worktree_ops::add_detached), run test_cmd there with the same echo as phase run test, parse the steps, and always remove the worktree (remove_temporary), also on error.
  4. No PHASE-STEP lines: refuse with a config error `test_cmd reports no steps, so a baseline cannot name the failures; print PHASE-STEP lines (README)`. No failed steps: record an empty baseline.
  5. Record it as proposed (accepted_at None) through mutate_locked_with_journal (action baseline_record: sha, failed steps, duration). A new record replaces the earlier one, also an accepted one, which must then be accepted again.
  6. Report: the failing steps; next: `phase baseline accept` (owner) and `todo add` to file each failure.
  7. Tests with a git fixture and a test_cmd printing PHASE-STEP lines: recorded failures, the refusal without steps, the refusal in BUILD, no worktree left behind.
  8. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  9. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase baseline records the failing steps of the start commit as a proposed baseline and leaves no worktree behind.
- verify: cargo test --test baseline_tests --test cli_parse_tests
- verified: 2026-12-16
- commit: 544dfd5a1bba9176265c9401eb07dc27b7c4233d
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): forced set (owner was phase-T-172-antigravity)
- note (2026-12-16, phase-T-172-antigravity): done — Added phase baseline record command, Baseline state field, CLI wiring, and integration tests; cargo fmt and clippy -D warnings pass.

### T-173 · phase baseline accept is owner-only
- status: done
- owner: phase-T-173-claude
- priority: P2 · difficulty: 1 · type: feature · area: guard
- milestone: T-160
- why: GitHub issue #5: the owner accepts the baseline, so an agent cannot hide a failure by adding it to the baseline.
- summary: phase baseline accept needs the owner at a terminal and is refused by the guard for agents.
- depends: T-172
- files: src/cmd/baseline.rs, src/guard/protect.rs, src/owner.rs, tests/baseline_tests.rs, tests/guard_protect_tests.rs
- read: src/accepted.rs (phase config accept as the model)
- steps:
  1. accept: owner::require_owner("baseline accept", "phase baseline accept"); refuse when there is no proposed baseline or it is already accepted; set accepted_at through mutate_locked_with_journal (action baseline_accept). Name the command in the owner.rs module comment.
  2. src/guard/protect.rs: `phase baseline accept` is owner-only like `phase config accept`, also through wrappers (DEC-036); `phase baseline` alone is allowed.
  3. Tests: refused without a terminal with the owner command as fix; the guard refuses `phase baseline accept` and allows `phase baseline`.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Only the owner can accept a baseline.
- verify: cargo test --test baseline_tests --test guard_protect_tests
- verified: 2026-12-16
- commit: 9122e99ac38ba23351ff0149a1f87f081b11bbe1
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-173-claude): done — phase baseline accept is owner-only: require_owner gate, accepted_at set through mutate_locked_with_journal, guard refuses phase baseline accept (wrappers included) and allows phase baseline; unit and integration tests added; fmt and clippy -D warnings pass

### T-174 · phase run test passes when only accepted baseline steps fail
- status: done
- owner: phase
- priority: P2 · difficulty: 2 · type: feature · area: verify
- milestone: T-160
- why: GitHub issue #5: a failure that is in the accepted baseline is reported as already failing before this cycle and does not block; a new failure still blocks.
- summary: phase run test stamps a run whose only failures are accepted baseline steps.
- depends: T-168, T-172
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/state.rs, src/steps.rs
- steps:
  1. When test_cmd exits non-zero, there is an accepted baseline, the run reported steps, at least one step failed and every failed step is in baseline.failed_steps: the run passes. Stamp Pass (keep the real exit code), report `Tests passed except N steps already failing before this cycle: a, b`, and put `baseline_failures` in data and journal.
  2. Otherwise fail as now; when steps were reported, name the new failures (failed steps not in the baseline) in the message.
  3. A proposed baseline that is not accepted never excuses a failure; the message says the owner must run phase baseline accept.
  4. Tests: only baseline failures pass; one new failure fails and is named; unaccepted baseline fails; non-zero exit without step lines fails.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Only accepted baseline failures are excused; new failures still block TEST.
- verify: cargo test --test run_tests
- attempts: 1
- verified: 2026-12-16
- commit: 04a0bc45095c9b587c33cc22a530dc2a5312c131
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-174-antigravity): done — phase run test passes when only accepted baseline steps fail, stamps Pass with real exit code, reports baseline_failures in data and journal, names new failures, and rejects unaccepted baselines; fmt and clippy clean
- note (2026-12-16, phase): stuck — verify failed after done: run_test_passes_rerun_steps_and_changed_since_to_second_run | test result: FAILED. 62 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.04s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-175 · phase status lists the baseline
- status: done
- owner: phase
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-160
- why: GitHub issue #5: phase status lists the baseline failures, so they can be filed as tasks.
- summary: A Baseline block in phase status.
- depends: T-171, T-172
- files: src/cmd/status.rs, tests/lifecycle_tests.rs
- read: src/state.rs
- steps:
  1. Human report: `Baseline at <sha8>: accepted` or `not accepted (owner: phase baseline accept)`, then `N failing steps: a, b, ...` (at most 10 names, then `and N more`). Leave it out when there is no baseline.
  2. Next: `phase baseline accept` (owner) when proposed, and `todo add --title "Fix <step>" ...` as a hint to file the failures. JSON data `baseline`.
  3. Tests: proposed, accepted, none.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase status shows the baseline and whether it is accepted.
- verify: cargo test --test lifecycle_tests
- attempts: 1
- verified: 2026-12-16
- commit: 631e769bee3e7963c8735986bb74d641572fb5d8
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-175-claude): done — phase status shows the baseline: a Baseline line (accepted, or not accepted with the owner command), then N failing steps (ten names, then and N more); next holds phase baseline accept while proposed and one todo add per failing step; JSON data.baseline; tests cover proposed, accepted, none and the ten-name cap; fmt and clippy -D warnings clean; cargo test left to the TEST gate
- note (2026-12-16, phase): stuck — verify failed after done: status_without_start_max_task_id_keeps_the_tasks_of_the_cycle_as_before | test result: FAILED. 53 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.66s | error: test failed, to rerun pass `--test lifecycle_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-176 · Docs: step results, changed files, targeted tests, baseline
- status: done
- owner: phase-T-176-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-160
- why: GitHub issues #5 to #8.
- summary: README, CHANGELOG and the playbooks describe M22.
- depends: T-161, T-166, T-167, T-168, T-169, T-170, T-171, T-173, T-174, T-175, T-191
- files: README.md, CHANGELOG.md, src/assets/orchestrator.md, src/assets/worker.md, AGENTS.md, CLAUDE.md
- read: src/steps.rs, src/cmd/run.rs, src/cmd/baseline.rs, src/guard/whole_suite.rs, src/config.rs
- steps:
  1. README.md: the PHASE-STEP line format; a table of the variables test_cmd gets (PHASE_CHANGED_FILES, _PATH, _TRUNCATED, PHASE_CHANGED_SINCE_LAST_RUN and its pair, PHASE_CHANGED_SINCE, PHASE_RERUN_STEPS); test_scope and max_test_minutes with the other keys; the whole-suite refusal per preset; the baseline workflow (phase baseline, the owner's phase baseline accept, status); add phase baseline accept to the owner-only commands.
  2. CHANGELOG.md, under a new '## Unreleased' section above 0.4.0: 'Fixes #5', '#6', '#7', '#8' entries and the cycle-task fix (T-161).
  3. src/assets/orchestrator.md: run only the tests of the changed files and the code that uses them, never the whole suite as a routine step; run phase baseline early in a cycle when the target branch already fails; read the Runs and Baseline blocks of phase status. src/assets/worker.md: the same testing rule; add phase baseline accept to the owner-only list.
  4. AGENTS.md and CLAUDE.md: add phase baseline accept to the owner-only commands.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The docs describe step results, the changed-file variables, targeted tests and the baseline.
- verify: phase help orchestrator
- verified: 2026-12-16
- commit: 7ae5f2db2615f1c80d89c0bbbddbe2916276352d
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-176-claude): done — Docs updated: README (PHASE-STEP format, test_cmd variables, test_scope and max_test_minutes, whole-suite refusal per preset, baseline workflow, owner-only list), CHANGELOG Unreleased with #5 to #8 and T-161, both playbooks, AGENTS.md and CLAUDE.md; cargo fmt and clippy -D warnings clean; tests not run in CODE

### T-177 · [M23] phase test-changed: deterministic test selection for Rust, Python, JS/TS and Dart/Flutter
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase test-changed runs exactly the tests whose inputs changed since they last passed, chosen by a deterministic function of git file contents and each language's import graph (no LLM, no coverage). Every way a file can reach a test is either resolved exactly or treated as affecting every test of the project, so a needed test is never skipped. Rust, Python, JS/TS and Dart/Flutter are supported.
- why: The owner asked for 100% deterministic test selection with git for the four languages of their projects (after GitHub #8). Decision: DEC-043.
- summary: Deterministic test selection: changed file contents (git) + import graph -> exact test list.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — All 14 tasks landed; tests green, build, live check and hands-on checks on Rust/Python/JS/Dart passed. Follow-ups in M24 (T-193).

### T-178 · Selection engine: file contents, digests, pass store and the fixed rules
- status: done
- owner: phase
- priority: P2 · difficulty: 3 · type: feature · area: select
- milestone: T-177
- why: M23 core. A test needs to run exactly when the content of one of its inputs differs from the last time it passed. Content (git blob ids) instead of history makes the answer deterministic and independent of rebases and reverts.
- summary: The language-independent selection engine.
- files: src/select/mod.rs, src/select/engine.rs, src/select/files.rs, src/select/store.rs, src/lib.rs, tests/select_engine_tests.rs
- read: src/git.rs, src/atomic.rs, src/integrity.rs, src/steps.rs
- steps:
  1. Interface (src/select/mod.rs) used by every stack: `FileUniverse` (repo-relative paths with '/' of `git ls-files -co --exclude-standard`, each with its git blob id: `git ls-files -s` for clean tracked files, `git hash-object --stdin-paths` for modified and untracked ones; deleted files are absent); `enum Deps { Files(BTreeSet<String>), Global }` (Global = depends on every file of its project); `struct TestUnit { id, stack, project_dir, run: RunSpec, deps: Deps }` (id has no whitespace; a space in a path is written %20); `struct Project { dir, stack, units, global_files }`; `trait StackGraph { fn discover(&self, universe: &FileUniverse, root: &Path) -> Result<Vec<Project>, PhaseError> }`; `trait StackRunner { fn run(&self, root: &Path, project: &Project, units: &[&TestUnit], echo: Echo) -> Result<Vec<UnitResult>, PhaseError> }` with `UnitResult { id, passed: bool, seconds }`.
  2. src/select/files.rs: build the FileUniverse with the git commands above (no other source of truth); `is_ignored(path, patterns)` for the ignore list (defaults: `*.md`, plus clean_ignore paths such as TODO.md and DOSSIER/; T-179 adds the config list).
  3. src/select/engine.rs: the inputs of a unit = its Deps (every project file for Global) + the project's global_files + every file in the project dir whose kind no stack knows (not a source file of any stack and not ignored: fixtures, data, assets) + the toolchain line of the stack. `unit_inputs()` returns a sorted map path -> blob id; `digest()` is a SHA-256 over the sorted `path blob` lines and the toolchain line.
  4. src/select/store.rs: the pass store <phase_dir>/test-select/passes.json, written through src/atomic.rs: unit id -> { digest, inputs (path -> blob), at, sha }. A passed unit records its entry; a failed unit removes it.
  5. `select(units, universe, store, all: bool) -> Selection`: a unit is selected when `all`, when it has no pass record (reason `new`), when the toolchain differs (`toolchain changed`), or when its digest differs (`changed: <up to 3 changed input paths>, and N more`). Otherwise it is skipped (`unchanged since it passed at <sha8>`). The function is pure: same inputs, same output, same order (by unit id).
  6. Tests with hand-built projects and a fake universe: unchanged -> skipped; one dep changed -> only units with that dep; Global unit selected on any project file change; a changed unknown-kind file selects every unit of its project; an ignored file selects nothing; a change reverted to the old content selects nothing; a failed unit stays selected; order and reasons are stable.
  7. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  8. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: select() is a pure function of file contents, the pass store and the units, and follows every fixed rule.
- verify: cargo test --test select_engine_tests
- attempts: 1
- verified: 2026-12-16
- commit: 36d600f95d452ad0bb85933cd474bc65981543b7
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-178-claude): done — select module: FileUniverse from git blob ids, StackGraph/StackRunner interface, unit inputs + SHA-256 digest, pass store in <phase_dir>/test-select/passes.json, pure select() with new/toolchain changed/changed/unchanged reasons; tests in tests/select_engine_tests.rs (not run, CODE)
- note (2026-12-16, phase): stuck — verify failed after done: units_of_a_separate_project_are_not_touched | test result: FAILED. 30 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.89s | error: test failed, to rerun pass `--test select_engine_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-179 · phase.toml gets a [test_select] table
- status: done
- owner: phase-T-179-claude
- priority: P2 · difficulty: 1 · type: feature · area: select
- milestone: T-177
- why: M23: projects need to name files that never or always trigger tests and the runner of each stack.
- summary: Config for phase test-changed with its owner rules.
- depends: T-163, T-178
- files: src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs
- read: src/select/mod.rs
- steps:
  1. src/config.rs: `[test_select]` with `ignore` (glob-like path patterns that never trigger tests, added to the defaults), `global` (patterns that trigger every test), `python_runner` (default: `uv run pytest` when uv.lock exists, else `python -m pytest`), `js_runner` (default: detected, see T-187), `dart_integration_tests = false` (include integration_test/), `python_roots` (extra import roots). Accessors on CompiledConfig.
  2. src/accepted.rs: adding an ignore pattern or removing a global pattern is loosening (owner); the opposite is stricter; runner changes and python_roots are neutral; dart_integration_tests true -> false is loosening.
  3. src/cmd/init.rs: a commented [test_select] example with one-line comments.
  4. Tests: parse, defaults, accepted kinds, template still parses.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: [test_select] parses with defaults, its changes are classified, phase init shows it.
- verify: cargo test --test config_tests --test accepted_tests --test init_tests
- verified: 2026-12-16
- commit: 84ca5d81f5b5f8461e234f9d3585832ccea52271
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-179-claude): done — test_select table in phase.toml: ignore, global, python_runner, js_runner, dart_integration_tests, python_roots; accessors on CompiledConfig; accepted kinds; init template example; tests added (test run deferred to TEST); cargo fmt --check and clippy -D warnings pass

### T-180 · Rust import graph for test selection
- status: done
- owner: phase-T-180-antigravity
- priority: P2 · difficulty: 3 · type: feature · area: select
- milestone: T-177
- why: M23: which files each Rust test target can reach, from Cargo metadata and the module tree, without building. Conservative where Rust can reach code without naming its file.
- summary: The Rust StackGraph: test units and their exact file dependencies.
- depends: T-178
- files: src/select/rust.rs, tests/select_rust_tests.rs, src/select/mod.rs
- read: src/select/mod.rs, src/select/engine.rs
- steps:
  1. Discover: every Cargo.toml in the universe that is a workspace root or a package not inside another workspace; `cargo metadata --format-version 1` (run once per workspace, offline: `--offline` and fall back to no flag) gives members, targets (kind, name, src_path, edition) and path dependencies between members.
  2. Units: each `test` target (`rust:<pkg>:test:<name>`), each bin target with tests (`rust:<pkg>:bin:<name>`), doc tests of a lib (`rust:<pkg>:doc`), and lib unit tests per module that has a `#[cfg(test)]` block (`rust:<pkg>:lib:<module::path>`).
  3. Module tree: from each target's src_path follow `mod x;` (x.rs, x/mod.rs, `#[path = "..."]`) and inline `mod x { }`, ignoring comments and string contents. A file's references: every path starting with `crate::`, `super::`, `self::` or `<crate_name>::` anywhere in the code (not only `use`), mapped to the longest matching module file; `include!`, `include_str!`, `include_bytes!` with a literal path add that file.
  4. Deps of a unit = closure over references from its root file(s), plus the crate root (lib.rs/main.rs), plus the lib of every workspace member it depends on (resolved the same way from the names it uses), plus build.rs of each crate involved.
  5. Conservative rules (the unit becomes Global for that crate, or the file becomes a dep of every unit of the crate): an inherent `impl T` whose T is not defined in that file; an `impl Trait for T` where neither Trait nor T is defined in that file; a `#[macro_export]` or `macro_rules!` file (dep of every unit); `include!`-style macros with a non-literal argument, `#[ctor]`, `inventory::`, `linkme` (Global); a file that cannot be parsed (Global). A test that runs a built binary (`CARGO_BIN_EXE_`, `cargo_bin(`) depends on that bin target's whole closure.
  6. global_files: Cargo.toml and Cargo.lock of the workspace, rust-toolchain(.toml), .cargo/config(.toml), every member's Cargo.toml. Toolchain line: `rustc -V`.
  7. Tests with small crates written to a temp dir: a test using `mycrate::a` depends on a.rs and what a.rs references but not on b.rs; super/self paths; #[path]; include_str!; each conservative rule; a binary-running test; a two-member workspace.
  8. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  9. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Each Rust test unit lists exactly the files it can reach, with every unresolvable case treated conservatively.
- verify: cargo test --test select_rust_tests
- verified: 2026-12-16
- commit: 1be063f8539645dca472f33bce2bd1d428bb0cdf
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): forced set (owner was phase-T-180-antigravity)
- note (2026-12-16, phase-T-180-antigravity): done — RustGraph StackGraph in src/select/rust.rs with cargo metadata discovery, module tree and path resolution, conservative rules, bin closures, workspace path deps, and tests in tests/select_rust_tests.rs (clippy clean; tests deferred in CODE)

### T-181 · Rust runner for phase test-changed
- status: done
- owner: phase-T-181-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: select
- milestone: T-177
- why: M23: run the selected Rust units and report each one's result.
- summary: Runs selected Rust units with cargo and reports pass or fail per unit.
- depends: T-180
- files: src/select/rust_run.rs, tests/select_rust_run_tests.rs, src/select/mod.rs
- read: src/select/rust.rs, src/runner.rs, src/steps.rs
- steps:
  1. Build once: `cargo test --no-run` with `-p <pkg>` and `--test`, `--bin`, `--lib` for the selected targets (a build failure fails every selected unit and shows the output).
  2. Run each unit: `cargo test -p <pkg> --test <name>`, `--bin <name>`, `--doc`; a lib module unit runs `cargo test -p <pkg> --lib -- --exact <names>` with its test names taken from `cargo test -p <pkg> --lib -- --list --format terse`, filtered to that module path.
  3. Per unit: passed = exit 0; seconds measured. Print `PHASE-STEP <unit id> ok|failed <seconds>` after each unit (the T-162 format).
  4. Tests with a temp crate: one passing and one failing integration test give the right results; the lib module filter runs only that module's tests.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Selected Rust units run with one build and report a result each.
- verify: cargo test --test select_rust_run_tests
- verified: 2026-12-16
- commit: fd5ac5d68ceff1fe3dbaeb488157465f56870b93
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-181-antigravity): forced claim (files held by T-183)
- note (2026-12-16, phase-T-181-antigravity): done — RustRunner in src/select/rust_run.rs with cargo test --no-run prebuild, per-unit execution (test/bin/doc/lib module filter), PHASE-STEP output, and integration tests in tests/select_rust_run_tests.rs (clippy clean; tests deferred in CODE)

### T-182 · Python import graph for test selection
- status: done
- owner: phase
- priority: P2 · difficulty: 3 · type: feature · area: select
- milestone: T-177
- why: M23: which files each pytest test file can reach, from its imports, conftest files and dotted strings, without running Python.
- summary: The Python StackGraph: test files and their exact file dependencies.
- depends: T-178
- files: src/select/python.rs, tests/select_python_tests.rs, src/select/mod.rs
- read: src/select/mod.rs, src/select/engine.rs
- steps:
  1. Discover projects at pyproject.toml, setup.cfg, setup.py or pytest.ini (outermost wins for nested ones). Test files: pytest's defaults `test_*.py` and `*_test.py`, under `testpaths` when configured ([tool.pytest.ini_options], pytest.ini, setup.cfg, tox.ini). Units `python:<path>`.
  2. Import parser (no Python needed): `import a.b as c`, `from a.b import c, d`, relative `from . import x` / `from ..a import b`, parenthesized and backslash-continued forms, imports inside functions and `if TYPE_CHECKING`; skip comments and string contents. `importlib.import_module("x")` and `__import__("x")` with a literal add x; with a non-literal argument the unit is Global. Dotted string literals that resolve to a local module (as used by `mock.patch("pkg.mod.func")`) add that module.
  3. Resolution: roots = project dir, `src/`, `pythonpath` from the pytest config, and [test_select] python_roots. `a.b` resolves to a/b.py or a/b/__init__.py, plus every `__init__.py` on the way; `from a import c` adds a/c.py when it exists. A name whose top package exists locally but whose module does not resolve makes the unit Global; a name that is not local is a third-party or stdlib import (covered by the lock files in global_files).
  4. Each test file also depends on every conftest.py from its folder up to the project dir (with their imports) and on modules named in `pytest_plugins`. Deps are the closure over imports.
  5. global_files: pyproject.toml, setup.cfg, setup.py, pytest.ini, tox.ini, requirements*.txt, uv.lock, poetry.lock, Pipfile.lock. Toolchain line: the first line of `<python> --version` of the configured runner.
  6. Tests with temp projects: imports of each form, relative imports, src layout, conftest chain, mock.patch strings, non-literal import -> Global, unresolved local -> Global, third-party ignored.
  7. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  8. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Each pytest test file lists exactly the local files it can reach, conservatively.
- verify: cargo test --test select_python_tests
- attempts: 1
- verified: 2026-12-16
- commit: 5c3a866d5e5ef35ae0dca0b009e81cfa61d82109
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): forced set (owner was phase-T-182-antigravity)
- note (2026-12-16, phase-T-182-antigravity): done — PythonGraph StackGraph implementation: project/pytest discovery, static import/conftest/pytest_plugins/dotted-string parser & resolver, global_files & toolchain detection, and integration tests in tests/select_python_tests.rs (clippy clean; tests deferred in CODE)
- note (2026-12-16, phase): stuck — verify failed after done: resolves_relative_imports | test result: FAILED. 9 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.07s | error: test failed, to rerun pass `--test select_python_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-183 · JS/TS import graph for test selection
- status: done
- owner: phase
- priority: P2 · difficulty: 3 · type: feature · area: select
- milestone: T-177
- why: M23: which files each JS/TS test file can reach, from imports, requires, mocks, tsconfig paths and workspace packages, without running Node.
- summary: The JS/TS StackGraph: test files and their exact file dependencies.
- depends: T-178
- files: src/select/js.rs, src/select/jsonc.rs, tests/select_js_tests.rs, src/select/mod.rs
- read: src/select/mod.rs, src/select/engine.rs
- steps:
  1. Discover projects at each package.json outside node_modules; a workspace root (package.json `workspaces` or pnpm-workspace.yaml) and its packages. Test files: `*.test.*` and `*.spec.*` with js, jsx, ts, tsx, mjs, cjs, mts, cts, and files under `__tests__/`. Units `js:<path>`.
  2. Parser (skip comments, strings and template contents except the specifiers): static `import ... from 'x'`, `import 'x'`, `export ... from 'x'`, `require('x')`, `import('x')`, `vi.mock('x')`, `jest.mock('x')`, `import.meta.glob('pattern')` (resolved against the universe). A non-literal require/import makes the unit Global.
  3. Resolution: relative specifiers with the extension list and `/index.*`, a `.js` specifier also tries `.ts`/`.tsx`; tsconfig.json `baseUrl` and `paths` (with `extends`, read as JSONC by src/select/jsonc.rs); package.json `imports` (`#alias`); workspace package names -> that package's files (its `exports`/`main`/`module`/`types` targets and the files they reach). A bare name in dependencies or devDependencies is third-party. If a vite, vitest or jest config file defines `alias`, `moduleNameMapper` or `modulePaths`, any specifier that is neither relative, tsconfig, workspace nor a dependency makes the unit Global. Asset imports (css, svg, json) are deps like any file.
  4. global_files: package.json files of the project and workspace root, lock files (package-lock.json, pnpm-lock.yaml, yarn.lock, bun.lockb), tsconfig*.json, vite/vitest/jest/babel config files, .babelrc, setup files named in those configs when literal (else Global for every unit). Toolchain line: `node --version`.
  5. Tests with temp projects: each import form, index and extension resolution, .js -> .ts, tsconfig paths with extends, #imports, a pnpm workspace package, vi.mock, import.meta.glob, non-literal import -> Global, alias config -> Global for unknown specifiers.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Each JS/TS test file lists exactly the files it can reach, conservatively.
- verify: cargo test --test select_js_tests
- attempts: 1
- verified: 2026-12-16
- commit: 079950216acf7e090c12bcc9c95091f76362eba8
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): forced set (owner was phase-T-183-claude)
- note (2026-12-16, phase-T-183-claude): done — JS/TS import graph: projects per package.json, lexer-based import parser, relative/tsconfig paths+extends/#imports/workspace resolution, mocks, import.meta.glob, Global for non-literal and alias-config unknowns, global files incl. setup files; tests in tests/select_js_tests.rs (not run, CODE)
- note (2026-12-16, phase): stuck — verify failed after done: test_files_are_named_test_or_spec_or_live_in_tests_dirs | test result: FAILED. 26 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s | error: test failed, to rerun pass `--test select_js_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-184 · Dart/Flutter import graph for test selection
- status: done
- owner: phase-T-184-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: select
- milestone: T-177
- why: M23: which files each Dart or Flutter test file can reach, from import, export and part directives and path packages, without running Dart.
- summary: The Dart StackGraph: test files and their exact file dependencies.
- depends: T-178
- files: src/select/dart.rs, tests/select_dart_tests.rs, src/select/mod.rs
- read: src/select/mod.rs, src/select/engine.rs
- steps:
  1. Discover packages at each pubspec.yaml (name, path dependencies, whether it depends on flutter / flutter_test). Test files: `test/**/*_test.dart`; `integration_test/**/*_test.dart` only with [test_select] dart_integration_tests. Units `dart:<path>`.
  2. Parser (skip comments and strings except directive URIs): `import`, `export`, `part`, `part of`, including conditional imports (`if (dart.library.io) 'a.dart'`: every branch is a dep) and `deferred as`.
  3. Resolution: relative URIs; `package:<own name>/x.dart` -> lib/x.dart; `package:<path dependency>/x.dart` -> that package's lib/x.dart; other packages are third-party (pubspec.lock). Literal paths in `matchesGoldenFile('x.png')` add the golden file. Each test also depends on every `flutter_test_config.dart` from its folder up to the package root.
  4. global_files: pubspec.yaml and pubspec.lock of the package and its path dependencies, analysis_options.yaml, l10n.yaml and generated l10n arb files folder when present. Toolchain line: first line of `flutter --version` for Flutter packages, `dart --version` otherwise.
  5. Tests with temp packages: relative and package imports, a path dependency, part/part of, conditional imports, flutter_test_config chain, golden literals, integration_test off/on.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Each Dart test file lists exactly the files it can reach, conservatively.
- verify: cargo test --test select_dart_tests
- verified: 2026-12-16
- commit: 5f7932d40b99135a6d621ac1296f30eb76aa30b0
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): forced set (owner was phase-T-184-antigravity)
- note (2026-12-16, phase-T-184-antigravity): done — Dart/Flutter import graph (pubspec discovery, directive & golden parser, path deps, flutter_test_config chain, global_files, toolchain) and tests; clippy clean (tests deferred in CODE)

### T-185 · phase test-changed command
- status: done
- owner: phase-T-185-claude
- priority: P2 · difficulty: 2 · type: feature · area: select
- milestone: T-177
- why: M23: the command a project puts in test_cmd. It selects with the engine, runs the selected units per stack, records the passes and prints PHASE-STEP lines for phase run test.
- summary: New command phase test-changed with --all, --dry-run and --explain.
- depends: T-179, T-181, T-172, T-192
- files: src/cli.rs, src/cmd/mod.rs, src/cmd/test_changed.rs, src/select/mod.rs, tests/test_changed_tests.rs, tests/cli_parse_tests.rs
- read: src/select/engine.rs, src/select/rust.rs, src/select/rust_run.rs, src/config.rs, src/state.rs
- steps:
  1. src/cli.rs: `phase test-changed [--all] [--dry-run] [--explain <path>...] [--json]`; add it to tests/cli_parse_tests.rs.
  2. src/select/mod.rs: a registry of (StackGraph, StackRunner) pairs; this task registers Rust (T-180, T-181). Python, JS/TS and Dart register in T-186 to T-188.
  3. Run: build the FileUniverse, discover projects of every registered stack, select (T-178), print each selected unit with its reason and the count skipped, run the selected units per project with its runner (streaming output), record each result in the pass store, and print `PHASE-STEP <id> skipped 0` for skipped units. Exit 1 when any unit failed, 0 otherwise; JSON report with selected, skipped and results.
  4. --dry-run prints the selection without running. --explain <path> prints every unit whose inputs contain that path and why. --all selects every unit.
  5. Phase rule: refuse to run tests in CODE (gate_refused naming `phase advance`); --dry-run and --explain are allowed in every phase. With no cycle running everything is allowed.
  6. Tests with a temp Cargo project: first run selects all; second run without changes selects none; editing one module selects only its units; --explain lists them; --dry-run runs nothing; CODE refuses.
  7. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  8. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase test-changed selects, runs and records Rust units, and explains its choices.
- verify: cargo test --test test_changed_tests --test cli_parse_tests
- verified: 2026-12-16
- commit: e8de504d704b1aea869791d5bb2ab66a228f5a89
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-185-claude): forced claim (files held by T-183)
- note (2026-12-16, phase-T-185-claude): done — phase test-changed: registry of stack graph/runner pairs (Rust), selection, per-project runs, pass store, skipped PHASE-STEP lines, --dry-run/--explain/--all, CODE refusal; Report.failed keeps the report and exits 1; clippy -D warnings and fmt pass; tests deferred in CODE

### T-186 · Python runner for phase test-changed
- status: done
- owner: phase-T-186-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: select
- milestone: T-177
- why: M23: run the selected pytest files and report each one's result.
- summary: Runs selected Python test files with pytest and registers the Python stack.
- depends: T-182, T-185
- files: src/select/python_run.rs, src/select/mod.rs, tests/select_python_run_tests.rs
- read: src/select/python.rs, src/runner.rs, src/config.rs
- steps:
  1. Runner: [test_select] python_runner, else `uv run pytest` when uv.lock exists, else `python -m pytest`. Run once per project in its dir with the selected files and `-o junit_family=xunit1 --junitxml=<phase_dir>/test-select/pytest.xml`.
  2. Per test file: passed when every testcase of that file passed or was skipped; pytest exit 5 (no tests collected) counts as passed for those files; a missing or unreadable report fails every selected unit with the output shown.
  3. Print PHASE-STEP lines per unit; register the Python (StackGraph, StackRunner) pair in src/select/mod.rs.
  4. Tests that build the junit XML parsing from fixtures (no Python needed) and one end-to-end test that is skipped when no python is on PATH.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Selected pytest files run in one pytest call per project with a result each.
- verify: cargo test --test select_python_run_tests
- verified: 2026-12-16
- commit: a137abb79059dc3b4a334e920aa77551676d2c6d
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-186-antigravity): forced claim (files held by T-183)
- note (2026-12-16, phase-T-186-antigravity): done — PythonRunner (pytest xunit1 JUnit XML parsing, exit-5 pass handling, missing-report failure, PHASE-STEP output), registered in select::registry, and fixture + optional e2e tests in tests/select_python_run_tests.rs (clippy -D warnings and fmt clean; tests deferred in CODE)

### T-187 · JS/TS runner for phase test-changed
- status: done
- owner: phase-T-187-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: select
- milestone: T-177
- why: M23: run the selected JS/TS test files with vitest or jest and report each one's result.
- summary: Runs selected JS/TS test files and registers the JS/TS stack.
- depends: T-183, T-186
- files: src/select/js_run.rs, src/select/mod.rs, tests/select_js_run_tests.rs
- read: src/select/js.rs, src/runner.rs, src/config.rs
- steps:
  1. Runner: [test_select] js_runner, else vitest when it is in the project's (dev)dependencies, else jest; package manager from the lock file (`pnpm exec`, `yarn`, `bunx`, else `npx`). Run once per project dir: vitest `run <files> --reporter=json --outputFile=<phase_dir>/test-select/js.json`, jest `<files> --json --outputFile=...` (jest with `--runTestsByPath`).
  2. Per test file from the JSON report: passed when its suite passed; a missing report fails every selected unit with the output shown.
  3. Print PHASE-STEP lines; register the JS/TS pair in src/select/mod.rs.
  4. Tests for both report formats from fixtures and one end-to-end test skipped without node on PATH.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Selected JS/TS test files run in one runner call per project with a result each.
- verify: cargo test --test select_js_run_tests
- verified: 2026-12-16
- commit: f49ea2dd4d8fb63258b1075dcc143185aea42775
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-187-antigravity): done — JsRunner (vitest/jest detection, lockfile package manager exec, JSON report parsing, missing-report failure, PHASE-STEP output), registered in select::registry, and fixture + optional node e2e tests in tests/select_js_run_tests.rs (clippy -D warnings and fmt clean; tests deferred in CODE)

### T-188 · Dart/Flutter runner for phase test-changed
- status: done
- owner: phase-T-188-claude
- priority: P2 · difficulty: 2 · type: feature · area: select
- milestone: T-177
- why: M23: run the selected Dart or Flutter test files and report each one's result.
- summary: Runs selected Dart test files and registers the Dart stack.
- depends: T-184, T-187
- files: src/select/dart_run.rs, src/select/mod.rs, tests/select_dart_run_tests.rs
- read: src/select/dart.rs, src/runner.rs
- steps:
  1. Runner per package: `flutter test --reporter json <files>` when the package depends on flutter, else `dart test --reporter json <files>`, in the package dir.
  2. Parse the JSON event stream (suite, testStart, testDone with result and skipped, done): a test file passed when all its tests passed or were skipped; a load error fails that file.
  3. Print PHASE-STEP lines; register the Dart pair in src/select/mod.rs.
  4. Tests for the event parsing from fixtures and one end-to-end test skipped without dart on PATH.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: Selected Dart test files run in one call per package with a result each.
- verify: cargo test --test select_dart_run_tests
- verified: 2026-12-16
- commit: 5db18b6d7ead40bb0ccbc3fa51867ad1dbfb34c3
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-188-claude): done — DartRunner (dart/flutter test --reporter json per package, JSON event stream parsing, load errors fail the file, PHASE-STEP output), registered in select::registry, fixture + optional dart e2e tests; clippy -D warnings and fmt clean (tests deferred in CODE)

### T-189 · Guard: phase test-changed follows the phase rules
- status: done
- owner: phase-T-189-claude
- priority: P2 · difficulty: 1 · type: feature · area: guard
- milestone: T-177
- why: M23: phase test-changed runs tests, so the guard treats it like a test runner; --all is a whole-suite run.
- summary: The guard blocks phase test-changed in CODE and --all in TEST under test_scope = changed.
- depends: T-185, T-170
- files: src/guard/rules.rs, src/guard/whole_suite.rs, tests/guard_rules_tests.rs, tests/guard_whole_suite_tests.rs
- read: src/cmd/test_changed.rs
- steps:
  1. In CODE the guard blocks `phase test-changed` unless it has --dry-run or --explain (the bare-phase allowance in rules.rs must not cover it).
  2. In TEST with test_scope = changed, `phase test-changed --all` is whole-suite (src/guard/whole_suite.rs).
  3. Tests for both, and that --dry-run / --explain pass in CODE.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: phase test-changed is blocked in CODE and --all is refused in TEST under test_scope = changed.
- verify: cargo test --test guard_rules_tests --test guard_whole_suite_tests
- verified: 2026-12-16
- commit: 67a973f02b55b4a18c973320d36e4a33a708a654
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-189-claude): done — phase test-changed follows the phase rules: CODE blocks a test-running run (dry-run, explain, help and version allowed); TEST under test_scope = changed blocks --all with or without presets; tests added in guard_rules_tests and guard_whole_suite_tests, not run here (CODE), cargo check --all-targets and clippy -D warnings pass

### T-190 · Docs: phase test-changed
- status: done
- owner: phase-T-190-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-177
- why: M23.
- summary: README, CHANGELOG and the playbooks describe phase test-changed.
- depends: T-176, T-186, T-187, T-188, T-189
- files: README.md, CHANGELOG.md, src/assets/orchestrator.md, src/assets/worker.md
- read: src/select/mod.rs, src/select/engine.rs, src/cmd/test_changed.rs, src/config.rs
- steps:
  1. README.md: a 'Test selection' section: the rule (a test runs when the content of one of its inputs changed since it last passed), what counts as an input per language, the conservative cases that make a unit depend on everything, global and unknown files, the pass store, --all/--dry-run/--explain, [test_select], and `test_cmd = "phase test-changed"` examples per stack.
  2. CHANGELOG.md: entries under '## Unreleased'.
  3. src/assets/orchestrator.md and worker.md: use phase test-changed (and --explain to see why a test runs) instead of whole-suite commands.
  4. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  5. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run `cargo test` or `todo verify` in CODE.
- accept: The docs describe phase test-changed for all four languages.
- verify: phase help orchestrator
- verified: 2026-12-16
- commit: f4187365adc76f892cfa6737ba904d7f7197b813
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-190-claude): done — Docs: README Test selection section (rule, inputs, per-language graphs, conservative cases, global and unknown files, pass store, flags, [test_select], test_cmd per stack), CHANGELOG Unreleased M23 entries, orchestrator and worker playbooks use phase test-changed and --explain; cargo fmt and clippy -D warnings clean; tests not run in CODE

### T-191 · phase dispatch refuses a task whose worker has not claimed it yet
- status: done
- owner: phase-T-191-claude
- priority: P1 · difficulty: 1 · type: bug · area: dispatch
- milestone: T-160
- why: Found in the M22 cycle: T-171's worker had not run todo claim yet, so phase status still offered 'phase dispatch T-171' and phase dispatch started a second worker under the same todo agent name. dispatch only refuses a claimed task.
- summary: A task with a dispatch record in this cycle and no land is not dispatched again, and phase status stops offering it, unless --again says the earlier worker stopped.
- files: src/cmd/dispatch.rs, src/cli.rs, src/gates.rs, src/assets/orchestrator.md, tests/dispatch_tests.rs, tests/gates_tests.rs, tests/cli_parse_tests.rs
- read: src/state.rs, DOSSIER/decisions/DEC-016-mixed-claude-code-and-antigravity-workers-per-todo-level-started-only-through-phase-dispatch.md
- steps:
  1. src/cmd/dispatch.rs: before launching, refuse (gate_refused) an open task that has a DispatchRecord in this cycle and no LandRecord: '<id> was dispatched at <time> as <agent> and has not claimed it yet; wait for that worker, or run phase dispatch <id> --again if it stopped'. Fix: todo show <id>.
  2. src/cli.rs: add --again to phase dispatch; with it the check above is skipped (the earlier worker stopped or gave the task back). Add it to tests/cli_parse_tests.rs.
  3. src/gates.rs: for an open in-scope task with such a dispatch record, the blocker says it waits for its dispatched worker and the fix is 'todo show <id>' instead of 'phase dispatch <id>'.
  4. src/assets/orchestrator.md: one line: dispatch only what phase status offers; use --again only after the earlier worker stopped.
  5. Tests: second dispatch refused; --again allowed; a task whose dispatched worker landed is not affected; the gate fix text.
  6. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  7. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run cargo test or todo verify in CODE.
- accept: A task dispatched in this cycle is not dispatched again before it lands unless --again is given; phase status does not offer it.
- verify: cargo test --test dispatch_tests --test gates_tests --test cli_parse_tests
- verified: 2026-12-16
- commit: 247a3ff856c043786c3721cff47279b528b78c70
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-191-claude): done — dispatch refuses an open task its worker has not claimed (--again overrides); gate blocker says it waits for the worker; tests added, fmt and clippy clean

### T-192 · Engine: other languages' files and files outside the project are inputs
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: bug · area: select
- milestone: T-177
- why: Found while reviewing T-184 (DEC-043 requires that a needed test is never skipped): project_inputs takes only files inside the project folder and drops source files of every stack, so a Dart test that calls Rust through FFI, or a Python test that runs a Rust binary, is not rerun when the Rust code changes.
- summary: A unit's inputs include every non-ignored file of the repository except its own stack's source files inside its own project; [test_select] separate lets the owner declare independent folders.
- files: src/select/engine.rs, src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/select_engine_tests.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs, tests/select_python_tests.rs
- read: src/select/mod.rs, src/select/files.rs, DOSSIER/decisions/DEC-043-deterministic-test-selection-content-of-the-import.md
- steps:
  1. src/select/engine.rs project_inputs: the project inputs are its global_files plus every non-ignored file of the whole universe except the source files of the project's own stack (Stack::source_extensions) that lie inside the project dir; those are resolved by the stack graph and enter only through Deps. Source files of other stacks, and files outside the project dir, are inputs. Deps::Global keeps meaning every file of the project dir (unchanged).
  2. src/config.rs: [test_select] separate = ["<folder>/", ...] (repository-relative folders). For a project inside a listed folder, files outside that folder are not project inputs; for a project outside it, files inside it are not project inputs (graph Deps and global_files always stay). select() takes the list next to ignore. Accessor on CompiledConfig; an empty or absolute entry is a config error.
  3. src/accepted.rs: adding a separate folder is loosening (owner), removing one is stricter. src/cmd/init.rs: a commented example line in the [test_select] block with a one-line comment.
  4. Tests: a .rs change selects every unit of a Dart project in the same repo; a file outside the project dir selects its units; the project's own unreached source file still selects nothing; a separate folder stops both directions; config parse and accepted kinds; template still parses.
  5. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  6. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command; DEC-037). Never run cargo test or todo verify in CODE.
- accept: A change to another language's file or to a file outside the project selects the project's units unless the owner declared the folders separate.
- verify: cargo test --test select_engine_tests --test config_tests --test accepted_tests --test init_tests
- attempts: 1
- verified: 2026-12-16
- commit: 259b04154d9a130f129226079d1b0f11a0457d58
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): forced set (owner was phase-T-192-claude)
- note (2026-12-16, phase-T-192-claude): done — project_inputs takes other stacks' sources and files outside the project; [test_select] separate; accepted + init updated
- note (2026-12-16, phase): stuck — verify failed after done: units_of_a_separate_project_are_not_touched | test result: FAILED. 30 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.79s | error: test failed, to rerun pass `--test select_engine_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-193 · [M24] phase test-changed follow-ups from the M23 live test
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase test-changed reselects a unit only when a real input changed: files a test run generates itself do not count, a failed unit says it failed, and phase's own test fixtures no longer leak fake PHASE-STEP lines into the outer phase run test.
- why: Found in the M23 LIVE_TEST hands-on checks on scratch Python, JS/TS and Dart repos and on the phase repo.
- summary: Three test-changed fixes found in the M23 live test.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): done — T-194..T-196 landed; tests green with no leaked PHASE-STEP lines; build, live check and a hands-on Python check passed.

### T-194 · Selection: __pycache__ files are never inputs
- status: done
- owner: phase-T-194-claude
- priority: P1 · difficulty: 1 · type: bug · area: select
- milestone: T-193
- why: M23 live test: in a Python repo without __pycache__ in .gitignore, every run recompiles the edited module, the new .pyc files are unknown-kind inputs of every unit, so the next run selects all units again. Python never imports a __pycache__ .pyc without its source (PEP 3147), so the source is the real input and excluding them is exact.
- summary: Compiled Python caches no longer make every test run again.
- files: src/select/files.rs, tests/select_engine_tests.rs
- read: src/select/engine.rs
- steps:
  1. src/select/files.rs FileUniverse::from_git: skip every listed path that has a path segment equal to __pycache__ (split on '/'), next to the existing nested-repository skip, with a comment naming PEP 3147.
  2. Add a unit test in src/select/files.rs or tests/select_engine_tests.rs: a temp git repo with pkg/a.py and an untracked pkg/__pycache__/a.cpython-313.pyc; the universe lists pkg/a.py and not the .pyc.
  3. Run cargo fmt and cargo clippy --all-targets -- -D warnings (cargo test is blocked in CODE).
  4. Commit only the listed files with a message starting with the task ID, then finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command).
- accept: A file under any __pycache__ directory is never a test input.
- verify: cargo test --test select_engine_tests --lib select::files
- verified: 2026-12-16
- commit: 777c3b1d6c2a0dd28a45c4a78b10d29f9b18ab16
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-194-claude): done — Skip __pycache__ path segments in FileUniverse::from_git (PEP 3147), with a unit test on a temp git repo; cargo fmt and clippy --all-targets -D warnings pass; the test runs in TEST.

### T-195 · test-changed: a unit that failed says it failed, not new
- status: done
- owner: phase-T-195-antigravity
- priority: P2 · difficulty: 2 · type: bug · area: select
- milestone: T-193
- why: M23 live test: after a JS unit failed, the next dry run listed it as '(new)', because a failed result removes the pass record and decide() then cannot tell a failed unit from a new one.
- summary: A unit that failed last time is listed as 'failed last run' instead of 'new'.
- files: src/select/store.rs, src/select/engine.rs, tests/select_engine_tests.rs, tests/test_changed_tests.rs
- read: src/cmd/test_changed.rs
- steps:
  1. src/select/store.rs: PassStore also keeps the ids of units whose last result was a failure (a serde-default field, so old passes.json files still load). record_result(passed=false) removes the pass record and adds the id; passed=true removes the id.
  2. src/select/engine.rs: a Reason::Failed shown as 'failed last run'; decide() returns it when there is no pass record and the id is in the failed set (--all still wins).
  3. Tests: a failed unit is selected with reason 'failed last run'; after it passes it is unchanged; an old passes.json without the new field loads.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say.
- accept: A unit whose last run failed is listed as 'failed last run'.
- verify: cargo test --test select_engine_tests --test test_changed_tests
- verified: 2026-12-16
- commit: bc479f21e87474baff1a4e145840c9d867403d02
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-195-antigravity): forced claim (files held by T-194, T-196)
- note (2026-12-16, phase-T-195-antigravity): done — Track failed units in PassStore and show Reason::Failed as 'failed last run'

### T-196 · Tests: in-process phase commands do not echo fixture output past the test capture
- status: done
- owner: phase-T-196-claude
- priority: P2 · difficulty: 2 · type: bug · area: cli
- milestone: T-193
- why: M23 TEST/LIVE_TEST: tests that run phase run test, phase baseline or phase test-changed in-process echo the fixture command's output straight to the process stdout/stderr, which libtest does not capture. The outer phase run test parsed those lines and reported fake failed steps (integration, api) and fake units (rust:demo:test:a_test), which would also feed PHASE_RERUN_STEPS and a baseline.
- summary: phase's own tests stop printing fake PHASE-STEP lines that the outer phase run test then counts as real steps.
- files: src/cmd/mod.rs, src/main.rs, src/cmd/run.rs, src/cmd/baseline.rs, src/cmd/finish.rs, src/cmd/test_changed.rs, tests/accepted_tests.rs, tests/agents_completions_tests.rs, tests/baseline_tests.rs, tests/finish_tests.rs, tests/init_tests.rs, tests/land_tests.rs, tests/next_help_tests.rs, tests/run_tests.rs, tests/skill_tests.rs, tests/test_changed_tests.rs
- read: src/runner.rs
- steps:
  1. src/cmd/mod.rs: Ctx gets a field 'quiet: bool' (doc: run commands silently, for in-process callers such as tests); the CLI builds it with false (find where Ctx is built, src/main.rs or src/cmd/mod.rs).
  2. Every place that picks Echo from ctx.json (src/cmd/run.rs run_options, src/cmd/baseline.rs, src/cmd/finish.rs, src/cmd/test_changed.rs) uses Echo::Silent when ctx.quiet; the captured output is still parsed as before.
  3. Every Ctx built in tests/ sets quiet: true.
  4. Add one test in tests/run_tests.rs: with quiet: true, a test_cmd that prints a PHASE-STEP line still records the step in the report (the output is captured, only not echoed).
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say.
- accept: A full phase run test of the phase repo reports no step names that come from test fixtures.
- verify: cargo test --test run_tests --test baseline_tests --test test_changed_tests
- verified: 2026-12-16
- commit: bc41a8ae13a63a31f45359d9392235b717e5a773
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-196-claude): done — Ctx.quiet added; in-process commands echo silently, tests set quiet: true, one new run test

### T-197 · [M25] Traced test selection: a test reruns when anything it observed changed
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: On Windows, phase test-changed selects a unit by what its last passing run actually observed: every file its whole process tree opened (child processes too), every folder it listed, every missing path it looked up, its compile-time inputs, its environment and its toolchain. A test that runs other programs (ruff, pyright, python -m) or reads files by computed paths can no longer be skipped. Without a working tracer (other systems for now, or tracer = off) every unit runs; there is no static-only guess.
- why: phase test-changed missed tests/test_ruff_baseline.py in MusicDownloader (FND-026): the import graph cannot see files a test reaches without importing them. The owner chose option 2 on 2026-12-16: record the files each test opens. MSBuild FileTracker misses folder listings and missing-file lookups (FND-027), so Windows gets its own tracer.
- summary: Select tests by the files they really opened last time (process tree tracing), not by guessing from imports.
- commit: 3b4e062
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): done

### T-198 · Trace model: what a unit observed, and the digest of each observation
- status: done
- owner: phase-T-198-claude
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25 base: every tracer (Linux, Windows) produces a TraceLog; the engine compares the digests this task defines.
- summary: The data a traced run produces (files opened, written, folders listed, missing paths looked up) and how each is fingerprinted.
- files: src/select/trace.rs, src/select/mod.rs, tests/select_trace_tests.rs
- read: src/select/files.rs, src/select/engine.rs, DOSSIER/findings
- steps:
  1. src/select/trace.rs: TraceLog { opened, written, listed, absent: BTreeSet<String>, untraceable: Option<String> } plus a merge for several processes. Raw paths are absolute OS paths as a tracer reports them.
  2. normalize(log, repo_root, universe): paths inside the repo become repo-relative with '/' (on Windows compare case-insensitively and take the casing the universe lists; strip \\?\ prefixes); paths outside the repo stay absolute with an 'abs:' prefix; drop paths under the system temp dir and under the git common dir; map __pycache__/NAME.cpython-XY.pyc (and .opt-N.pyc) to the source NAME.py in the parent folder (PEP 3147); drop '__pycache__' entries.
  3. Observations: Read(path), Listed(dir), Absent(path), Written(path). A path both opened and written is one Written observation.
  4. digest(observation): a repo file -> its git blob id from the universe (an absent repo file -> 'absent'); a file outside the repo -> 'len:<bytes>:mtime:<ns>' or 'absent'; a listed folder -> sha256 of the sorted entry names, without '__pycache__' and without entries git ignores when the folder is inside the repo; Absent(path) -> 'absent' while it is still missing, else the digest of what is there now. Written paths are digested after the run, everything else before it (the caller passes when).
  5. Env digest: sha256 of the sorted NAME=VALUE pairs a unit ran with, without the PHASE_* run variables.
  6. Add 'pub mod trace;' in src/select/mod.rs. Tests for each normalization and digest rule.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: A TraceLog normalizes into repo-relative observations and every observation has a defined digest.
- verify: cargo test --test select_trace_tests
- verified: 2026-12-17
- commit: 48b021be00a4b232dd024a0d3d349a90430797ab
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-198-claude): done — src/select/trace.rs: TraceLog + merge, Normalizer/normalize (repo-relative, abs:, temp/git dropped, Windows casing, \\?\ stripped, PEP 3147 pyc -> source), Observation kinds, digest/digest_all (blob, len:mtime, listing sha256 without ignored/__pycache__, absent), env_digest; 27 tests in tests/select_trace_tests.rs

### T-199 · Pass store v2 and selection over traced observations
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25: the selection rule changes from 'import graph inputs' to 'what the last passing run observed', so tests reaching files without importing them are never skipped.
- summary: A unit is skipped only when every file, folder and missing path it observed last time is unchanged.
- depends: T-198
- files: src/select/store.rs, src/select/engine.rs, tests/select_engine_tests.rs, tests/test_changed_tests.rs
- read: src/select/trace.rs, src/cmd/test_changed.rs
- steps:
  1. src/select/store.rs: STORE_VERSION 2. A PassRecord holds the traced observations with their digests, the env digest, the toolchain line and the static dependency digest. A version-1 file loads as empty (every unit runs once). Keep the failed set (T-195).
  2. src/select/engine.rs decide(): Unchanged only when the toolchain line, the env digest and the static dependencies are equal and every recorded observation has the same digest now (recompute with trace.rs; outside-repo files are stat-ed). Otherwise Changed naming the first paths that differ.
  3. With a traced record, the static graph adds only its resolved files: Deps::Global and the cross-language/unknown-file project inputs (project_inputs) no longer apply, because the trace saw what the test really read. Units without a traced record keep today's rules.
  4. Trace validity (a broken tracer must never cause a skip): before a pass is recorded as traced, its trace must contain the unit's own test file as opened (Python, JS/TS, Dart) or the unit's test executable (Rust: an exec or P line naming it); otherwise record it untraceable with 'the trace does not contain the unit itself'.
  5. A record whose trace is untraceable never counts as unchanged: Reason::Untraceable shown as 'always runs: <reason>'.
  6. Tests: a changed read file, a changed listed folder (file added), a missing path that now exists, a changed outside-repo file, a changed env, an untraceable record and a trace without the unit's own file each select the unit; nothing changed skips it; a v1 store selects everything.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: Selection compares the observations of the last passing run; untraceable units always run.
- verify: cargo test --test select_engine_tests --test test_changed_tests
- attempts: 1
- verified: 2026-12-17
- commit: 34371cc750b03b041b36737a317ec891b4bb847b
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-199-antigravity): done — Pass store v2 (STORE_VERSION=2, TracedPass, TracedPassInput, v1 loads empty), traced selection in engine.rs (select_traced, TraceContext, static_deps, trace_contains_unit, Reason::Untraceable and Reason::EnvChanged), and tests in select_engine_tests.rs and test_changed_tests.rs; cargo fmt and clippy clean.
- note (2026-12-17, phase): stuck — verify failed after done: trace_without_units_own_file_or_executable_is_recorded_untraceable | test result: FAILED. 42 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.93s | error: test failed, to rerun pass `--test select_engine_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-200 · Tracer interface, tracer config and the no-tracer fallback
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature · area: select
- milestone: T-197
- why: M25: selection may skip a unit only when its run was traced; without a tracer it must not fall back to a static guess.
- summary: One interface for the Linux and Windows tracers; with no tracer every unit runs and phase says why.
- depends: T-198
- files: src/select/trace.rs, src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/config_tests.rs, tests/init_tests.rs
- read: src/runner.rs, src/select/mod.rs
- steps:
  1. src/select/trace.rs: trait Tracer { fn check(&self) -> Result<(), String>; fn run(&self, command: &str, options: &RunOptions, log_dir: &Path) -> Result<(RunOutcome, TraceLog), PhaseError>; } and fn tracer() -> Box<dyn Tracer> choosing the Windows tracer on Windows, else a NoTracer whose check fails with 'no tracer on this system yet (phase traces on Windows)'. Until T-202 lands the Windows tracer is a stub whose check fails with 'not built yet'. Every platform must still compile (cargo check on Linux stays green for the musl release).
  2. src/config.rs: [test_select] tracer = "auto" (default) or "off" and jobs = <n> (default 1, at least 1); validate both; keep them in the accepted copy (src/accepted.rs) like the other [test_select] keys; list them commented in the phase init template (src/cmd/init.rs) above the table headers.
  3. Tests for parsing, defaults, validation and the init template.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: phase has one tracer interface and the tracer and jobs settings.
- verify: cargo test --test config_tests --test init_tests --test select_trace_tests
- attempts: 1
- verified: 2026-12-17
- commit: 84169d3ccbae016a96c633240443345f9d25a3ec
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-200-claude): done — Tracer trait, NoTracer and stub WindowsTracer, [test_select] tracer/jobs with validation, accepted-copy diff and init template
- note (2026-12-17, phase): stuck — verify failed after done: rendered_file_documents_tracer_and_jobs_commented | test result: FAILED. 20 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.22s | error: test failed, to rerun pass `--test init_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-201 · Linux tracer: our own ptrace + seccomp tracer, no strace
- status: dropped
- owner: —
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25 option B (owner, 2026-12-16): our own tracer instead of strace. ptrace follows every child process (ruff, git, esbuild) and sees failed lookups and folder listings; a seccomp filter makes only the file calls stop, so the test runs at near full speed.
- summary: On Linux, phase traces each test with its own small tracer built in Rust: only file system calls pause the test, every child process is followed, nothing to install.
- depends: T-200
- files: src/select/trace_linux.rs, src/select/trace.rs, src/select/mod.rs, tests/select_trace_linux_tests.rs
- read: src/runner.rs, src/select/trace.rs
- steps:
  1. src/select/trace_linux.rs (cfg(target_os = "linux"), libc only, no new crate): run() forks; the child calls PTRACE_TRACEME, installs a seccomp-bpf filter that returns SECCOMP_RET_TRACE for open, openat, openat2, creat, stat, lstat, newfstatat, statx, access, faccessat, faccessat2, readlink, readlinkat, getdents64, execve, execveat, chdir, fchdir and SECCOMP_RET_ALLOW for everything else, then execs 'sh -c <command>' with the RunOptions env and cwd.
  2. The tracer loop uses PTRACE_O_TRACESECCOMP, TRACEFORK, TRACEVFORK, TRACECLONE, TRACEEXEC and EXITKILL; at each seccomp stop read the path argument with process_vm_readv (fall back to PTRACE_PEEKDATA), let the call run to its syscall-exit stop to read the result, and keep a per-pid cwd (inherited on fork/clone) to resolve relative and dirfd paths (/proc/<pid>/fd/<n> for dirfds and getdents64 fds).
  3. Classify as T-198 defines: open with write/create/truncate flags -> written; other successful file calls -> opened; ENOENT or ENOTDIR -> absent; getdents64 -> listed. Deduplicate per run in a HashSet so a path is stored once.
  4. Fail safe: the tracer never changes a call (no register or result edits); stdout/stderr pass through as with runner::run_shell; if ptrace or seccomp setup fails (for example in a container that forbids ptrace) check() reports it and the caller runs every unit; any tracer-internal error marks the TraceLog untraceable with the reason, so the unit is never skipped on a broken trace.
  5. Wire it into tracer() from T-200 on Linux.
  6. tests/select_trace_linux_tests.rs (cfg linux): a traced 'cat a.txt; ls d; test -e missing; sh -c "cat b.txt"; echo x > out.txt' reports a.txt and b.txt opened, d listed, missing absent, out.txt written; a relative path after cd is resolved; the exit code is passed through.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings, and cargo clippy --target x86_64-unknown-linux-gnu if that target is installed (else say so in the report); commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: On Linux phase traces the whole process tree with its own tracer, with nothing to install.
- verify: cargo test --test select_trace_linux_tests
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, claude-opus-5.5): dropped — Owner, 2026-12-16: phase targets Windows only for now (one Windows laptop). On Linux phase test-changed has no tracer and runs every unit (T-200 fallback); reopen this task to add a Linux tracer later.

### T-202 · Windows tracer: Detours build, embedded DLL and launcher
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25: Windows needs its own tracer because MSBuild FileTracker misses folder listings and missing-file lookups (FND-027). Detours is the hooking library BuildXL uses; it is MIT licensed.
- summary: phase builds and embeds a small Windows tracing DLL (Microsoft Detours, MIT) and a launcher that starts a command with it.
- depends: T-200
- files: Cargo.toml,Cargo.lock,build.rs,tracer/windows/detours/,tracer/windows/hook.cpp,tracer/windows/launch.cpp,src/select/trace_windows.rs,src/select/trace.rs,src/select/mod.rs,tests/select_trace_windows_tests.rs
- read: src/runner.rs, src/select/trace.rs
- steps:
  1. Vendor Microsoft Detours v4.0.1 (https://github.com/microsoft/Detours, tag v4.0.1) into tracer/windows/detours/: src/*.cpp, src/*.h and LICENSE.md unchanged, plus a README line naming the source and tag.
  2. build.rs: only when CARGO_CFG_TARGET_OS is windows and the target env is msvc, compile Detours and tracer/windows/hook.cpp into phase_trace64.dll, and also into phase_trace32.dll for 32-bit child processes (cc crate with the x86 MSVC toolchain; if the x86 toolchain is missing, build only the 64-bit DLL and print a cargo:warning), and tracer/windows/launch.cpp into phase_trace_launch.exe; put them into OUT_DIR; rerun-if-changed on tracer/. Other targets build nothing (the Linux musl release must still build).
  3. hook.cpp (first version): DllMain writes 'P <pid> <parent pid> <exe path>' first, then hooks NtCreateFile and appends 'O <full path>' for each successful open to <log dir>/<pid>.log (log dir from PHASE_TRACE_DIR). Export ordinal 1 as Detours requires. Launch-time injection only (DetourCreateProcessWithDllEx edits the import table of a suspended process; no remote threads), which is the method build systems use and the least likely to trouble antivirus software.
  4. launch.cpp: 'phase_trace_launch.exe <dll64> <dll32> <log dir> <command line>' sets PHASE_TRACE_DIR, starts the command with DetourCreateProcessWithDllsExW, writes 'C <child pid>' to <log dir>/launch.log, waits, and exits with its exit code; on an injection failure it writes 'U <reason>' and still runs the command.
  5. src/select/trace_windows.rs (cfg windows): embed the files with include_bytes!(concat!(env!("OUT_DIR"), ...)), extract them once to <phase_dir>/tracer/<sha256-prefix>/ (atomic write), check() fails when extraction fails; run() wraps the command as 'phase_trace_launch.exe <dll64> <dll32> <log dir> cmd.exe /d /s /c "<command>"' through runner::run_shell and parses the .log files into a TraceLog (P, C and O lines for now).
  6. tests/select_trace_windows_tests.rs (cfg windows): a traced 'type a.txt' reports a.txt as opened and has a P line for cmd.exe.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: On Windows phase starts a command with its own tracing DLL and reads back the files it opened.
- verify: cargo test --test select_trace_windows_tests
- attempts: 1
- verified: 2026-12-17
- commit: 2bc6450db381a8b2901f337d868f50d89ac7c8ad
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): forced set (owner was phase-T-202-antigravity)
- note (2026-12-17, phase-T-202-antigravity): done — Vendored Detours v4.0.1, added MSVC build.rs for x64/x86 hook DLLs and launcher, implemented WindowsTracer and Windows integration tests
- note (2026-12-17, phase): stuck — verify failed after done: traced_command_line_reports_open_list_absent_child_and_write | test result: FAILED. 11 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.26s | error: test failed, to rerun pass `--test select_trace_windows_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-203 · Windows tracer: every file access, listing and lookup, in every child process
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25: a complete selection needs what FileTracker misses (FND-027): folder listings and lookups of missing files, in the whole process tree (the ruff case, FND-026).
- summary: The Windows tracing DLL also records writes, failed lookups, attribute checks and folder listings, and follows every child process.
- depends: T-202
- files: tracer/windows/hook.cpp, tracer/windows/launch.cpp, src/select/trace_windows.rs, tests/select_trace_windows_tests.rs
- read: tracer/windows/detours, src/select/trace.rs
- steps:
  1. hook.cpp: hook NtCreateFile and NtOpenFile (log 'O' for a read-only success, 'W' when the access mask asks for write/append/delete or the disposition creates or overwrites, 'A' for STATUS_OBJECT_NAME_NOT_FOUND or STATUS_OBJECT_PATH_NOT_FOUND), NtQueryAttributesFile and NtQueryFullAttributesFile ('O' on success, 'A' on not found), NtQueryDirectoryFile and NtQueryDirectoryFileEx ('L' with the folder path from GetFinalPathNameByHandleW, once per handle), and CreateProcessInternalW so every child starts with the DLL of its bitness (DetourCreateProcessWithDllsExW semantics); log 'C <child pid>' for each child and 'U <reason>' when a child cannot get the DLL.
  2. Fail safe and fast: every hook calls the original first and returns its result unchanged, saving and restoring GetLastError and the NTSTATUS; a thread-local re-entry flag keeps logging from tracing itself; each process keeps a hash set and logs a path once per kind; lines go to a per-process buffer written with WriteFile when it fills, every 200 ms from a timer thread, and at DLL_PROCESS_DETACH; if a log write fails, the next line written is 'U log write failed'.
  3. Paths: turn NT paths (\\??\, \\Device\\HarddiskVolumeN) into drive paths with QueryDosDeviceW, resolve paths relative to a RootDirectory handle, skip named pipes, consoles and devices.
  4. src/select/trace_windows.rs: parse P, C, O, W, A, L and U lines into the TraceLog; every C pid must have its own P line, else the TraceLog is untraceable ('child <pid> was not traced').
  5. tests/select_trace_windows_tests.rs: one traced command line 'type a.txt & dir /b d & if exist missing.txt echo x & cmd /c type b.txt & echo x> out.txt' reports a.txt and b.txt opened, d listed, missing.txt absent and out.txt written, with P lines for both cmd.exe processes; a traced Python one-liner (skip when python is missing) that runs a subprocess reading c.txt reports c.txt; a traced loop that opens the same file 10000 times logs it once.
  6. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: On Windows a traced run reports files opened, written, listed and looked up by the whole process tree, and marks children it could not follow.
- verify: cargo test --test select_trace_windows_tests
- attempts: 1
- verified: 2026-12-17
- commit: 2f5bfe67bfa94ffc4cff8820f1d7928410d961de
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-203-antigravity): done — Implemented full Windows tracer hooks, NT path resolution, buffered deduped logging, W/A/L log parsing, and integration tests
- note (2026-12-17, phase): stuck — verify failed after done: traced_command_line_reports_open_list_absent_child_and_write | test result: FAILED. 11 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.70s | error: test failed, to rerun pass `--test select_trace_windows_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-204 · test-changed runs each unit traced, one process tree per unit; Python and JS/TS
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25: a trace can only be attributed to one unit when that unit runs alone in its process tree.
- summary: Each selected test file runs on its own under the tracer, so what it read is known per test; Python and JS/TS runners first.
- depends: T-199,T-200
- files: src/select/mod.rs, src/select/python_run.rs, src/select/js_run.rs, src/cmd/test_changed.rs, tests/select_python_run_tests.rs, tests/select_js_run_tests.rs, tests/test_changed_tests.rs
- read: src/select/trace.rs, src/select/engine.rs, src/select/store.rs
- steps:
  1. src/select/mod.rs: StackRunner gets fn unit_command(&self, root, project, unit) -> Result<UnitCommand, PhaseError> (command line, cwd, report file) and fn unit_result(&self, unit, outcome, report) -> UnitResult; keep run() for tracer = off.
  2. python_run.rs: one pytest run per test file (same base command as today, its own junit file); js_run.rs: one vitest/jest run per test file (same base command, its own JSON report).
  3. src/cmd/test_changed.rs: when the tracer check passes and tracer is not off, run every selected unit through Tracer::run with its own log dir under <phase_dir>/test-select/trace/<n>/, up to [test_select] jobs at a time (default 1), echo its output, normalize its TraceLog, digest the observations (written ones after the run) and record a pass (T-199) or a failure. When the check fails or tracer = off, select every unit, run them as today and print 'warning: no tracer (<reason>): every unit runs'.
  4. Tests with a fake tracer (a Tracer impl in the test that returns a fixed TraceLog): one run per unit, the recorded observations, jobs = 2 runs two at a time, the no-tracer warning.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: Every selected Python and JS/TS unit runs alone under the tracer and its observations are recorded.
- verify: cargo test --test test_changed_tests --test select_python_run_tests --test select_js_run_tests
- attempts: 1
- verified: 2026-12-17
- commit: 7d46702d7fdedcd557c15dfbf8ce4127e67c901e
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-204-claude): forced claim (files held by T-202)
- note (2026-12-17, phase-T-204-claude): done — StackRunner::unit_command/unit_result; Python and JS/TS run one test file per traced run; test-changed traces each unit (jobs at a time), records traced passes, no-tracer warning runs every unit; Rust/Dart run untraced and always run until T-205/T-206. Verify deferred to TEST.
- note (2026-12-17, phase): stuck — verify failed after done: units_of_a_stack_that_cannot_run_alone_always_run_under_the_tracer | test result: FAILED. 28 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.00s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-205 · Rust units run traced per test binary, with the compiler's dep-info as inputs
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25: a compiled test binary reads no source files when it runs; rustc's dep-info names exactly the files (include_str! too) compiled into it.
- summary: Rust tests are built once, then each test binary runs under the tracer; the source files rustc compiled into it count as its inputs.
- depends: T-204
- files: src/select/rust_run.rs, src/select/rust.rs, src/cmd/test_changed.rs, tests/select_rust_run_tests.rs
- read: src/select/mod.rs, src/select/trace.rs
- steps:
  1. rust_run.rs: build the selected targets once, untraced, with 'cargo test --no-run --message-format=json' (same package and target flags as today) and read each test executable path from the compiler-artifact messages.
  2. unit_command: run that executable directly (lib units with their module filter, as today's filter does) from the package dir.
  3. Read the dep-info file next to the executable (<target>/deps/<name>-<hash>.d) and add every source it lists as a Read observation of the unit (paths made repo-relative by trace.rs), plus Cargo.lock and the package Cargo.toml.
  4. Tests with a temp cargo project: the executable paths and dep-info files are found; a unit's observations contain its source files and an include_str! file.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: Each Rust test binary runs under the tracer and its compiled sources are inputs.
- verify: cargo test --test select_rust_run_tests
- attempts: 2
- verified: 2026-12-17
- commit: fac6e78ce087ca131129a34aaca10db02254eeb7
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): Orchestrator, from T-198: trace.rs digests a git-ignored repo file outside the universe by len/mtime, so build outputs under target/ that a test binary opens would change after every build. Exclude target/ (the cargo target dir) outputs from the observations, or the unit always reruns; the dep-info sources are its inputs instead.
- note (2026-12-17, phase-T-205-claude): stuck — land conflict: src/cmd/test_changed.rs (commit 9d18faa on reynanTandoyo/t-205; main changed test_changed.rs since 7d46702)
- note (2026-12-17, phase-T-205-claude): unblocked
- note (2026-12-17, phase-T-205-claude): done — Rust units run their test executables traced; rustc dep-info of the executable and its local crates, Cargo.toml files and Cargo.lock are inputs (orchestrator resolved the use-line conflict with T-207)
- note (2026-12-17, phase): stuck — verify failed after done: traced_build_finds_executables_and_dep_info | test result: FAILED. 12 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 11.14s | error: test failed, to rerun pass `--test select_rust_run_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-206 · Dart/Flutter units run traced, one test file per run
- status: done
- owner: phase-T-206-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: select
- milestone: T-197
- why: M25: per-unit traces for the Dart/Flutter stack, like Python and JS/TS.
- summary: Each Dart or Flutter test file runs on its own under the tracer.
- depends: T-204
- files: src/select/dart_run.rs, tests/select_dart_run_tests.rs
- read: src/select/mod.rs, src/select/python_run.rs, src/cmd/test_changed.rs
- steps:
  1. dart_run.rs: unit_command runs 'flutter test --reporter json <file>' (Flutter package) or 'dart test --reporter json <file>' per test file from the package dir; unit_result folds that file's JSON events as today.
  2. Tests: the command per file and the result folding of one file.
  3. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: Each Dart/Flutter test file runs alone under the tracer.
- verify: cargo test --test select_dart_run_tests
- verified: 2026-12-17
- commit: cc861bf288f2c0a676374ba4c3bff3e409d3a7de
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-206-antigravity): done — DartRunner::unit_command runs dart/flutter test --reporter json per test file from package dir; unit_result folds single-file JSON events; tests added, clippy clean. Verify deferred to TEST.

### T-207 · test-changed --explain names what each unit observed
- status: done
- owner: phase
- priority: P2 · difficulty: 2 · type: feature · area: select
- milestone: T-197
- why: M25: the owner must be able to see why a test is or is not selected.
- summary: The explain option lists the units that read, listed or looked up a path in their last passing run, and the units that always run.
- depends: T-199,T-204
- files: src/cmd/test_changed.rs, tests/test_changed_tests.rs
- read: src/select/engine.rs, src/select/store.rs
- steps:
  1. --explain <path>: for each unit, say 'read it', 'listed its folder', 'looked for it while it was missing' or 'compiled it' from the recorded observations, 'static import' from the graph, and list units that always run ('untraceable: <reason>', 'no traced pass yet').
  2. Tests for each wording.
  3. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: The explain option shows the observation that ties a path to each unit.
- verify: cargo test --test test_changed_tests
- attempts: 1
- verified: 2026-12-17
- commit: 08107e77773856039e3206085f34d310ec9f3542
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-207-claude): forced claim (files held by T-205)
- note (2026-12-17, phase-T-207-claude): done — explain names read/listed folder/looked-for-while-missing/compiled/wrote/static import per unit and lists always-run units; tests added, verify deferred to TEST
- note (2026-12-17, phase): stuck — verify failed after done: units_of_a_stack_that_cannot_run_alone_always_run_under_the_tracer | test result: FAILED. 28 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.36s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-208 · test-changed --audit: run everything and report any failure the selection would have skipped
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature · area: select
- milestone: T-197
- why: M25: the owner wants proof on their own projects, not only on test fixtures.
- summary: A self-check for real projects: runs every unit and fails loudly if a failing test would have been skipped.
- depends: T-204,T-205,T-206
- files: src/cli.rs, src/cmd/test_changed.rs, tests/test_changed_tests.rs, tests/cli_parse_tests.rs
- read: src/select/engine.rs
- steps:
  1. src/cli.rs: --audit (conflicts with --dry-run, --explain and --all).
  2. Compute the selection first, then run every unit traced and record results as a normal run; afterwards list each unit that failed but was not selected as 'MISSED <unit>' and exit 1 when there is one; otherwise print 'audit: no failing unit was outside the selection (<n> selected, <m> skipped)'.
  3. Tests with a fake tracer: a skipped unit that fails is reported as MISSED and exits 1; a clean audit exits 0.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: The audit option reports every failing unit the selection would have skipped.
- verify: cargo test --test test_changed_tests --test cli_parse_tests
- attempts: 1
- verified: 2026-12-17
- commit: 5fa77e66a147953303916da8bf8929f788ce4706
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-208-claude): done — test-changed --audit: selection first, then every unit runs traced and is recorded; failing skipped units print MISSED <unit> and exit 1, else the audit: no failing unit... line; CLI conflicts with --dry-run/--explain/--all; fake-tracer and parse tests added
- note (2026-12-17, phase): stuck — verify failed after done: units_of_a_stack_that_cannot_run_alone_always_run_under_the_tracer | test result: FAILED. 28 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 16.96s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-209 · Completeness tests: every way a test can reach a file is caught
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: test · area: select
- milestone: T-197
- why: M25: proves the guarantee on the cases the import graph missed (FND-026).
- summary: End-to-end tests that change a file a test reaches without importing it, and check the test is selected again.
- depends: T-203,T-204,T-205,T-216,T-220
- files: tests/select_completeness_tests.rs
- read: src/cmd/test_changed.rs, tests/test_changed_tests.rs
- steps:
  1. tests/select_completeness_tests.rs: a temp git repo with a Python project (skip with a printed note when python -m pytest is missing) and the real tracer of the OS (skip with a note when its check fails). Each case: run phase test-changed, change one file, run phase test-changed --dry-run and assert the unit is selected, then run again and assert nothing is selected.
  2. Cases: (a) a test that runs a child process ('python -c' reading src/data.py by path); (b) a test that lists src/ and a new file is added there; (c) a test that checks os.path.exists('src/flag.txt') and the file is created; (d) a test with importlib.import_module(name computed at run time); (e) a test that reads a file through a path built at run time; (f) an environment variable the test reads changes; (g) a change to a file no test observed selects nothing.
  3. A Rust case: a temp cargo project whose test uses include_str!("data.txt"); changing data.txt selects it.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: Each way of reaching a file without importing it reselects the test; an unobserved change selects nothing.
- verify: cargo test --test select_completeness_tests
- attempts: 1
- verified: 2026-12-17
- commit: 15b392197f7e90eb0bf5100d115654077963c0f9
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-209-claude): done — Completeness tests: child process, listing, missing-path lookup, computed import, computed path, env var, unobserved file and Rust include_str, run with the real binary and tracer; verify deferred to TEST
- note (2026-12-17, phase): stuck — verify failed after done: a_rust_test_that_includes_a_file_reruns_when_the_file_changes | test result: FAILED. 0 passed; 8 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s | error: test failed, to rerun pass `--test select_completeness_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-210 · Docs: traced test selection
- status: done
- owner: phase-T-210-claude
- priority: P2 · difficulty: 1 · type: docs · area: docs
- milestone: T-197
- why: M25: users need to know that selection is by observed files, that the tracer is Windows-only for now, and which inputs are out of scope.
- summary: README and CHANGELOG describe traced selection, its prerequisites and what it does not cover.
- depends: T-207,T-208,T-209,T-216,T-221
- files: README.md, CHANGELOG.md, src/assets/orchestrator.md
- read: src/select/trace.rs, src/cmd/test_changed.rs
- steps:
  1. README.md, phase test-changed section: a unit reruns when anything its last passing run observed changed (files its process tree opened, folders it listed, missing paths it looked up, compiled sources for Rust, environment, toolchain); Windows uses the built-in tracer (Microsoft Detours, MIT); on other systems there is no tracer yet and every unit runs; [test_select] tracer and jobs; --audit and --explain; not covered: network, clock, randomness and processes outside the test's process tree (for example a database server), which make a test flaky rather than changed.
  2. CHANGELOG.md Unreleased: one entry.
  3. src/assets/orchestrator.md: one line that test_cmd may be 'phase test-changed' and that --audit checks it on a project.
  4. Commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: The docs describe traced selection, its prerequisites and its limits.
- verify: cargo test --test skill_tests
- verified: 2026-12-17
- commit: 3b4e06295290813d8e0638f9c61faa61c0ddd754
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-210-claude): done — Docs: README test-changed section describes traced selection (Windows tracer, Detours MIT, other systems run every unit, tracer and jobs keys, --audit, not-covered list); CHANGELOG Unreleased entry; orchestrator playbook line for test-changed and --audit. Docs only.

### T-211 · [M26] GitHub #9-#13: status and run test say what they mean, live-check keeps the app running
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase status shows deferred checks as counts with a safe clear command that never touches the running cycle, phase run test reports the result of each deferred-check step, phase run live-check leaves the app it started running, and LIVE_TEST names the one command that closes each deferred live-check task.
- why: GitHub issues #9, #10, #11, #12 and #13, filed by the owner on 2026-12-16.
- summary: Fixes for GitHub issues #9 to #13.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): done — T-212..T-215 landed; tests green, build, live check; hands-on checks: #9 --only names only the earlier task, #12 counts by default, #10 result lines, #13 close command with --from-blocked; #11 works in a terminal, pipe case and a list mismatch filed as M27 (T-217).

### T-212 · status: deferred checks as counts; the clear hint names only earlier tasks (GitHub #9, #12)
- status: done
- owner: phase-T-212-claude
- priority: P1 · difficulty: 2 · type: bug · area: cli
- milestone: T-211
- why: GitHub #9: the hint 'todo verify --mark-verified --before <first cycle check>' takes the first cycle task among the pending checks, not the lowest cycle task, and even the lowest would cover earlier tasks numbered between cycle tasks, so it marks cycle tasks verified without running them. GitHub #12: ~400 ids on every status call bury the rest.
- summary: phase status shows deferred checks as two counts; phase status --deferred lists the ids and a clear command that can never mark a task of the running cycle.
- files: src/cli.rs, src/cmd/status.rs, tests/lifecycle_tests.rs, tests/cli_parse_tests.rs
- read: src/todo_cli.rs, src/gates.rs
- steps:
  1. src/cli.rs: phase status --deferred.
  2. src/cmd/status.rs human report: by default one line 'Deferred checks pending: <n> (<c> from this cycle, run by phase run test; <e> from earlier tasks, not run by phase run test; phase status --deferred lists them)'. With --deferred also list the cycle ids and the earlier ids, then the clear command(s) for the earlier ones: 'todo verify --mark-verified --only <ids> --note "..."' with the before_cycle ids, at most 100 ids per command (several commands when longer). Never print --before.
  3. JSON: keep pending, cycle_tasks and before_cycle; add clear_commands (the same commands) always.
  4. Tests: default report shows counts and no ids; --deferred lists ids and only --only commands whose ids are exactly the before_cycle ids (a cycle with tasks T-5..T-6 and T-9 and earlier pending tasks T-1, T-7, T-8 gives --only T-1,T-7,T-8); 250 earlier ids give 3 commands; cli parse of --deferred.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: The status clear hint lists exactly the earlier tasks; the default status shows counts only.
- verify: cargo test --test lifecycle_tests --test cli_parse_tests
- verified: 2026-12-16
- commit: 2685854c8bed84830cecaad059f973912c4d7b11
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-212-claude): done — status --deferred: counts by default, --only clear commands for earlier tasks (max 100 ids each), clear_commands in JSON

### T-213 · run test: one result line per deferred-check step (GitHub #10)
- status: done
- owner: phase
- priority: P2 · difficulty: 2 · type: feature · area: cli
- milestone: T-211
- why: GitHub #10: after the two deferred-check steps phase run test prints nothing about their result, and '(28)' reads as the number of checks although only 23 scope tasks have one.
- summary: phase run test says how many deferred checks ran, passed and were given back, and how many scope tasks have no check.
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/todo_cli.rs
- steps:
  1. src/cmd/run.rs: the progress lines name the scope as '<n> cycle tasks' (not checks). After the retry step print 'given-back retry: <r> retried, <p> passed' (or 'given-back retry: none'); after the wave print 'deferred checks: <checked> run, <passed> passed, <given back> given back (<k> scope tasks without a check)', where k = scope size minus tasks with a verify command (use the todo inspector the scope came from; leave the parenthesis out when it cannot tell).
  2. On a failure, list each failed task id with the path of its log (VerifyFailure.log) and exit code in the refusal message and the JSON.
  3. JSON deferred_checks gains given_back and without_check.
  4. Tests with the fake wave verifier for the passing, given-back and failing cases.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: A run with 23 checks prints how many ran, passed and were given back, and how many scope tasks had no check.
- verify: cargo test --test run_tests
- attempts: 1
- verified: 2026-12-16
- commit: 11fdabb05f2dd0b4982061f461db2b57e89f643e
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-213-antigravity): done — Implemented per-step deferred-check result lines, failure log/exit details, and given_back/without_check JSON fields
- note (2026-12-16, phase): stuck — verify failed after done: run_test_skips_both_todo_steps_without_cycle_tasks | test result: FAILED. 66 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 7.68s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-214 · run live-check: processes the command starts keep running after it ends (GitHub #11)
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: bug · area: cli
- milestone: T-211
- why: GitHub #11: phase run live-check kills the whole process tree when live_check_cmd ends (Job Object with KILL_ON_JOB_CLOSE on Windows, killpg on Unix, src/runner.rs), so the app it started is gone before the LIVE_TEST hand checks and leaves unclean session data behind.
- summary: The app that live_check_cmd starts is no longer killed when the command finishes.
- depends: T-213
- files: src/runner.rs, src/cmd/run.rs, tests/runner_tests.rs, tests/run_tests.rs, README.md
- read: src/cmd/run.rs
- steps:
  1. src/runner.rs: RunOptions gets keep_survivors (default false). With it, Windows does not set JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE (no job at all is fine) and Unix does not killpg after the shell exits. Because a survivor can hold the stdout/stderr pipes open, after the shell exits wait for the readers at most 2 seconds, then return what was read so far and leave the reader threads detached (they end when the survivor closes the pipes). Keep today's behaviour for every other caller (test_cmd, build_cmd, checks).
  2. src/cmd/run.rs run_live_check uses keep_survivors.
  3. Update the module doc of src/runner.rs and the live-check part of README.md: processes started by live_check_cmd keep running; stop them yourself (or in the next live_check_cmd).
  4. Tests: in tests/runner_tests.rs a command that starts a background process (Windows: 'start "" /b ping -n 30 127.0.0.1 >nul' or a small helper; Unix: 'sleep 30 &') returns within a few seconds with keep_survivors and the survivor is still alive afterwards (check by pid or a marker file it writes later), then kill it in the test; without keep_survivors it is gone. A run_tests case that live-check passes options with keep_survivors.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: After phase run live-check passes, the app it started is still running.
- verify: cargo test --test runner_tests --test run_tests
- attempts: 1
- verified: 2026-12-16
- commit: e306b76a3f9e00c331918567ef88baed846285d4
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-214-antigravity): done — Added RunOptions::keep_survivors with 2s pipe drain timeout, wired run_live_check, updated docs and tests
- note (2026-12-16, phase): stuck — verify failed after done: run_test_skips_both_todo_steps_without_cycle_tasks | test result: FAILED. 66 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.88s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-16, phase): done — verify passed again after give-back

### T-215 · LIVE_TEST: status names the command that closes each deferred live-check task (GitHub #13)
- status: done
- owner: phase-T-215-claude
- priority: P2 · difficulty: 2 · type: feature · area: cli
- milestone: T-211
- why: GitHub #13: closing a blocked, deferred live-check task took several tries (done refuses blocked tasks, done runs a manual verify); 'todo done --from-blocked --no-verify --force' does it in one step but nothing in phase says so.
- summary: In LIVE_TEST, phase status lists each deferred task with the one todo command that closes it after the hand check.
- depends: T-212
- files: src/cmd/status.rs, src/assets/orchestrator.md, tests/lifecycle_tests.rs
- read: src/cmd/defer.rs, src/todo_cli.rs
- steps:
  1. src/cmd/status.rs: in LIVE_TEST, each deferred task line is followed by '  close after the hand check: todo done <id> --from-blocked --no-verify --force --commit HEAD --note "<what the hand check showed>" --agent <agent>' (use the open/blocked state from todo so a task that is not blocked drops --from-blocked); add these commands to next; JSON deferred entries gain close_command.
  2. src/assets/orchestrator.md, LIVE_TEST part: one paragraph on closing a deferred live-check task with that command after the hand check.
  3. Tests: LIVE_TEST status with a blocked deferred task shows the command with --from-blocked; an open one without it; other phases show no close command.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: In LIVE_TEST the status names each deferred task and one command that closes it without running its manual verify.
- verify: cargo test --test lifecycle_tests --test skill_tests --test next_help_tests
- verified: 2026-12-16
- commit: aa3de60410ce228c4999c8ce2ac7b0d8927b864f
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-16, phase-T-215-claude): done — LIVE_TEST status names the todo done command per deferred task (close_command in JSON, in next, --from-blocked only when blocked)

### T-216 · Traced runs: retry ladder, parallel by default, conflicts found from the trace
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25 option B, fixing its downsides: per-unit processes make a full run slower unless units run in parallel, but parallel tests can clash and a tracer bug could break a test. The trace shows which units write what, so clashes are found from data, not guessed.
- summary: Units run in parallel by default; a failure is retried alone and then without the tracer, so neither a parallel clash nor a tracer problem can fail or skip a test.
- depends: T-204,T-205,T-206
- files: src/cmd/test_changed.rs, src/select/store.rs, src/config.rs, tests/test_changed_tests.rs, tests/config_tests.rs
- read: src/select/trace.rs, src/select/engine.rs
- steps:
  1. src/config.rs: [test_select] jobs default becomes the number of logical CPUs (std::thread::available_parallelism), still overridable; 1 means one at a time.
  2. src/cmd/test_changed.rs retry ladder for a unit that failed in a parallel batch: (a) run it again alone, traced; if it passes, it clashed with another unit: record the pass and mark it serial in the store; (b) if it fails alone traced, run it alone without the tracer; if that passes, record 'untraceable: fails only under the tracer' (it always runs, and a warning names it), and count the run as passed; (c) if it also fails untraced, it is a real failure.
  3. Clash detection from traces: after a parallel batch, two units clash when one wrote a path the other opened, listed, looked up or wrote (paths under the system temp dir excluded); mark both serial in the store. Serial units run after the parallel batch, one at a time.
  4. src/select/store.rs keeps the serial set (serde default), cleared for a unit when its recorded observations change.
  5. Tests with a fake tracer: a clash marks both units serial and the next run runs them one at a time; the ladder outcomes (clash, tracer-only failure, real failure); jobs default equals available_parallelism.
  6. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: Units run in parallel; clashes and tracer-only failures are detected and handled without failing or skipping a test.
- verify: cargo test --test test_changed_tests --test config_tests
- attempts: 2
- verified: 2026-12-17
- commit: 4d2ecbaa9c5435c5568b5c5aed6bde68de0fa6bf
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, phase-T-216-antigravity): forced claim (files held by T-208)
- note (2026-12-17, phase-T-216-antigravity): stuck — land conflict: src/cmd/test_changed.rs, tests/test_changed_tests.rs
- note (2026-12-17, phase-T-216-antigravity): unblocked
- note (2026-12-17, phase-T-216-antigravity): done — Jobs default to the CPU count; clashes found from the traces mark units serial; failed parallel units retry alone traced, then untraced (orchestrator merged with T-208's audit refactor)
- note (2026-12-17, phase): stuck — verify failed after done: units_of_a_stack_that_cannot_run_alone_always_run_under_the_tracer | test result: FAILED. 28 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 13.02s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-217 · [M27] M26 live-test follow-ups: live-check survivors never block or break, status lists only pending cycle checks
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: After phase run live-check, the app it started keeps running without holding the caller's output open and without a pipe that breaks when phase exits, also when phase runs inside an agent's shell tool; phase status --deferred lists only the cycle tasks whose check is still pending.
- why: Found in the M26 live test of GitHub #11 and #12 on a scratch repo (2026-12-16).
- summary: Two fixes found while live-testing M26.
- by: Reynan Henry Tandoyo
- note (2026-12-16, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): done — T-218, T-219 landed; tests green, build, live check; hands-on: live-check through a pipe and PowerShell returns at once, the started app keeps running and keeps writing to its log after phase exits; --deferred list matches its count.

### T-218 · live-check survivors hold no phase handle: output through a log file, own std handles not inherited
- status: done
- owner: phase-T-218-claude
- priority: P1 · difficulty: 3 · type: bug · area: cli
- milestone: T-217
- why: M26 live test of GitHub #11: with phase's output going to a real file, phase run live-check returned after 2 s and the started app kept running; with phase's output going into a pipe (an agent's shell tool, PowerShell capture) the caller waited 120 s until the app ended, because the app inherited phase's own stdout/stderr handles (Rust spawns with bInheritHandles and the standard handles phase got are inheritable). The app also writes into phase's capture pipe, which breaks when phase exits (a Python app that prints then gets BrokenPipeError).
- summary: An app started by live_check_cmd no longer keeps the caller waiting and cannot crash on a broken pipe after phase exits.
- files: src/runner.rs, tests/runner_tests.rs, README.md
- read: src/cmd/run.rs
- steps:
  1. src/runner.rs, keep_survivors only: give the shell stdout and stderr a log file in a temp folder (both to the same file, opened for append with share read/write), not pipes. While the shell runs, a reader thread tails the file and echoes new bytes as Echo says; when the shell exits, read the rest once, close phase's handle and return the whole text as stdout (stderr empty). Survivors keep writing to the file, which never breaks or blocks. Delete the file only when no survivor holds it (ignore the failure otherwise).
  2. Windows, every run (not only keep_survivors): before spawning, clear HANDLE_FLAG_INHERIT on phase's own standard input, output and error handles (GetStdHandle + SetHandleInformation; ignore invalid handles and errors), so no child inherits them; the child's own stdio stays as Command sets it.
  3. Update the module doc and the README live-check paragraph: started processes keep running and write to a log file phase no longer reads.
  4. Tests (Windows): a keep_survivors run whose command starts 'start "" /b ping -n 20 127.0.0.1' and echoes a line returns within 5 s with that line captured while the test's own stdout is a pipe (run the phase-like call in a child test process whose stdout is piped to the test and time it), and the ping process is still alive afterwards (kill it at the end); a normal run still kills the tree.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: With phase's output in a pipe, phase run live-check returns in seconds and the started app keeps running and can still write output.
- verify: cargo test --test runner_tests
- verified: 2026-12-17
- commit: 1bdc16f52dfcb2773427fd0fca43afb80c838109
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-218-claude): done — keep_survivors runs write stdout+stderr to a temp log file tailed while the shell runs (returned as stdout, deleted when no survivor holds it); every Windows run clears HANDLE_FLAG_INHERIT on phase's own std handles; tests for prompt return with a piped caller, a surviving ping and a killed ping in a normal run

### T-219 · status --deferred lists only cycle tasks whose check is pending
- status: done
- owner: phase-T-219-claude
- priority: P2 · difficulty: 1 · type: bug · area: cli
- milestone: T-217
- why: M26 live test of GitHub #12: phase status --deferred said '1 from this cycle' but listed 'T-002, T-003'; T-003 was blocked and had no pending check, because the list prints checks.cycle_tasks (the whole cycle scope) instead of the cycle tasks among the pending checks.
- summary: The 'from this cycle' list matches its count.
- files: src/cmd/status.rs, tests/lifecycle_tests.rs
- read: src/cmd/lifecycle.rs
- steps:
  1. src/cmd/status.rs, the human --deferred list 'from this cycle (phase run test runs them)': print only the ids of checks.cycle_tasks that are also in checks.pending (compare ignoring case), so the list length equals the from-this-cycle count; keep the JSON fields as they are.
  2. tests/lifecycle_tests.rs: a cycle with one done task with a pending check and one blocked task lists only the done task, and the count is 1.
  3. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: The from-this-cycle list names exactly the pending cycle checks.
- verify: cargo test --test lifecycle_tests
- verified: 2026-12-17
- commit: ec76eebfd16de5c573e6ee2dc11e605e4f1f5126
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-219-claude): done — status --deferred lists only the cycle tasks whose check is pending (the count matches the list); test added in tests/lifecycle_tests.rs; cargo fmt and clippy -D warnings clean; tests run in TEST

### T-220 · Windows tracer: no silent gaps (killed processes, untracked children, unresolved paths, symlinks, exe images)
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-197
- why: M25: the T-203 tracer can miss observations without marking the trace untraceable: buffered lines of a killed process are lost, a child not started through CreateProcessInternalW is never seen, a successful open with an unresolved path is dropped, a retargeted symlink is not seen, and process images are not recorded. The owner requires selection to be complete (100%).
- summary: Close the ways a traced run could miss a file without noticing, so an incomplete trace always makes the unit run.
- depends: T-203
- files: tracer/windows/hook.cpp,tracer/windows/launch.cpp,src/select/trace_windows.rs,tests/select_trace_windows_tests.rs
- read: src/select/trace.rs
- steps:
  1. hook.cpp end marker: at DLL_PROCESS_DETACH, after the final flush, write 'E <pid>' as the last line. Write every observation line straight through with WriteFile as soon as it is logged (keep the per-process dedup set; drop the 200 ms buffer and the timer thread), so a killed process loses no line it already logged.
  2. trace_windows.rs: every process with a P line must also have an E line, else the TraceLog is untraceable ('process <pid> ended without reporting'; for example TerminateProcess or an abort). This keeps a unit whose process tree was cut short always running.
  3. launch.cpp: create a Job object with an IO completion port (JobObjectAssociateCompletionPortInformation), start the command suspended with the DLL, assign it to the job, then resume. Collect every JOB_OBJECT_MSG_NEW_PROCESS pid and write 'J <pid>' to launch.log after the root exits and the port has no more messages (also wait for JOB_OBJECT_MSG_ACTIVE_PROCESS_ZERO or a short drain, so a process still running after the root exited is reported too). If the job cannot be created or assigned, write 'U job object unavailable (error N)'. Do not set JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE (live-check survivors must stay alive) and allow breakaway only when it is already allowed.
  4. hook.cpp: a Detours helper process (DetourIsHelperProcess) writes 'H <pid>' to its own log so the parser can tell it apart. trace_windows.rs: every J pid must have a P line or an H line, else untraceable ('process <pid> was started outside the traced path'). This catches children created by direct NtCreateUserProcess calls or any API the CreateProcessInternalW hook does not see.
  5. hook.cpp: a successful NtCreateFile/NtOpenFile/NtQuery*AttributesFile on a disk file (GetFileType FILE_TYPE_DISK, or unknown) whose path cannot be resolved to a drive or UNC path writes 'U unresolved path' (once per process) instead of dropping it silently. Volume GUID paths: map \\?\Volume{...}\ to its drive with GetVolumePathNamesForVolumeNameW before giving up.
  6. hook.cpp: record the requested path (from ObjectAttributes, resolved against RootDirectory) as well as the final path from GetFinalPathNameByHandleW when they differ, so a symlink or junction that is retargeted (pnpm node_modules, subst drives) changes an observation.
  7. trace_windows.rs: add each process's exe path from its P line as an 'O' observation (the kernel opens the image, not a hooked NtOpenFile), so a changed ruff.exe or python.exe selects the unit.
  8. tests/select_trace_windows_tests.rs: a traced command whose child is killed with taskkill /f (or a process that calls TerminateProcess on itself through powershell -c "[Diagnostics.Process]::GetCurrentProcess().Kill()") is untraceable; a normal run has an E line per P line and J lines equal to the P pids; the exe path of cmd.exe is an observation; a file opened through a junction (mklink /J) reports both the junction path and the target path.
  9. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: On Windows a traced run is marked untraceable whenever a process in its tree was killed, started outside the hooked path, or opened a disk file whose path could not be resolved; symlinked paths and process images are observations.
- verify: cargo test --test select_trace_windows_tests
- attempts: 1
- verified: 2026-12-17
- commit: 2a96b5e40ae2d8ba4bbf1eaff6c61d03196eefa0
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-220-antigravity): done — Added unbuffered writes and E/H/J markers, Job+IOCP child tracking, Volume GUID & unresolved path handling, requested+final symlink/junction recording, exe image observations, and tests
- note (2026-12-17, phase): stuck — verify failed after done: traced_command_line_reports_open_list_absent_child_and_write | test result: FAILED. 11 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 5.80s | error: test failed, to rerun pass `--test select_trace_windows_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-221 · test-changed --audit exits 1 when any unit fails, not only a missed one
- status: done
- owner: phase
- priority: P1 · difficulty: 1 · type: bug · area: select
- milestone: T-197
- why: M25: audit_report fails only when a skipped unit failed; a failing selected unit gives exit 0 and ok true, so 'phase test-changed --audit' as test_cmd would pass the TEST gate with failing tests.
- summary: An audit run with any failing test must fail; MISSED still names the ones the selection would have skipped.
- depends: T-216
- files: src/cmd/test_changed.rs,tests/test_changed_tests.rs
- steps:
  1. src/cmd/test_changed.rs audit_report: the report fails (with_failure) when any unit failed. The failure message names the missed units first ('<n> test unit(s) failed that the selection would have skipped: ...') and otherwise says '<n> selected test unit(s) failed: ...'. JSON: 'ok' is true only when no unit failed; keep 'missed' as it is and add 'failed_selected' (the ids). The 'audit: no failing unit was outside the selection' line stays when nothing was missed.
  2. tests/test_changed_tests.rs: with the fake tracer, an audit where only a selected unit fails exits 1, prints 'failed <id>  (it was selected)' and no MISSED line, and has ok false with missed empty in --json.
  3. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish exactly as the worker rules of your work order say (phase land, report, then phase leave as your last command). Never run cargo test in CODE.
- accept: phase test-changed --audit exits 1 whenever a test unit fails.
- verify: cargo test --test test_changed_tests audit
- attempts: 1
- verified: 2026-12-17
- commit: 2ea4dab199b92ef99c6c2b388417d37b35d7fca6
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-221-claude): done — audit exits 1 when any unit fails: missed units named first, else failing selected units; JSON gains failed_selected, ok only when nothing failed; test updated to the new contract
- note (2026-12-17, phase): stuck — verify failed after done: audit_reports_a_failing_unit_the_selection_would_have_skipped | test result: FAILED. 2 passed; 2 failed; 0 ignored; 0 measured; 27 filtered out; finished in 2.58s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-222 · [M28] Traced selection works on a real project (MusicDownloader)
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: On MusicDownloader, a second phase test-changed run right after a full traced run skips every unchanged unit of every stack, the first full run passes without races between units, and a change to src/music_dl/backup.py selects tests/test_ruff_baseline.py.
- why: The M25 live check on a clone of MusicDownloader found that real tool behaviour (conhost processes, killed flutter_tester, pytest's cache, Flutter's shared build folder, rewritten build outputs) makes units untraceable, always changed or failing.
- summary: Fix what the first real-project run of traced selection showed, so it skips unchanged tests and never breaks a test run.
- commit: 28a6c38
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): done

### T-223 · Tracer: conhost.exe of console children does not make a trace untraceable
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: bug · area: select
- milestone: T-222
- why: M28: Windows starts a conhost.exe for every console child created with CREATE_NO_WINDOW (Flutter, Python subprocess with that flag); it joins the job but never loads the DLL, so every such run is 'started outside the traced path'.
- summary: Console host processes that Windows adds for console children are recognised and ignored.
- files: tracer/windows/launch.cpp,src/select/trace_windows.rs,tests/select_trace_windows_tests.rs
- steps:
  1. launch.cpp: on JOB_OBJECT_MSG_NEW_PROCESS open the pid with PROCESS_QUERY_LIMITED_INFORMATION and read QueryFullProcessImageNameW right away; write 'J <pid> <image path>' (just 'J <pid>' when the image cannot be read).
  2. trace_windows.rs: a J pid without P or H line is ignored only when its image path equals %SystemRoot%\System32\conhost.exe (compare case-insensitively against GetSystemDirectoryW + conhost.exe, or the SystemRoot environment variable); every other J pid without P or H still makes the trace untraceable, as does a J line without an image path.
  3. tests: a traced python -c "import subprocess; subprocess.run(['cmd','/c','echo hi'], creationflags=0x08000000)" (skip without python) is not untraceable and has a J line naming conhost.exe; parser unit tests for J lines with and without image path.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say (phase land, report, phase leave). Never run cargo test in CODE.
- accept: A traced command that starts console children with CREATE_NO_WINDOW is not untraceable because of conhost.exe.
- verify: cargo test --test select_trace_windows_tests
- attempts: 1
- verified: 2026-12-17
- commit: 3e8bad6dd2ea6228a8720ad1848706968a3553fa
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-223-claude): done — J lines carry the image path; the system conhost.exe is ignored; tests added (not run in CODE)
- note (2026-12-17, phase): stuck — verify failed after done: traced_child_killed_after_read_keeps_read_and_trace_is_valid | test result: FAILED. 20 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 10.61s | error: test failed, to rerun pass `--test select_trace_windows_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-224 · Tracer: a killed process keeps a valid trace; a failed log write removes its log
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: bug · area: select
- milestone: T-222
- why: M28: flutter_tester.exe and dartaotruntime.exe are always killed by the flutter tool, so every Dart unit was 'ended without reporting' and always ran. Each hook writes its log line synchronously before it returns to the caller, so a killed process never used a file whose line is missing; the E check only guarded against lost writes.
- summary: A process that is killed no longer makes its test always run; a broken log is detected another way.
- depends: T-223
- files: tracer/windows/hook.cpp,src/select/trace_windows.rs,tests/select_trace_windows_tests.rs
- steps:
  1. hook.cpp: open the per-process log with DELETE access too. When a log write fails (write_log_line_locked), mark the log file for deletion with SetFileInformationByHandle(FileDispositionInfo, DeleteFile = TRUE) and stop writing; deleting needs no disk space, and the pid then has a J line without a P line, which makes the trace untraceable. Keep writing the E line at DLL_PROCESS_DETACH for information.
  2. Make sure every hook writes its line before it returns to its caller (it does now: record_path_event and the other recorders write synchronously); add a comment at write_log_line_locked that the parser relies on this.
  3. trace_windows.rs: a P line without an E line no longer makes the trace untraceable; keep counting such processes in ParsedTrace (for example ended_without_report) for --explain or debugging.
  4. tests: replace traced_killed_child_is_untraceable with a test that a child killed with taskkill /f after reading a file keeps that read and the trace is not untraceable; a parser test that a deleted log (J without P) is untraceable.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: A traced run whose child is killed is still traceable and keeps the child's reads; a log write failure makes the trace untraceable.
- verify: cargo test --test select_trace_windows_tests
- attempts: 1
- verified: 2026-12-17
- commit: 9e72a7344c72703dbfd3bb99c914fffd47001fa9
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-224-claude): done — Killed processes (no E line) keep a valid trace and are counted in ParsedTrace.ended_without_report; a failed log write marks the log delete-on-close so the J-without-P check makes the trace untraceable; tests replaced/added (not run in CODE)
- note (2026-12-17, phase): stuck — verify failed after done: traced_child_killed_after_read_keeps_read_and_trace_is_valid | test result: FAILED. 20 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 6.03s | error: test failed, to rerun pass `--test select_trace_windows_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-225 · Python units run pytest without its cache plugin
- status: done
- owner: phase-T-225-claude
- priority: P1 · difficulty: 1 · type: bug · area: select
- milestone: T-222
- why: M28: every per-file pytest run reads and rewrites .pytest_cache/v/cache/lastfailed and nodeids, so each Python unit observed files that the next unit changed and every Python unit was 'changed' on the next run (MusicDownloader: 179 of 179).
- summary: Each pytest run of phase leaves pytest's cache alone, so Python tests stop reselecting each other.
- files: src/select/python_run.rs,tests/select_python_run_tests.rs
- steps:
  1. src/select/python_run.rs: add -p no:cacheprovider to every pytest command phase builds (traced per-file runs and the untraced run), after the configured or detected runner and before the test paths.
  2. tests/select_python_run_tests.rs: the built commands contain -p no:cacheprovider.
  3. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: phase's pytest runs neither read nor write .pytest_cache.
- verify: cargo test --test select_python_run_tests
- verified: 2026-12-17
- commit: f1de7084bf307c3dd8c4c7f9474215bbd070c370
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-225-claude): done — Added -p no:cacheprovider after the runner in build_pytest_command (traced per-file and untraced runs); tests updated; clippy -D warnings clean; test run deferred to TEST

### T-226 · Observations of ignored files: content hash when len or mtime differ
- status: done
- owner: phase-T-226-antigravity
- priority: P1 · difficulty: 3 · type: feature · area: select
- milestone: T-222
- why: M28: Flutter rewrites build/unit_test_assets (and tools rewrite other git-ignored outputs) on every run with the same content; the len/mtime digest of an ignored repository file or an outside file changed anyway, so every unit that read it reran.
- summary: A file rewritten with the same content no longer makes a test rerun.
- files: src/select/trace.rs,src/select/store.rs,src/select/engine.rs,tests/select_trace_tests.rs,tests/select_engine_tests.rs
- read: src/cmd/test_changed.rs
- steps:
  1. trace.rs: the digest of a file that is not a tracked repository file (git-ignored repository file, file outside the repository) becomes 'len:<bytes>:mtime:<ns>:sha256:<hex>' at record time. Comparing at selection time: equal len and mtime means unchanged without reading; otherwise equal len and equal sha256 of the current content means unchanged; anything else is changed. Expose a compare function (recorded, current path) used by engine.rs instead of string equality for these digests; folders, absent and unreadable digests compare as today.
  2. Hash lazily and only once per path per selection (cache by path in the DigestContext); files above 64 MiB keep len/mtime only (never hashed) so selection stays fast.
  3. store.rs: the pass store version goes up; records of the old version load as no record (they run once more).
  4. tests: a git-ignored file rewritten with the same content (new mtime) leaves the unit skipped; rewritten with different content selects it; an outside file likewise; a file above the size limit with a new mtime selects.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: Rewriting an ignored or outside file with identical content does not select a unit; changing its content does.
- verify: cargo test --test select_trace_tests --test select_engine_tests
- verified: 2026-12-17
- commit: e7044e11b00c5792ae1fd0ba355acf4ad8009d5a
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-226-antigravity): done — Non-tracked file digests now include sha256 up to 64 MiB with lazy per-selection cached digest_matches in trace.rs/engine.rs, STORE_VERSION bumped to 3 in store.rs, and unit/integration tests added; cargo fmt and clippy clean.

### T-227 · Dart/Flutter units of one package never run at the same time
- status: done
- owner: phase-T-227-antigravity
- priority: P1 · difficulty: 2 · type: bug · area: select
- milestone: T-222
- why: M28: parallel flutter test processes in one package all rewrite its build/unit_test_assets; in a MusicDownloader clone they corrupted the ink_sparkle.frag shader and 55 Flutter tests failed, even alone and untraced, until build/ was deleted.
- summary: Flutter tests of the same app run one after another, so they cannot break each other's build folder.
- files: src/cmd/test_changed.rs,tests/test_changed_tests.rs
- steps:
  1. src/cmd/test_changed.rs run_traced: traced jobs of Stack::Dart that share a project (package folder) run one at a time: the parallel pool never runs two of them at once (for example a per-project lane: a Dart project's jobs go to one worker queue, while units of other stacks and other Dart packages still run in parallel). Units marked serial keep running after the parallel batch as today.
  2. tests/test_changed_tests.rs: with the fake tracer and jobs = 4, two Dart units of one package never overlap (the fake tracer's concurrent flag stays false for them) while Python units still run concurrently.
  3. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: Two Flutter test files of one package are never run at the same time by phase test-changed.
- verify: cargo test --test test_changed_tests dart
- verified: 2026-12-17
- commit: 5783af0a78f5a1c8fdfba5db3ba2c29dbc60651d
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-227-antigravity): done — Per-project Dart lane in run_pool and concurrency test added; fmt and clippy clean

### T-228 · Traced selection: files a unit writes are its outputs, not its inputs
- status: done
- owner: phase-T-228-claude
- priority: P1 · difficulty: 2 · type: feature · area: select
- milestone: T-222
- why: M28 live check: after a full traced run of MusicDownloader every Dart unit and five Python units were 'changed' only by files the units themselves write on every run: dart-flutter-telemetry.log, PowerShell's StartupProfileData-NonInteractive, Flutter's bin/cache/lockfile, ~/.cargo/.global-cache, .venv/.lock, cargo's build locks and the app's own log.
- summary: A file the test writes during its run (logs, locks, caches) no longer makes it rerun.
- files: src/select/trace.rs,src/cmd/test_changed.rs,tests/select_trace_tests.rs,tests/test_changed_tests.rs
- steps:
  1. When a traced pass is recorded (src/cmd/test_changed.rs, where observations are normalized and digested, or Normalizer in src/select/trace.rs), drop every Read and Absent observation whose path the same unit also wrote (a Written observation of the same normalized path, in any process of its tree). Written observations stay (clash detection uses them). Listed folders stay.
  2. A unit's own test file and, for Rust, its executable and dep-info inputs are never dropped this way (the self check of trace_contains_unit must still find them).
  3. Doc comment and README-ready wording in the module docs: a file the test writes during its run is treated as its output; a test whose result depends on the old content of a file it overwrites is flaky, not changed.
  4. tests: a unit that reads and writes a log file outside the repository is skipped on the next selection after the file changed; a unit that only reads the file is selected; the unit's own test file is kept even when the run writes it.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: Files a test writes during its run do not make it rerun; files it only reads still do.
- verify: cargo test --test select_trace_tests --test test_changed_tests
- verified: 2026-12-17
- commit: 741ef14daec21ff71755b022ecf8dbbc812bbd0b
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-228-claude): done — A path a unit wrote is recorded as an output (digest 'output', matches anything); own test file/executable stay reads

### T-229 · Tracer: children started with their own environment block are traced too
- status: done
- owner: phase-T-229-antigravity
- priority: P1 · difficulty: 3 · type: bug · area: select
- milestone: T-222
- why: M28 live check: a child started with a custom environment (Python subprocess env={...}, Rust Command::env_clear, Dart includeParentEnvironment: false) gets the DLL but no PHASE_TRACE_DIR, so it writes no log; MusicDownloader's albums_ffi_test always ran ('child N was not traced').
- summary: Programs a test starts with a cleaned environment are followed by the tracer as well.
- files: tracer/windows/hook.cpp,tracer/windows/launch.cpp,tests/select_trace_windows_tests.rs
- steps:
  1. Pass the log folder and the DLL paths to each child as a Detours payload (DetourCopyPayloadToProcess with a fixed GUID) right after the child is created suspended, in launch.cpp and in Hook_CreateProcessInternalW; the DLL reads them with DetourFindPayloadEx at DLL_PROCESS_ATTACH and falls back to the PHASE_TRACE_* environment variables only when no payload is found.
  2. When the payload cannot be copied, write 'U child <pid> could not get the tracer settings (error N)' as today's injection failure does.
  3. tests: a traced python -c "import subprocess, os; subprocess.run(['cmd','/c','type c.txt'], env={'SystemRoot': os.environ['SystemRoot']})" (skip without python) has a P line for the child cmd.exe, reports c.txt opened and is not untraceable.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: A child started with an environment block without PHASE_TRACE_DIR is traced.
- verify: cargo test --test select_trace_windows_tests
- verified: 2026-12-17
- commit: 05fa9a126802b8fbf9ca5e2f40ee93395188f5f9
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-229-antigravity): done — Passed tracer log dir and DLL paths via Detours payload with env fallback and added custom-env child test

### T-230 · Tracer: 'unresolved path' names the path it could not resolve
- status: done
- owner: phase-T-230-claude
- priority: P2 · difficulty: 1 · type: feature · area: select
- milestone: T-222
- why: M28 live check: MusicDownloader's tests/test_config.py and albums_ffi_test were 'always runs: unresolved path' once and not on a traced rerun; the U line gives no path, so the cause cannot be found.
- summary: When the tracer cannot place a file path, it says which path, so the cause can be fixed.
- depends: T-229
- files: tracer/windows/hook.cpp,src/select/trace_windows.rs,tests/select_trace_windows_tests.rs
- steps:
  1. hook.cpp: record_unresolved_path takes the raw name (the ObjectAttributes name, the GetFinalPathNameByHandleW result or the rename target, as far as known) and writes 'U unresolved path: <raw name as UTF-8>' for the first five distinct names per process instead of one bare line; the API name (NtCreateFile, NtQueryInformationByName, ...) goes in front of the name.
  2. trace_windows.rs: the untraceable reason keeps the text after 'U ' so --explain and --dry-run show it.
  3. tests: a parser test that a 'U unresolved path: NtCreateFile \\?\GLOBALROOT\x' line makes the trace untraceable with that text.
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: An untraceable reason for an unresolved path names the API and the path.
- verify: cargo test --test select_trace_windows_tests
- verified: 2026-12-17
- commit: 2387c88a69913e1deb88195627747fd30d84a820
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-230-claude): done — Unresolved-path lines now name the API and the raw path (first five distinct names per process); the parser test pins the reason text. Verify check deferred to TEST.

### T-231 · [M29] GitHub #14-#16: vendored crates, land lock holder, generators in CODE
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: In Zephium, phase test-changed --dry-run lists its units instead of failing on vendor/async-imap; a land that waits for or gives up on the land lock names the process that holds it; a command listed in allowed_in_code runs in CODE while every other test command stays blocked.
- why: GitHub issues #14, #15 and #16, filed from the Zephium project.
- summary: Fix three problems found while using phase on another project: a vendored Rust crate stopped test selection, a waiting land did not say who held the lock, and generators that run as tests could not run while coding.
- commit: f8842c1
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): done — A vendored crate that is not a workspace member no longer stops test selection, a waiting land names the lock holder, and exact allowed_in_code commands run in CODE.

### T-232 · test-changed: a crate inside a workspace that is not its member is skipped, not an error
- status: done
- owner: phase-T-232-claude
- priority: P1 · difficulty: 2 · type: bug · area: select
- milestone: T-231
- why: GitHub #14: in Zephium, vendor/async-imap is patched in from the root Cargo.toml but is neither a member nor excluded; cargo metadata on its own manifest fails, so phase test-changed stopped with an error and could not be used as test_cmd.
- summary: A vendored Rust crate that is part of the folder but not of the workspace no longer stops test selection; it is skipped, because the workspace's own test run never runs it either.
- final: One function and its tests; the steps name every case, but the worker must build a fixture that reproduces cargo's real failure.
- files: src/select/rust.rs,tests/select_rust_tests.rs
- read: src/select/mod.rs,tests/select_rust_run_tests.rs
- steps:
  1. src/select/rust.rs RustGraph::discover: keep the shallowest-first order. When cargo_metadata fails for a manifest, check whether the manifest's folder lies inside a workspace already processed (a dir in seen_workspaces; "" is the repository root and contains every path) and the manifest is not in seen_manifests. If so, skip that manifest without an error: it is not a member of that workspace (for example a crate in vendor/ that the root Cargo.toml only patches in), so cargo test at the workspace root never runs its tests.
  2. Any other cargo metadata failure stays an error as today; give it the hint "add the crate to the workspace's members or exclude, or fix its Cargo.toml".
  3. A manifest listed in the workspace's exclude that is a project of its own (its own [workspace], or a standalone crate for which cargo metadata succeeds) keeps working as today: it is only skipped when cargo metadata fails.
  4. Make sure the paths compared are normalized the same way (relativize/normalize_dir, forward slashes, Windows case).
  5. tests/select_rust_tests.rs: a fixture workspace with members = ["crates/*"], crates/a, and vendor/v whose Cargo.toml is a package that is neither a member nor excluded, patched in from the root with [patch.crates-io] v = { path = "vendor/v" } (or another layout in which cargo metadata --manifest-path vendor/v/Cargo.toml fails with "believes it's in a workspace when it's not"; assert that failure first so the fixture is real). discover returns the root workspace with crates/a's units and no unit for vendor/v, and no error.
  6. A second test: a standalone crate outside any workspace whose Cargo.toml is broken still makes discover return an error.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: discover skips a non-member crate inside a known workspace whose cargo metadata call fails, and still fails on a broken crate outside every workspace.
- verify: cargo test --test select_rust_tests
- verified: 2026-12-17
- commit: 8186dd841b25c3f8434bc7ea16a97799e8898201
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-232-claude): done — discover skips a manifest that cargo metadata rejects inside an already seen workspace; other failures keep an error with a hint; two tests added (run in TEST)

### T-233 · Locks name their holder: pid, command, folder and how long it has been held
- status: done
- owner: phase-T-233-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: cli
- milestone: T-231
- why: GitHub #15: two lands waited on the land lock and timed out without saying who held it; finding the holder took manual process inspection.
- summary: When a land has to wait for another phase command, it says which process holds the lock, what it is doing and for how long.
- final: Holder file, its description and the land wait message belong together; splitting would leave a half-written lock API.
- files: src/lock.rs,src/cmd/land.rs,tests/lock_atomic_tests.rs
- read: src/atomic.rs,src/error.rs,src/state.rs
- steps:
  1. src/lock.rs: after FileLock acquires the OS lock, write a holder file next to it (<lock path>.holder, for example land.lock.holder) through src/atomic.rs, as JSON: pid (std::process::id()), command (the phase arguments, std::env::args() skipping the program, joined with spaces), cwd (std::env::current_dir()), acquired_at (chrono UTC, RFC 3339). Drop removes the holder file only when it still names this process's pid; errors while writing or removing it are ignored (the OS lock stays the source of truth).
  2. src/lock.rs: a pub fn holder(path) -> Option<LockHolder> that reads and parses the holder file; LockHolder has a describe(now) method that returns one line such as "pid 1234 (phase land T-12) in C:\repo, held for 2m 10s". When the pid is no longer running (Windows: OpenProcess with PROCESS_QUERY_LIMITED_INFORMATION plus GetExitCodeProcess == STILL_ACTIVE, via windows-sys features already in Cargo.toml; on other targets assume running), the line says "last holder pid 1234 (...) is no longer running" instead.
  3. src/lock.rs: the LockBusy error of acquire_with_timeout names the holder line when there is one: "lock '<path>' is busy (timed out after <n>ms); held by <describe>".
  4. src/cmd/land.rs: before the 600-second wait, call FileLock::try_acquire for land.lock; when it is busy, print one line to stderr "waiting for the land lock, held by <describe>" (or "held by another phase process" when there is no holder file), then call acquire_with_timeout as today. The land lock already lives in the repository's git common dir, so it is per repository; do not change where it lives.
  5. tests/lock_atomic_tests.rs: a held lock writes a holder file with this pid and command; dropping it removes the file; a second acquire_with_timeout with a short timeout from another thread (or a child process) fails with a message that contains "held by pid"; a holder file naming a pid that does not run (for example u32::MAX - 1) is described as "no longer running".
  6. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: A waiting or timed-out land names the holder's pid, command, folder and how long it has held the lock, and says when that process no longer runs.
- verify: cargo test --test lock_atomic_tests
- verified: 2026-12-17
- commit: 393ac4ef63d090c2234fa823938409ab905a71e1
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-233-antigravity): done — Locks write holder metadata and report holder on contention

### T-234 · allowed_in_code: exact commands that may run in CODE although blocked (DEC-048)
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature · area: guard
- milestone: T-231
- why: GitHub #16: a generated file (Zephium's TypeScript bindings) is written by a test target; CODE blocks every test run, so the task that changes its source had to be deferred and forced done.
- summary: The owner can list exact commands, such as a generator that runs as a test, that may run while coding; every other test command stays blocked.
- final: Config key, guard rule and accepted-copy diff must land together, or a new key would be unchecked or unaccepted.
- files: src/config.rs,src/guard/rules.rs,src/accepted.rs,src/cmd/init.rs,README.md,tests/guard_rules_tests.rs,tests/accepted_tests.rs,tests/config_tests.rs
- read: src/guard/shell.rs,src/presets.rs
- steps:
  1. Read DEC-048 (dossier show DEC-048); it decides this behaviour. DEC-017 and DEC-020 stay in force.
  2. src/config.rs: new PhaseConfig field allowed_in_code: Vec<String> (default empty, serde default) after blocked_in_test, with a doc comment. validate: an entry that is empty after trimming is a configuration error. CompiledConfig gets pub fn allowed_in_code(&self) -> &[String] like live_edit_allowlist().
  3. src/guard/rules.rs code_rule: after todo_check_run and test_changed_run and before the blocked_in_code match, allow the command when command.trim() equals one entry's trim() exactly (case-sensitive, no regex, no prefix match). A command that only contains an entry (cd x && <entry>, <entry>; cargo build, bash -c '<entry>') is not equal and stays blocked. Update the module comment's CODE bullet. TEST, BUILD and LIVE_TEST rules are unchanged.
  4. src/accepted.rs: diff allowed_in_code with classify_set_diff: an added entry is Loosening ("added allowed command"), a removed one is Stricter ("removed allowed command"), so a new entry needs the owner's phase config accept.
  5. src/cmd/init.rs: add a commented line '# allowed_in_code = []  # exact commands that may run in CODE although blocked, such as a generator run through a test target (DEC-048)' after the blocked_in_code line.
  6. README.md: a row for allowed_in_code in the config table after blocked_in_code, and one sentence in the CODE row of the phase table that commands in allowed_in_code are the exception.
  7. tests/guard_rules_tests.rs: with allowed_in_code = ["cargo test -p zephium-desktop --locked export_typescript_bindings"], that exact command (also with outer spaces) is allowed in CODE for both the Bash and the PowerShell tool; cargo test, the same command with an extra argument, "cd x && <entry>" and "<entry> && cargo build" are blocked; todo verify is still blocked.
  8. tests/accepted_tests.rs: adding an entry is a Loosening change, removing one is Stricter.
  9. tests/config_tests.rs: an empty entry is rejected; the key parses.
  10. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: A command equal to an allowed_in_code entry runs in CODE; anything else that matches blocked_in_code stays blocked; adding an entry needs phase config accept.
- verify: cargo test --test guard_rules_tests --test accepted_tests --test config_tests
- attempts: 1
- verified: 2026-12-17
- commit: b049e9d998e7dc51c831cd00b850bdb7e08a1bf8
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-234-claude): done — allowed_in_code added: config, guard exact match, accepted diff, init, README, tests (not run in CODE)
- note (2026-12-17, phase): stuck — verify failed after done: code_still_blocks_what_is_not_exactly_an_allowed_in_code_command | test result: FAILED. 65 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.52s | error: test failed, to rerun pass `--test guard_rules_tests`
- note (2026-12-17, phase): done — verify passed again after give-back

### T-235 · Guard: blocked_in_code and blocked_in_test patterns ignore case on Windows
- status: done
- owner: phase-T-235-claude
- priority: P1 · difficulty: 2 · type: bug · area: guard
- milestone: T-237
- why: Found in the M29 TEST run: the preset patterns are case-sensitive, so CARGO TEST or Cargo Build pass the CODE guard although cmd and PowerShell run cargo for them.
- summary: On Windows, a test or build command typed in different capitals slips past the coding-phase block; the block should ignore case there.
- final: Presets, custom patterns and tests must change together or presets and phase.toml patterns would disagree.
- files: src/presets.rs,src/config.rs,src/guard/rules.rs,tests/guard_rules_tests.rs
- read: src/accepted.rs
- steps:
  1. Read DEC-052 (dossier show DEC-052) and DEC-048.
  2. src/presets.rs compile(): build each pattern with regex::RegexBuilder::new(pattern).case_insensitive(cfg!(windows)).build() instead of Regex::new.
  3. src/config.rs merge_patterns(): the same for the custom blocked_in_code and blocked_in_test patterns, so presets and phase.toml patterns behave alike. Keep the error messages as they are.
  4. Do not change allowed_in_code: it stays an exact, case-sensitive match, so a case variant of an allowed command is now blocked.
  5. Update the doc comments that describe the patterns (src/guard/rules.rs module comment, the PhaseConfig field comments of blocked_in_code and blocked_in_test) with one sentence: on Windows the patterns ignore case. README.md is documented by T-238; do not edit it.
  6. tests/guard_rules_tests.rs: on Windows (#[cfg(windows)]), CARGO TEST, Cargo Test and CARGO BUILD --RELEASE are blocked in CODE for the Bash and the PowerShell tool, and a custom pattern r"\bmake\s+check\b" blocks MAKE CHECK. Add a #[cfg(windows)] test that GENERATOR.to_uppercase() is blocked in CODE although GENERATOR is in allowed_in_code.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: On Windows a test or build command in any capitals is blocked in CODE; allowed_in_code still matches exactly.
- verify: cargo test --test guard_rules_tests
- verified: 2026-12-17
- commit: 906080acd0f7dfd043288010dffd9ead9596e2db
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-235-claude): done — block patterns ignore case on Windows (DEC-052); tests added, verify runs in TEST

### T-236 · test-changed: excluded crates without their own workspace are not test projects (DEC-051)
- status: done
- owner: phase-T-236-antigravity
- priority: P1 · difficulty: 3 · type: bug · area: select
- milestone: T-237
- why: M29 live check on Zephium: vendor/adblock, vendor/wry, vendor/tauri and the other excluded vendored crates add about 150 Rust units to the selection, although cargo test at the workspace root never runs them and their tests may need what the vendored copy lacks.
- summary: Vendored Rust crates that a workspace excludes are tested as if they were the project's own; decide whether they are skipped by default or through a setting.
- final: Discovery change with a real cargo fixture; the steps name every case, but the fixture must reproduce cargo's behaviour.
- files: src/select/rust.rs,tests/select_rust_tests.rs
- read: src/select/mod.rs
- steps:
  1. Read DEC-051 (dossier show DEC-051) and the T-232 change in src/select/rust.rs (git show 8186dd8).
  2. src/select/rust.rs RustGraph::discover: after the workspace root's cargo metadata, read the exclude list of each processed workspace from its Cargo.toml ([workspace] exclude, parsed with the toml crate already in Cargo.toml). A later manifest whose folder equals or lies below an excluded entry (paths normalized like the rest of discover, Windows case-insensitive) is skipped without calling cargo metadata, unless that manifest has a [workspace] table of its own; such a sub-folder workspace stays a project as today, and crates inside it that are its members are covered by its own metadata call.
  3. Keep T-232's rule: a non-member crate inside a known workspace whose cargo metadata call fails is skipped; other failures stay errors.
  4. tests/select_rust_tests.rs: a fixture workspace with members = ["crates/*"], exclude = ["vendor/v", "tools"]: vendor/v is a plain package with a lib test, tools is a folder with its own [workspace] and a member crate with a test. discover returns the root workspace and the tools workspace, and no unit whose package is v.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: A crate in a workspace's exclude list without its own [workspace] yields no units; an excluded folder with its own [workspace] stays a project.
- verify: cargo test --test select_rust_tests
- verified: 2026-12-17
- commit: bceab95a0942b6f2ce59ef968a31d60559a6777c
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-236-antigravity): done — Skipped excluded crates without a [workspace] table in RustGraph::discover while keeping sub-folder workspaces (DEC-051); added fixture tests in tests/select_rust_tests.rs.

### T-237 · [M30] M29 follow-ups: vendored crates, case-blind guard, test_select keys under tracing
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: In Zephium, phase test-changed --dry-run selects no unit from an excluded vendored crate; on Windows CARGO TEST is blocked in CODE like cargo test; with the tracer on, a change to a [test_select] global file selects every unit of its project and a folder in [test_select] ignore yields no project and never selects a unit.
- why: Follow-ups FND-045 and FND-046 from the M29 run, and the open question about the [test_select] keys; decided in DEC-051, DEC-052 and DEC-053.
- summary: Finish what the last milestone uncovered: skip vendored Rust copies, make the coding-phase block ignore capitals on Windows, and make the test selection settings work again with the tracer on.
- commit: 710cbc7
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, claude-opus-5.5): done — Vendored Rust copies are no longer tested, the coding-phase block ignores capitals on Windows, and the test selection settings work with the tracer on.

### T-238 · Traced selection honours [test_select] global and ignore; ignored folders yield no projects (DEC-053)
- status: done
- owner: phase-T-238-claude
- priority: P1 · difficulty: 2 · type: bug · area: select
- milestone: T-237
- why: With the tracer on, [test_select] global, ignore and separate had no effect, so the owner's settings were silently dropped (open question since M25).
- summary: The settings that force or skip tests work again with the tracer on: a global file change runs the whole project, an ignored folder is never tested and never triggers tests.
- final: One selection change across the engine and its caller with the docs; splitting would leave select_traced with half its parameters.
- files: src/select/engine.rs,src/cmd/test_changed.rs,README.md,tests/select_engine_tests.rs,tests/test_changed_tests.rs
- read: src/select/files.rs,src/select/trace.rs,src/config.rs
- steps:
  1. Read DEC-053 (dossier show DEC-053) and DEC-044.
  2. Only the owner's own [test_select] ignore and global entries (config.test_select_ignore(), config.test_select_global()) take part in traced selection. The built-in default ignore list (*.md and the clean_ignore entries) does not: a traced unit that reads a Markdown file must still run when that file changes.
  3. src/select/engine.rs select_traced and select_with_digests: take two new parameters, user_ignore: &[String] and user_global: &[String]. For a unit with a trace: (a) its inputs are static_deps(unit, universe) plus every universe file matching user_global (by files::is_ignored(path, user_global)), so a change to such a file selects it with the usual changed-files reason; (b) in decide, an observation whose path matches user_ignore is left out of the comparison, and static inputs matching user_ignore are left out of the inputs. The untraced path (select, select_with_digests without a trace) keeps its behaviour.
  4. src/cmd/test_changed.rs Plan::build: pass config.test_select_ignore() and config.test_select_global() to select_traced. Right after discovery, drop every project whose dir is not empty and matches config.test_select_ignore() (files::is_ignored(&project.dir, ...)), together with its owners entry, in traced and untraced mode, so no unit of an ignored folder is discovered.
  5. Update every existing caller of select_traced (tests/select_engine_tests.rs and others found with grep) for the new parameters, passing empty slices where the test does not care.
  6. README.md: in the [test_select] part, say that ignore and global also apply with the tracer on (global selects every unit of the project when a matching file changes; ignore drops the folder's projects and never selects a unit for a matching path), that separate only shapes the inputs without the tracer, and that the built-in *.md ignore does not apply to traced units. Also add "on Windows matched without regard to case" to the config table rows of blocked_in_code and blocked_in_test (DEC-052; T-235 changes the code).
  7. tests/select_engine_tests.rs: with a stored trace that read src/a.rs, (1) changing a file that matches user_global = ["config/*.toml"] selects the unit; (2) changing a read file that matches user_ignore = ["fixtures/"] keeps it skipped; (3) changing a read README.md with empty user lists selects it (the default *.md ignore does not apply).
  8. tests/test_changed_tests.rs (or the engine tests if Plan is not reachable): a project under vendor/ is not discovered when ignore = ["vendor/"].
  9. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: With the tracer on, a change to a [test_select] global file selects every unit of its project, a path in [test_select] ignore never selects a unit, a folder in ignore yields no project, and a traced unit still reruns when a Markdown file it read changes.
- verify: cargo test --test select_engine_tests --test test_changed_tests
- verified: 2026-12-17
- commit: 3ec58bf484dafbfb838a17ffabe6c195bbf45dca
- by: Reynan Henry Tandoyo
- note (2026-12-17, claude-opus-5.5): added
- note (2026-12-17, phase-T-238-claude): done — traced selection applies user ignore/global; ignored folders yield no projects; tests added, not run in CODE

### T-239 · [M31] GitHub issues 17 to 21: first test-changed run, empty and re-dispatched lands, test run order, retried tasks at the gate
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: On a repo without pass history, phase test-changed --dry-run in a cycle selects only units whose import-graph inputs changed since the cycle start; phase land finishes a task with no commits of its own and a re-dispatched task whose target moved meanwhile; phase run test runs test_cmd even when deferred checks fail and reports both; the CODE gate passes a landed task that phase's given-back retry closed again; phase needs todo 1.8.0.
- why: GitHub issues 17 to 21 from the owner's projects, and todo 1.8.0 (block --release). DEC-054 decides #17.
- summary: Fix the five new GitHub issues: no full-suite first run, lands that failed for empty or re-dispatched tasks, one test round instead of two, retried tasks no longer stuck at the gate, and the new todo version.
- commit: 6e9685e
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): done — GitHub 17 to 21 fixed: no full-suite first run, empty and re-dispatched lands work, one test round shows every failure, retried tasks pass the gate, todo 1.8.0 required.

### T-240 · test-changed: a unit without pass history runs only when its import-graph inputs changed since the cycle start (DEC-054, GitHub #17)
- status: done
- owner: phase-T-240-claude
- priority: P1 · difficulty: 2 · type: bug · area: select
- milestone: T-239
- why: GitHub #17: the first test-changed run selected every unit (2059 of 2059), the whole suite including old known failures.
- summary: The first run of the changed-tests command no longer runs everything: a test never run before runs only if what it imports changed in this cycle.
- final: One selection rule across the engine and its caller; splitting leaves decide without its change set.
- files: src/select/engine.rs,src/cmd/test_changed.rs,README.md,tests/select_engine_tests.rs,tests/test_changed_tests.rs
- read: src/git.rs,src/state.rs,src/cmd/run.rs,src/select/files.rs
- steps:
  1. Read DEC-054, DEC-044 and DEC-043 (dossier show) and GitHub #17 (gh issue view 17).
  2. src/cmd/test_changed.rs: work out the no-history base: the start_sha of the running cycle (state phase is not OFF or DONE), else the git merge-base of HEAD and the accepted target_branch, else none. The no-history change set is repo.changed_paths(base) plus repo.dirty_paths(), as repository-relative paths with /.
  3. src/select/engine.rs decide: for a unit with no pass record that is not failed, when a change set is given, select it (Reason::New, shown as 'new, changed since <short sha>') only if a key of static_deps(unit, universe) is in the change set (an unresolvable unit already depends on its whole project); otherwise skip it with a new reason shown as 'no history, unchanged since <short sha>'. Without a change set keep today's behaviour (new, selected). Failed units always run.
  4. Thread the change set (for example Option<&NoHistoryBase> with the short sha and a BTreeSet of paths) through select, select_traced and select_with_digests; update every caller (grep tests/ too).
  5. A skipped no-history unit gets no pass record. A selected one gets the normal record (with its trace), so DEC-044 decides from then on.
  6. Report: the --dry-run text and the run summary add one line 'N without history: X selected (changed since <short>), Y skipped (unchanged)'; the JSON data gets no_history: {base, selected, skipped}.
  7. README.md, test-changed part: describe the first run (DEC-054) and its known gap: a test without history that reaches files without importing them (like ruff over src) runs only once its own inputs change.
  8. tests/select_engine_tests.rs: no record and no changed dep -> skipped with the new reason; no record and a changed dep -> selected; a failed unit -> selected; no change set -> selected as new. tests/test_changed_tests.rs: the base falls back to the merge-base with target_branch outside a cycle, if Plan is reachable there.
  9. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: In a cycle, phase test-changed --dry-run on a repo without pass history selects only units whose import-graph inputs changed since the cycle start and lists the rest as 'no history, unchanged since <sha>'; failed units and units with history behave as before.
- verify: cargo test --test select_engine_tests --test test_changed_tests
- verified: 2026-12-18
- commit: 8cd9a66a3b603ca529bfc762a1d3076ab30e5469
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): decided in DEC-054 (dossier show DEC-054); read it first
- note (2026-12-18, phase-T-240-claude): done — first run of test-changed judges units without history by the change set since the cycle start or merge-base (DEC-054)

### T-241 · land: a task with no commits of its own lands as an empty commit, and a re-dispatched task's dry run sees only its own commit (GitHub #18, #21)
- status: done
- owner: phase-T-241-antigravity
- priority: P1 · difficulty: 3 · type: bug · area: land
- milestone: T-239
- why: GitHub #18 and #21: todo done --dry-run refused OUT_OF_SCOPE with other tasks' files, so a no-change probe task and a re-dispatched task could not land and needed owner workarounds.
- summary: Landing works for a task that changed nothing and for a task that was started a second time while other tasks landed.
- final: One land change: the empty-commit path and the re-dispatch reproduction share the same land loop and test fixture; splitting would make two workers edit run_land_with_todo.
- files: src/cmd/land.rs,src/git.rs,tests/land_tests.rs,src/assets/worker.md
- read: src\state.rs,src\gates.rs,src\cmd\dispatch.rs,C;C:\Program Files\Git\Project\todo\src\ops\commit_files.rs
- steps:
  1. Read DEC-037 and DEC-038 (dossier show) and GitHub #18 and #21 (gh issue view 18, gh issue view 21).
  2. Background: todo done --commit <sha> checks only the files that commit changed against its first parent (todo src/ops/commit_files.rs changed_files). After the rebase, a branch with no commits of its own has HEAD at the target tip, which is another task's commit, so todo refuses OUT_OF_SCOPE (#18).
  3. src/git.rs: add a Repo helper that counts the commits of HEAD that the target does not have (git rev-list --count <target>..HEAD) and one that makes an empty commit (git commit --allow-empty -m <message>, the configured identity of the worktree).
  4. src/cmd/land.rs: after rebase_or_refuse, when the branch has no commits of its own, make the empty commit '<task>: no repository change (landed by phase land)' in the worktree, then land as usual (dry run, fast-forward, push, record, todo done under the worker's name, so the CODE gate sees the dispatched agent). The human report says 'no repository change'. A second round of the land loop must not add a second empty commit.
  5. #21: first write a test in tests/land_tests.rs that reproduces it: dispatch record 1 for the task with branch <task> and its worktree at the target tip still present; dispatch record 2 (dispatch --again) with branch <task>-2 and one commit that changes only the task's file; then two commits of other tasks land on the target, changing other files; phase land <task> run from the second worktree must pass the todo dry run and land. If that test fails, find the cause (the worktree, branch or commit the dry run used, the first worktree still at the target tip, or the folder todo runs in) and fix it. Put the cause in the commit message and file it with dossier found.
  6. tests/land_tests.rs: also a branch with no commits lands as one empty commit with that message, todo done runs with the worker's agent name, and a land whose target moved between rounds still adds only one empty commit.
  7. src/assets/worker.md: a task with no repository change (its result is a todo note) still ends with phase land; it lands an empty commit.
  8. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: phase land finishes a task whose branch has no commits of its own as one empty commit under the worker's name, and a re-dispatched task lands although other tasks landed meanwhile; the todo dry run never sees another task's files.
- verify: cargo test --test land_tests
- verified: 2026-12-18
- commit: 65b2fda3ba1569d8a5e260dc0e3e14a3d6704ce0
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): decided in DEC-055 (dossier show DEC-055); read it first
- note (2026-12-18, phase-T-241-antigravity): done — Added empty-commit landing for no-change tasks (#18) and regression test for re-dispatched tasks (#21); cargo fmt and clippy pass.

### T-242 · run test: run test_cmd even when the deferred task checks fail, and report both lists in one run (GitHub #19)
- status: done
- owner: phase-T-242-claude
- priority: P1 · difficulty: 2 · type: bug · area: run
- milestone: T-239
- why: GitHub #19: a failed deferred check stopped phase run test before test_cmd, so the test failures showed only in a second round.
- summary: One test round shows every failure: the task checks and the test suite both run, and the run fails if either failed.
- final: One flow change in run_test and its report; the parts cannot land apart.
- files: src/cmd/run.rs,tests/run_tests.rs,src/assets/orchestrator.md
- read: src/todo_cli.rs,src/steps.rs,README.md
- steps:
  1. Read DEC-029, DEC-030, DEC-038 and DEC-040 (dossier show) and GitHub #19 (gh issue view 19).
  2. src/cmd/run.rs run_deferred_checks: return the failures of the given-back retry and of the deferred wave instead of refusing with deferred_checks_refusal. A todo that cannot run at all (an Err from the verifier) still refuses as now.
  3. phase run test: run test_cmd also when there were such failures. The run fails when test_cmd failed or any deferred or retry check failed: no pass stamp, the cycle stays in TEST, the run record is a fail with its steps.
  4. Report both in one run: the human text lists the failed task checks (task id and its fix, as deferred_checks_refusal does today) and then the test_cmd result; the error message names both, for example 'deferred task checks failed for T-1, T-2 and test_cmd failed with exit 1'. The JSON keeps deferred_checks with its failed list next to the test result.
  5. src/assets/orchestrator.md: one phase run test now lists the failing task checks and the failing tests together; fix all of them, then run it once more.
  6. tests/run_tests.rs: a failing deferred check plus a passing test_cmd -> test_cmd ran, the run failed, nothing stamped, the report names the task; a failing deferred check plus a failing test_cmd -> both in the one report; passing checks -> as before.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: When deferred task checks fail, phase run test still runs test_cmd and reports both failure lists in the same run; the run fails, the cycle stays in TEST and nothing is stamped.
- verify: cargo test --test run_tests
- verified: 2026-12-18
- commit: bb6cadd5d30f85b29a296a5e0c0989a8c610ae01
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): decided in DEC-056 (dossier show DEC-056); read it first
- note (2026-12-18, phase-T-242-claude): done
- note (2026-12-18, phase-T-242-claude): reopened — I closed it with todo done before phase land; reopening so phase land can finish it
- note (2026-12-18, phase-T-242-claude): done — run test runs test_cmd when deferred or retry checks fail; one report lists both

### T-243 · CODE gate: a landed task that phase's given-back retry closed again passes (GitHub #20)
- status: done
- owner: phase-T-243-claude
- priority: P1 · difficulty: 1 · type: bug · area: gates
- milestone: T-239
- why: GitHub #20: after a build bounce, the CODE gate refused six landed tasks because todo verify --retry-given-back had closed them again as agent phase, and its fix (phase dispatch) made no sense.
- summary: Tasks that a worker landed and phase's own retry closed again no longer block the way back from coding to testing.
- files: src/gates.rs,tests/gates_tests.rs
- read: src/state.rs,src/cmd/run.rs
- steps:
  1. Read DEC-016 and DEC-038 (dossier show) and GitHub #20 (gh issue view 20).
  2. src/gates.rs check_dispatched_completions: a done in-scope task whose finisher is not the latest dispatch's agent_name passes when state.lands holds a LandRecord for it whose at is not earlier than that dispatch record's at (the dispatched worker landed it). Compare the RFC 3339 times as parsed times.
  3. Everything else stays: no dispatch record, a finisher that differs with no land, or a land older than a later re-dispatch still blocks with today's message.
  4. tests/gates_tests.rs: finished by phase with a land after the dispatch -> no blocker; finished by the orchestrator's name with that land -> no blocker; finished by phase without a land -> blocker; land older than a later dispatch --again -> blocker.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: The CODE to TEST gate accepts a task that its dispatched worker landed and that phase's given-back retry (or the orchestrator's retry) finished again, and still refuses a task finished by someone else without a land.
- verify: cargo test --test gates_tests
- verified: 2026-12-18
- commit: 6f9bbc64844ae17ca1803de1e7abe47c4cb623d0
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): decided in DEC-057 (dossier show DEC-057); read it first
- note (2026-12-18, phase-T-243-claude): done — CODE gate passes a done in-scope task finished by another name when its dispatched worker landed it no earlier than the latest dispatch (DEC-057, GitHub #20); four tests in tests/gates_tests.rs cover the pass, the orchestrator name, the no-land block and the older-land block; clippy is clean; cargo test runs in TEST.

### T-244 · Require todo 1.8.0; phase defer's fix uses todo block --release so a deferred task holds no files
- status: done
- owner: phase-T-244-antigravity
- priority: P1 · difficulty: 2 · type: chore · area: prereq
- milestone: T-239
- why: todo 1.8.0 (todo GitHub issue 11): todo block --release postpones a task and gives its claim back, so a deferred task no longer keeps its files busy for other workers.
- summary: phase now needs the latest todo, and the command it suggests to park a task frees that task's files.
- final: The minimum version and every fake todo reply in tests/ must change together, or the suite breaks between two lands.
- files: src/prereq.rs,src/cmd/defer.rs,README.md,tests/prereq_tests.rs,tests/e2e_lifecycle.rs,tests/hooks_tests.rs,tests/next_wiring_tests.rs,tests/defer_tests.rs
- read: src/todo_cli.rs,src/assets/orchestrator.md
- steps:
  1. Read DEC-038 (dossier show) and the 1.7.0 and 1.8.0 parts of C:/Project/todo/CHANGELOG.md.
  2. src/prereq.rs: MIN_TODO_VERSION = (1, 8, 0); keep the unit tests consistent (1.8.0 passes, 1.7.0 and 1.6.0 are refused).
  3. src/cmd/defer.rs: the fix for a task that is not blocked becomes 'todo block <id> --note "<why>" --release --agent <agent>'.
  4. README.md: the requirement paragraph says todo 1.8.0 or newer and why (block --release); keep DEC-038 named.
  5. Fake todo replies in tests/ that report running_version 1.6.0 (grep running_version) report 1.8.0; tests/prereq_tests.rs checks that 1.7.0 is refused with a message naming 1.8.0; tests/defer_tests.rs expects --release in the fix if it checks that text.
  6. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: phase refuses todo older than 1.8.0 with prereq_missing naming 1.8.0, and phase defer's fix for a task that is not blocked is todo block --release.
- verify: cargo test --test prereq_tests --test defer_tests
- verified: 2026-12-18
- commit: d7c016e833149c85e49815223cf8ed5a9da128b2
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): decided in DEC-058 (dossier show DEC-058); read it first
- note (2026-12-18, phase-T-244-antigravity): done — Required todo 1.8.0 in prereq, updated phase defer fix to use --release, updated README and test fixtures

### T-245 · dispatch --again records the new worker's worktree, and phase land never lands a stale earlier worktree of the task (GitHub #21 cause)
- status: done
- owner: phase-T-245-antigravity
- priority: P0 · difficulty: 3 · type: bug · area: land
- milestone: T-239
- why: GitHub #21 cause, found in review of T-241: locate_worktree in src/cmd/dispatch.rs matches only a folder or branch equal to the task id, so after dispatch --again (Orca names the new worktree <task>-2) it records the first worker's worktree, and phase land lands that stale branch. With T-241's empty commit that would close the task as an empty land and drop the real work.
- summary: A task started a second time lands the second worker's work, never the first worker's leftover folder.
- final: Dispatch recording and the land refusal are one fix for one scenario; the tests share the two-worktree fixture.
- files: src/cmd/dispatch.rs,src/cmd/land.rs,tests/dispatch_tests.rs,tests/land_tests.rs
- read: src/state.rs,src/git.rs,src/worktree_ops.rs
- steps:
  1. Read DEC-024, DEC-037 and DEC-055 (dossier show), GitHub #21 (gh issue view 21) and the T-241 commit 65b2fda.
  2. src/cmd/dispatch.rs locate_worktree: without a receipt path, also match a folder or branch last segment of the form <id_lower>-<number> (Orca's suffix for a second worktree). Never pick a worktree whose path is already in an earlier dispatch record of the same task in this cycle; among the rest prefer the folder match, then the branch match. Pass the earlier records' paths in from the caller.
  3. src/cmd/land.rs find_worktree: when phase land runs in a linked worktree (here is not the main checkout) whose root differs from the recorded worktree_path, refuse with a message that names both folders and says the dispatch record points to another worktree of the task (fix: phase status). Never land a worktree other than the one the command runs in when run from a linked worktree.
  4. src/cmd/land.rs, the T-241 empty-commit path: make the empty commit only when phase land runs inside that worktree (here's root is the worktree root). Run from the main checkout with a branch that has no commits of its own, refuse: 'the task branch has no commits of its own; run phase land from the task worktree to land it as a no-change task' (DEC-055 stays for the worker's own land).
  5. tests/dispatch_tests.rs: a first worktree t-x (recorded by dispatch 1) and a second t-x-2 exist; dispatch --again without a receipt records t-x-2 and its branch.
  6. tests/land_tests.rs: the #21 scenario with the stale record: record 2 still names the first worktree, phase land runs from the second worktree -> refused naming both folders, nothing landed; phase land from the main checkout on a branch with no commits -> refused, no empty commit.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: After dispatch --again, phase records the second worker's worktree, and phase land never lands or empty-commits a worktree other than the one it runs in; the #21 scenario lands the second worker's commit.
- verify: cargo test --test dispatch_tests --test land_tests
- verified: 2026-12-18
- commit: cf6d66c21c7d275d299ae156939d51834335ffbb
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, phase-T-245-antigravity): done — Updated locate_worktree to match numbered suffixes and skip earlier dispatch worktrees, guarded find_worktree against landing a different worktree when run from a linked worktree, restricted empty commits to in-worktree lands, and added dispatch and land tests

### T-246 · [M32] GitHub #22: configured commands run with a console like a terminal; set --force explains the missing test stamp
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase run test starts test_cmd sharing phase's console (no CREATE_NO_WINDOW) when phase has one, and phase set --force past TEST says that run build needs a test stamp and how to get one; released as v0.8.1 for the Zephium agent to check.
- why: GitHub #22 from Zephium: a Vitest+Playwright browser test fails only under phase. DEC-060.
- summary: Tests started by phase see a console as they do from a terminal, and a forced phase move explains what is still missing.
- commit: 91e3dfd
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): done — GitHub 22: commands share phase's console when it has one; set --force names the missing stamps. Not reproducible here: a Vitest browser probe passed under 0.8.0 too; the Zephium agent checks.

### T-247 · set --force past TEST says that run build needs a test stamp and how to get one (GitHub #22)
- status: done
- owner: phase-T-247-claude
- priority: P1 · difficulty: 1 · type: feature · area: lifecycle
- milestone: T-246
- why: GitHub #22: after phase set build --force, phase run build refused for the missing test stamp, and nothing had said so.
- summary: A forced move past testing tells the owner that the build step still needs a passing test run.
- files: src/cmd/lifecycle.rs,tests/lifecycle_tests.rs
- read: src/gates.rs,src/state.rs
- steps:
  1. Read DEC-014 and DEC-019 (dossier show) and GitHub #22 (gh issue view 22).
  2. src/cmd/lifecycle.rs run_set (phase set <phase> --force): when the target is BUILD, LIVE_TEST or DONE and the state has no fresh passing test stamp (use the same freshness check the gates use; grep check_stamp_gate in src/gates.rs), add lines to the human report: 'note: there is no fresh passing test stamp; phase run build refuses without one.' and 'to get one: phase set test --force --reason "<why>", then phase run test (green), then phase advance'. Likewise for LIVE_TEST and DONE when the build stamp is missing: name phase run build. Put the same notes in the JSON data as a warnings list.
  3. tests/lifecycle_tests.rs: set --force to BUILD without a test stamp prints the note; with a fresh passing test stamp it does not. Follow how the existing set tests reach the owner check (grep set_force or require_owner in tests).
  4. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: phase set build --force without a fresh passing test stamp prints that phase run build needs one and the commands to get it; with a fresh stamp it prints no such note.
- verify: cargo test --test lifecycle_tests
- verified: 2026-12-18
- commit: 1051c3d443287ebaf04f5ed29094a49f8bd694c5
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided with DEC-060's milestone (GitHub #22); read DEC-060 for context.
- note (2026-12-18, phase-T-247-claude): done — set --force notes the missing test or build stamp and how to get one (GitHub #22); tests in tests/lifecycle_tests.rs

### T-248 · runner: share phase's console with configured commands when phase has one; CREATE_NO_WINDOW only without a console (DEC-060, GitHub #22)
- status: done
- owner: phase-T-248-claude
- priority: P1 · difficulty: 2 · type: bug · area: runner
- milestone: T-246
- why: GitHub #22: a headless browser test passed from a terminal and failed under phase run test every time; phase started test_cmd with CREATE_NO_WINDOW, so it had no console.
- summary: Commands phase runs see the same console a terminal gives them; no window pops up when phase has none.
- final: One process-start rule in the runner with its windows-sys feature, probe test and doc line; it cannot be split.
- files: src/runner.rs,tests/runner_tests.rs,README.md,Cargo.toml
- read: src/cmd/run.rs,src/select/js_run.rs,Cargo.toml
- steps:
  1. Read DEC-060 and DEC-011 (dossier show) and GitHub #22 (gh issue view 22).
  2. src/runner.rs, Windows shell_command: decide once per process (a std::sync::OnceLock<bool>) whether phase is attached to a console: windows_sys GetConsoleProcessList with a small buffer returns more than 0, or GetConsoleWindow is not null (if the windows_sys Win32_System_Console feature is missing in Cargo.toml, report it with todo stuck; Cargo.toml is not in this task's files). With a console, pass no CREATE_NO_WINDOW flag, so the shell and its children share phase's console as from a terminal. Without one, keep CREATE_NO_WINDOW. stdin stays Stdio::null and the job object stays.
  3. Update the module doc comment at the top of src/runner.rs (it says every command starts with CREATE_NO_WINDOW) to the new rule.
  4. tests/runner_tests.rs (#[cfg(windows)]): run a command through run_shell whose exit code is 0 only with a console (for example: powershell -NoProfile -Command "[Console]::WindowWidth | Out-Null", or mode con); assert it succeeds when the test process itself has a console, and skip the assertion with an eprintln when it has none (check with the same helper, made pub, or a local copy). Output capture through the pipes must keep working.
  5. README.md: where the runner or the test_cmd start is described (grep CREATE_NO_WINDOW or cmd /D /S /C), say commands share phase's console when it has one (DEC-060).
  6. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: Under phase run test, test_cmd runs attached to phase's console (a console query in the command succeeds) when phase has a console, output is still captured, and without a console no window appears (CREATE_NO_WINDOW).
- verify: cargo test --test runner_tests
- verified: 2026-12-18
- commit: 57e0e183131d8d26e09ae18a31c0c6d6659a3932
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Cargo.toml is in the files now: add "Win32_System_Console" to the windows-sys features yourself (no todo stuck needed for that). Decided in DEC-060.
- note (2026-12-18, phase-T-248-claude): done — runner shares phase's console when it has one; CREATE_NO_WINDOW only without; Win32_System_Console feature added; test added (not run in CODE)

### T-249 · [M33] GitHub #23-#27: land keeps a merge resolution, adopt hand-closed tasks, quick checks before land, test stages that stop early
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: A worker that merged the target into its branch lands without the conflict coming back; a task the orchestrator closed by hand can be adopted with a reason instead of reopened; workers run the configured land check (with the changed files) before landing; phase run test runs configured stages in order and stops at the first failing one before the deferred checks and test_cmd; the guard and playbooks point to allowed_in_code for generators. Released as v0.9.0.
- why: GitHub #23 to #27 from the Zephium orchestrator after batches 30 and 31: repeated land conflicts, a gate the playbook contradicts, broken code reaching a 30 to 45 minute TEST, generator tasks deferred a cycle.
- summary: Fewer wasted TEST runs and fewer dead ends for workers and the orchestrator.
- commit: dc8871c
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): done — GitHub 23-27: land squashes merged branches, phase adopt, land check env and --check, test stages, generator hint and playbooks; live-tested in a scratch repo; follow-up T-256 filed

### T-250 · land: a branch that merged the target is squashed onto the merge base first, so the merge resolution is kept (GitHub #23)
- status: done
- owner: phase-T-250-claude
- priority: P1 · difficulty: 3 · type: bug · area: land
- milestone: T-249
- why: GitHub #23: a worker resolved a land conflict by merging the target into its branch; phase land rebased commit by commit, dropped the merge and the same conflict came back. Two workers hit it in one batch.
- summary: A conflict a worker already resolved by merging main stays resolved when it lands.
- files: src/cmd/land.rs,src/git.rs,tests/land_tests.rs,tests/git_tests.rs
- read: src/cmd/land.rs,src/git.rs,tests/land_tests.rs
- steps:
  1. Read GitHub #23 (gh issue view 23), DEC-037 and the M33 decisions (dossier status; dossier show <id>).
  2. src/git.rs: add Repo::merge_commits_since(target) -> Vec<String> (git rev-list --merges <target>..HEAD), Repo::merge_base(a, b) if it does not exist yet, and Repo::squash_onto(base, message): create one commit with HEAD's tree and parent <base> (git commit-tree HEAD^{tree} -p <base> -F <message file or stdin>) and move the current branch to it with git reset --soft <new> (the index and working tree already hold that tree). Reject option-like arguments as the other helpers do.
  3. src/cmd/land.rs, before rebase_or_refuse: when the task branch has a merge commit in <target>..HEAD, squash the branch onto merge-base(HEAD, target) with a message made of the task's own non-merge commits since the merge base, oldest first (first subject as the first line, the others as body lines; keep the task ID prefix of the first subject, or prefix '<task>: ' when it has none). Print one line saying the branch was squashed and why. Then rebase as now: the merged-in target changes are part of the merge base, so only the task's resolved changes are replayed.
  4. A squash that leaves no change compared with the merge base must end in the existing no-change path (empty commit by phase land, GitHub #18), not in an error.
  5. In the land-conflict refusal, extend the hint: the orchestrator may have the worker resolve it in the worktree (git rebase <target>, resolve, git add, git rebase --continue, then phase land again); merging the target into the branch works too, because phase land squashes such a branch first. Keep the todo stuck fix line.
  6. tests/land_tests.rs: a task branch with one commit that conflicts with a later target commit, resolved by merging the target into the branch: phase land lands it with no conflict, the target gets one task commit (not the merge) whose tree has the resolution, and todo done --dry-run sees one commit. Also: a merged branch whose target moved again without touching the same lines lands; a merge that leaves no own change lands as the no-change commit. tests/git_tests.rs: squash_onto and merge_commits_since.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: A task branch that merged the target to resolve a conflict lands with phase land as one commit on the target holding the resolution; the conflict does not come back; branches without merge commits land exactly as before.
- verify: cargo test --test land_tests --test git_tests
- verified: 2026-12-18
- commit: 7e5aacb1908797e2220b496d0f8fbce77927def6
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided in DEC-061.
- note (2026-12-18, phase-T-250-claude): done — phase land squashes a branch with merge commits onto merge-base(HEAD, target) before rebasing (DEC-061); new Repo helpers merge_commits_since, merge_base, own_commit_subjects, same_tree, squash_onto; conflict hint explains rebase/merge resolution; tests in land_tests and git_tests (not run in CODE)

### T-251 · phase adopt <id> --reason: a task the orchestrator finished by hand passes the dispatch-record gate with a recorded reason (GitHub #24)
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature · area: gates
- milestone: T-249
- why: GitHub #24: the orchestrator playbook allows closing a task by hand with --defer-verify in CODE, but the gate then refuses it for having no dispatch record, phase dispatch refuses done tasks and phase defer refuses non-blocked tasks; the only way out was reopening and redoing the work.
- summary: The orchestrator can say why a finished task needed no worker, and the cycle goes on instead of redoing the work.
- files: src/cmd/adopt.rs, src/cli.rs, src/cmd/mod.rs, src/state.rs, src/gates.rs, src/cmd/status.rs, tests/adopt_tests.rs, tests/gates_tests.rs, tests/state_tests.rs
- read: src/cmd/defer.rs,tests/defer_tests.rs,src/gates.rs,src/state.rs
- steps:
  1. Read GitHub #24 (gh issue view 24), DEC-015, DEC-016, DEC-057 and the M33 decisions (dossier status; dossier show <id>).
  2. src/state.rs: add Adoption { task_id, title, phase, reason, at } and CycleState::adopted: Vec<Adoption> with serde default and skip_serializing_if = Vec::is_empty, so existing state files and their integrity hashes still read unchanged.
  3. src/cmd/adopt.rs, modelled on src/cmd/defer.rs (run and run_in with a TodoInspector): phase adopt <id> --reason <text>. Allowed while the cycle is in CODE or TEST. Refuse unless the task is in scope, todo shows it done, it is not a milestone, the cycle has no dispatch record for it, and it is not adopted yet; refuse an empty reason. Record the adoption and an 'adopt' journal entry through StateStore::mutate_locked_with_journal. Human report and --json envelope as the other commands; next: phase status.
  4. src/cli.rs and src/cmd/mod.rs: wire the Adopt subcommand (name 'adopt').
  5. src/gates.rs check_dispatched_completions: an adopted task passes the 'finished without a phase dispatch record' case (only that case; a task with a dispatch record finished by someone else is not helped by an adoption). Change that blocker's fix line to: phase adopt <id> --reason "<why no worker was needed>" (phase dispatch refuses done tasks).
  6. src/cmd/status.rs: list adoptions (task, reason) next to the deferred tasks, human and JSON.
  7. tests/adopt_tests.rs: adopt a hand-closed in-scope task and the gate blocker goes away; refusals for an open task, a dispatched task, a milestone, an out-of-scope task, a second adopt, an empty reason, and a cycle in BUILD. tests/gates_tests.rs: the new fix line.
  8. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: After todo done <id> --commit HEAD --defer-verify by the orchestrator in CODE, phase adopt <id> --reason clears the dispatch-record blocker, the adoption is journaled and shown in phase status, and the blocker's fix names phase adopt.
- verify: cargo test --test adopt_tests --test gates_tests
- attempts: 1
- verified: 2026-12-18
- commit: e7c4115dded2f5f811e38923cd4553314f140227
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided in DEC-062.
- note (2026-12-18, claude-opus-5.5): Allowed: add only 'adopted: Vec::new(),' to literal CycleState constructions in tests/*.rs that fail to compile (state_tests.rs and any other); no other changes to those files.
- note (2026-12-18, phase-T-251-antigravity): done — Implemented phase adopt <id> --reason (Adoption state, adopt command & CLI, gate bypass for missing dispatch record + updated fix hint, status display, adopt_tests and gates_tests); cargo fmt and cargo clippy --all-targets -- -D warnings clean.
- note (2026-12-18, phase): stuck — verify failed after done: code_to_test_skips_milestones_but_still_refuses_undispatched_tasks | test result: FAILED. 43 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.01s | error: test failed, to rerun pass `--test gates_tests`
- note (2026-12-18, phase): done — verify passed again after give-back

### T-252 · land check gets the task and its changed files; phase land <id> --check runs it before landing (GitHub #25)
- status: done
- owner: phase-T-252-antigravity
- priority: P1 · difficulty: 2 · type: feature · area: land
- milestone: T-249
- why: GitHub #25: in one batch all 7 TEST failures (clippy, typecheck, unit mistakes) would have been caught in minutes before landing, but workers only had cargo check at land and no way to run the configured check before land.
- summary: Workers can run the project's quick checks on just what they changed before they land, and land runs the same checks.
- depends: T-250
- files: src/cmd/land.rs,src/cli.rs,tests/land_tests.rs,README.md
- read: src/cmd/run.rs,src/git.rs,src/config.rs
- steps:
  1. Read GitHub #25 (gh issue view 25), DEC-037 and the M33 decisions (dossier status; dossier show <id>).
  2. src/cmd/land.rs run_land_check: run land_check_cmd with PHASE_TASK=<task id> and the files the rebased branch changes against the target (git diff --name-only <target>...HEAD) in PHASE_CHANGED_FILES, PHASE_CHANGED_FILES_PATH (a file under the phase run directory, named for the task) and PHASE_CHANGED_FILES_TRUNCATED, built with run::changed_list_env as phase run test does (make it or a small helper pub(crate) if needed; src/cmd/run.rs is read-only here, report with todo stuck if a change there is unavoidable).
  3. src/cli.rs LandArgs: add --check. phase land <id> --check runs only the land check in the task worktree on its current state: no rebase, no todo, no fast-forward, no push, no journal entry. Its changed files are the committed changes since merge-base(HEAD, target) plus uncommitted and untracked paths. Exit 0 and 'land check passed' on success; on failure a command_failed error naming the command and exit code, with the hint to fix the task's files and run it again. With no land check configured (and no preset default) say so and exit 0.
  4. tests/land_tests.rs: the land check sees PHASE_TASK and PHASE_CHANGED_FILES (a check script that writes them to a file); --check runs the check without moving the target or the branch, sees an uncommitted file, fails with exit 1 when the check fails, and passes with no check configured.
  5. README.md, land_check_cmd row and the phase land section: the variables, phase land <id> --check, and an example that runs fmt, clippy and the unit tests of the changed crates (the land check runs inside phase, so the guard does not judge its inner commands; the owner chooses what it runs).
  6. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: phase land <id> --check runs the configured land check in the worktree with PHASE_TASK and PHASE_CHANGED_FILES and changes nothing else; phase land passes the same variables to the land check after the rebase.
- verify: cargo test --test land_tests
- verified: 2026-12-18
- commit: 508eeef5379173bc6b5827d919d0ca26e4ee0cde
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided in DEC-063.
- note (2026-12-18, phase-T-252-antigravity): forced claim (files held by T-251, T-253)
- note (2026-12-18, phase-T-252-antigravity): done — land check gets PHASE_TASK and changed files env vars; added phase land <id> --check; updated tests and README (GitHub #25)

### T-253 · phase run test runs configured test stages in order and stops at the first failing one, before the deferred checks and test_cmd (GitHub #27)
- status: done
- owner: phase-T-253-claude
- priority: P1 · difficulty: 3 · type: feature · area: run
- milestone: T-249
- why: GitHub #27: a one-minute typecheck or fmt failure was followed by 30 to 45 minutes of browser suites, and the deferred task checks compiled for 25 minutes first; every fix cost a full run.
- summary: A test run that fails in its first minute stops there, so a quick mistake costs a minute instead of most of an hour.
- files: src/config.rs,src/accepted.rs,src/cmd/run.rs,src/cmd/init.rs,tests/run_tests.rs,tests/config_tests.rs,README.md
- read: src/steps.rs,src/runner.rs,tests/accepted_tests.rs
- steps:
  1. Read GitHub #27 (gh issue view 27), DEC-029, DEC-030, DEC-038, DEC-056 and the M33 decisions (dossier status; dossier show <id>).
  2. src/config.rs: optional [[test_stages]] tables with name and cmd. Validate on load: name non-empty, only letters, digits, '-' and '_', unique; cmd non-empty. test_cmd stays required for phase run test.
  3. src/accepted.rs: any change to test_stages (added, removed, renamed, command changed) is a loosening change the owner accepts, as a change to test_cmd is.
  4. src/cmd/run.rs, phase run test: run the stages first, in the configured order, each with the same run options and environment as test_cmd (changed-file variables included) plus PHASE_STAGE=<name>. A failing stage stops the run: the given-back retry, the deferred checks and test_cmd do not run; the run is recorded failed like a failing test_cmd (the stamp, run record and rerun warning behave as now), and the error names the stage, its exit code and that the deferred checks and test_cmd did not run. When every stage passes, go on exactly as today (retry, deferred wave, test_cmd; test_cmd still runs when deferred checks fail, DEC-056). PHASE-STEP lines from stages count as steps of the run.
  5. Report: a progress line per stage before it starts, and a 'stage <name>: passed|failed in <duration>' line; JSON data gets stages: [{name, cmd, passed, exit_code, seconds}] (empty array with no stages). Without stages the output is unchanged.
  6. src/cmd/init.rs template: a commented [[test_stages]] example (name = "quick").
  7. tests: config validation (bad name, duplicate, empty cmd); run order stage -> deferred -> test_cmd; a failing first stage skips the second stage, the deferred wave and test_cmd and records a failed run; PHASE_STAGE is set; accepted: a test_stages change needs the owner's accept.
  8. README.md: a Test stages section with an example (quick: fmt, clippy, typecheck, lint; then test_cmd runs the long suites), and the config table row. Stages run one after another; there is no parallel mode.
  9. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: With [[test_stages]] configured, phase run test runs the stages in order before the deferred checks and test_cmd; the first failing stage stops the run and records it failed; without stages nothing changes.
- verify: cargo test --test run_tests --test config_tests --test accepted_tests
- verified: 2026-12-18
- commit: 4c4fa1e625a72449734af9f875b10b9ab0540ade
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided in DEC-064.
- note (2026-12-18, phase-T-253-claude): done — test_stages in phase.toml run in order before the retry, deferred wave and test_cmd; first failing stage stops and records a failed run; PHASE_STAGE set; data.stages; any change loosening; README + init template; fmt/clippy clean, tests deferred to TEST

### T-254 · Guard hint names allowed_in_code for generators; playbooks: check before land, no lint suppressions, land conflicts, phase adopt, stages (GitHub #24 #25 #26)
- status: done
- owner: phase-T-254-claude
- priority: P2 · difficulty: 2 · type: docs · area: playbooks
- milestone: T-249
- why: GitHub #26: allowed_in_code (DEC-048) already lets an exact generator command run in CODE, but nothing pointed the Zephium orchestrator to it. GitHub #25: workers added #[allow(dead_code)] because nothing said checks run. GitHub #24: the orchestrator playbook and the gate disagreed.
- summary: The refusal and the playbooks tell agents the way that works, instead of leaving them to find it.
- depends: T-250,T-251,T-252,T-253
- files: src/guard/rules.rs,tests/guard_rules_tests.rs,src/assets/worker.md,src/assets/orchestrator.md,README.md
- read: src/cmd/land.rs,src/cmd/adopt.rs,src/cmd/run.rs,README.md
- steps:
  1. Read GitHub #24, #25, #26 (gh issue view), DEC-048 and the M33 decisions (dossier status; dossier show <id>), and what T-250 to T-253 landed (git log).
  2. src/guard/rules.rs, the CODE block refusal: add to the hint that a generator run through a test target (an exact command) can be listed in allowed_in_code in phase.toml, which the owner accepts. tests/guard_rules_tests.rs: assert the hint.
  3. src/assets/worker.md: before phase land, run phase land <id> --check when the project has a land check, and fix what it reports; never add lint or type suppressions (#[allow(...)], eslint-disable, @ts-ignore, @ts-expect-error, # noqa, # type: ignore, // ignore:) to get a check to pass unless the brief asks for it: fix the cause or report with todo stuck. Land conflict: still report it; when the orchestrator asks you to resolve it: git rebase <target>, resolve, git add, git rebase --continue, phase land again (merging the target into the branch also works: phase land squashes such a branch first).
  4. src/assets/orchestrator.md: line about closing a task by hand in CODE: follow it with phase adopt <id> --reason "<why no worker was needed>" or the dispatch-record gate refuses; how to have a worker resolve a land conflict (as above); a task that regenerates files through a test-named command needs that exact command in allowed_in_code (owner accepts) or it waits for TEST; test stages and the land check as the places for quick checks.
  5. README.md: phase adopt (command list and the dispatch-record paragraph), the land squash of merged branches in the phase land section, and a sentence under allowed_in_code that generators are its intended use.
  6. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: The CODE refusal mentions allowed_in_code; phase help worker and phase help orchestrator describe phase land --check, no suppressions, land conflict resolution, phase adopt and test stages, matching the code.
- verify: cargo test --test guard_rules_tests --test skill_tests
- verified: 2026-12-18
- commit: 8b72b6d55de67f30aed653a038bb2a81c16b0f37
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided in DEC-065 (and DEC-061..DEC-064 for what the playbooks describe).
- note (2026-12-18, phase-T-254-claude): done — CODE guard hint names allowed_in_code; worker and orchestrator playbooks and README updated (check before land, no suppressions, land conflicts, phase adopt, stages); tests deferred to TEST

### T-255 · [M34] M33 live-test follow-up: tasks added and closed by hand during a cycle are checked by the dispatch-record gate
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: The CODE -> TEST dispatch-record gate also checks in-scope tasks created after phase start, so a task added and closed by hand mid-cycle needs a dispatch or phase adopt like any other; released with M33 as v0.9.0.
- why: Found in the M33 live test: TodoCli has no finished_this_cycle, so the gate only looks up dispatched, scope_only and open-at-start tasks.
- summary: A task added during a cycle cannot skip the worker rule by being closed by hand.
- commit: 765a6df
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): done — gate looks up tasks created after phase start; live-tested: a hand-closed mid-cycle task blocks until adopted

### T-256 · Dispatch-record gate looks up tasks created after phase start (numbers above start_max_task_id)
- status: done
- owner: phase-T-256-claude
- priority: P1 · difficulty: 2 · type: bug · area: gates
- milestone: T-255
- why: M33 live test: a task added during the cycle and closed by hand with todo done --defer-verify, with no dispatch and no adoption, passed the CODE -> TEST gate unseen, because TodoCli does not implement finished_this_cycle and the gate only looks up dispatched, scope_only and open_at_start IDs.
- summary: Closing a task by hand that was added mid-cycle is caught like any other hand-closed task.
- files: src/gates.rs,tests/gates_tests.rs
- read: src/state.rs,src/todo_cli.rs,tests/lifecycle_tests.rs
- steps:
  1. Read DEC-016, DEC-062 (dossier show) and check_dispatched_completions in src/gates.rs.
  2. In check_dispatched_completions: when state.start_max_task_id is Some(start), also add to ids_to_lookup every ID T-<n> for n from start+1 to todo.max_task_id() inclusive, written as todo writes IDs (T- plus at least three digits, e.g. T-007, T-256). Cap the range at 500 IDs and look up only the highest 500 when more were created. A lookup that todo reports as missing (a gap in the numbers) is ignored unless the task was dispatched, as now. A max_task_id error must not hide the other blockers: on error skip this extra lookup.
  3. Everything else stays: milestones, out-of-scope, deferred and adopted tasks pass; open tasks are not this check's business.
  4. tests/gates_tests.rs: with a fake todo, a task created after start (number above start_max_task_id), in scope, done, no dispatch record, gives the 'finished without a phase dispatch record' blocker with the phase adopt fix; adopted it passes; a created-in-cycle milestone passes; a created task outside scope_only passes; start_max_task_id None changes nothing.
  5. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: phase advance from CODE refuses while a task created during the cycle was closed by hand without a dispatch record or adoption, and passes once it is adopted.
- verify: cargo test --test gates_tests
- verified: 2026-12-18
- commit: 7d8216eff1fd427a26352e0011f6c62ef96e4dee
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, phase-T-256-claude): done — Gate looks up IDs above start_max_task_id (cap 500); 6 new gates_tests

### T-257 · [M35] Cycle time per phase: CODE, TEST, BUILD and LIVE_TEST durations from the journal
- status: done
- owner: claude-opus-5.5
- priority: P2 · type: milestone
- goal: phase status shows the running cycle's time per phase, reaching DONE and phase finish print the cycle's time per phase and total, and phase log --cycles lists recent cycles with their phase times and run counts; all computed from the existing journal, so past cycles are included. Released as v0.10.0.
- why: The owner wants to see how long each part of a cycle takes (asked 2026-12-18).
- summary: See where a cycle's time goes: coding, testing, building or live testing.
- commit: f626b95
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): done — cycle time per phase from the journal in status, DONE, finish and phase log --cycles; checked on this repo's 30 cycles

### T-258 · timing: compute each cycle's time per phase from the journal
- status: done
- owner: phase-T-258-claude
- priority: P2 · difficulty: 2 · type: feature · area: status
- milestone: T-257
- why: M35: the per-phase durations of every cycle, past ones included, follow from the journal's start and transition entries; one pure module keeps the rules in one place for status, DONE, finish and log.
- summary: One place that works out how long each cycle spent in CODE, TEST, BUILD and LIVE_TEST.
- files: src/timing.rs,src/lib.rs,tests/timing_tests.rs
- read: src/state.rs,src/cmd/lifecycle.rs,src/cmd/run.rs
- steps:
  1. Read the M35 decision (dossier status; dossier show <id>) and how the journal entries look: JournalEntry in src/state.rs; start (details.cycle_id), advance, back, set and off (details.from and details.to), run_test, run_build and run_live_check.
  2. src/timing.rs: pub fn cycle_times(entries: &[JournalEntry], now: chrono::DateTime<Utc>) -> Vec<CycleTimes>, oldest cycle first. CycleTimes: cycle_id (Option<String>), started_at, ended_at (Option: the time the cycle reached DONE or was turned off), current (Option<PhaseKind>: the phase it is in while it still runs), seconds per phase for CODE, TEST, BUILD and LIVE_TEST (always all four, 0 when never entered), total seconds (the sum of the four), and the number of run_test, run_build and run_live_check entries inside the cycle. Serialize with serde for --json.
  3. Rules: a start entry opens a cycle in CODE. advance, back and set move it to details.to and add the elapsed time to the phase it left; going back to a phase adds to that phase's total. Reaching DONE or OFF ends the cycle at that time (DONE and OFF themselves are not counted). A new start while a cycle is still open ends the open one at that start. An open cycle's current phase counts until now. Entries before the first start, entries with an unreadable time or an unknown to-phase, and unknown actions are skipped, never an error. A negative interval (clock change) counts as 0.
  4. pub fn format_duration(seconds: f64) -> String: '45s' under a minute, '10m40s' under an hour, '1h02m' from an hour on.
  5. src/lib.rs: pub mod timing.
  6. tests/timing_tests.rs: a straight cycle; a cycle that went BUILD -> CODE and back (CODE summed); a running cycle counted to now with current set; a start without DONE followed by another start; an off; run counts; skipped bad entries; format_duration edges (0, 59.9, 60, 3599, 3600, 3725).
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: cycle_times turns a journal into per-cycle CODE, TEST, BUILD and LIVE_TEST durations, totals and run counts by the stated rules, including returns to a phase and a running cycle.
- verify: cargo test --test timing_tests
- verified: 2026-12-18
- commit: 680aec69be4bbdce0f7e93537929188798547a62
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided in DEC-066.
- note (2026-12-18, phase-T-258-claude): done — timing module with cycle_times and format_duration; clippy clean, tests run in TEST

### T-259 · Show cycle time per phase in phase status, at DONE, in phase finish and in phase log --cycles
- status: done
- owner: phase-T-259-antigravity
- priority: P2 · difficulty: 2 · type: feature · area: status
- milestone: T-257
- why: M35: the owner wants to see how long each part of a cycle takes; T-258 computes it, this task shows it where the orchestrator and the owner look.
- summary: The time per phase appears in status, at the end of a cycle, and in a list of recent cycles.
- depends: T-258
- files: src/cli.rs, src/cmd/lifecycle.rs, src/cmd/status.rs, src/cmd/finish.rs, tests/cycle_time_tests.rs, README.md, tests/lifecycle_tests.rs
- read: src/timing.rs,src/state.rs,tests/lifecycle_tests.rs,tests/finish_tests.rs
- steps:
  1. Read the M35 decision (dossier status; dossier show <id>) and src/timing.rs from T-258.
  2. src/cmd/status.rs: while a cycle exists (not OFF), one human line 'Time: CODE 10m40s · TEST 4m12s (now) · BUILD 0s · LIVE_TEST 0s · total 14m52s' for the current cycle (the last CycleTimes), using timing::format_duration; mark the current phase with (now); after DONE no (now). JSON: data.time with the CycleTimes value. A journal that cannot be read leaves the line out, never fails status.
  3. src/cmd/lifecycle.rs: the advance report that reaches DONE adds 'Cycle time: CODE … · TEST … · BUILD … · LIVE_TEST … · total …' and data.cycle_time. phase log --cycles (new flag in src/cli.rs LogArgs; --limit applies to cycles, newest last): one row per cycle with its start date and time (UTC, minutes), the four phase times, total, 'tests N, builds N, live N', and '(running, in <PHASE>)' or '(off)' where it applies; data.cycles holds the CycleTimes list. Without --cycles phase log is unchanged.
  4. src/cmd/finish.rs: the finish report adds the same 'Cycle time:' line for the cycle it finishes, and data.cycle_time.
  5. tests/cycle_time_tests.rs: through the real commands in a temp repo (as tests/lifecycle_tests.rs does): status shows the Time line with (now); advancing to DONE prints Cycle time; phase log --cycles lists the cycle with run counts and --json has data.cycles; finish prints Cycle time. Do not assert exact durations other than their format.
  6. README.md: in the phase status, phase log and phase finish sections, the time lines and phase log --cycles; say the times come from the journal, so cycles from before this version are included.
  7. cargo fmt and cargo clippy --all-targets -- -D warnings; commit with the task ID; finish as the worker rules say. Never run cargo test in CODE.
- accept: phase status shows the running cycle's time per phase, reaching DONE and phase finish print the cycle time, and phase log --cycles lists past cycles with phase times, totals and run counts, human and --json.
- verify: cargo test --test cycle_time_tests
- verified: 2026-12-18
- commit: 6e1e4bcba8ba1bf9de4944f0e5b92c3e45b6baf5
- by: Reynan Henry Tandoyo
- note (2026-12-18, claude-opus-5.5): added
- note (2026-12-18, claude-opus-5.5): Decided in DEC-066.
- note (2026-12-18, claude-opus-5.5): Allowed: add only 'cycles: false' to LogArgs literals in tests/*.rs that fail to compile (lifecycle_tests.rs:332 and any other); nothing else in those files.
- note (2026-12-18, phase-T-259-antigravity): files added: tests/lifecycle_tests.rs — coordinator approved adding cycles: false to LogArgs literal
- note (2026-12-18, phase-T-259-antigravity): done — Show cycle time per phase in status, DONE, finish and log --cycles; clippy clean, tests deferred to TEST

### T-260 · Build the worker models per level into phase.exe
- status: done
- owner: phase-T-260-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-261
- why: The owner wants one place for the models instead of a copy in every phase.toml
- summary: The models for levels 1 to 4 live in phase.exe, so installing a new phase changes them in every project at once.
- files: src/levels.rs, src/lib.rs, src/config.rs, src/state.rs, src/accepted.rs, src/cmd/init.rs, src/cmd/status.rs, src/cmd/dispatch.rs, src/cmd/lifecycle.rs, src/assets/orchestrator.md, README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, tests/
- read: DOSSIER/decisions/DEC-067-worker-models-per-level-are-built-into-phase-exe-p.md
- steps:
  1. Take the draft: run git cherry-pick m36-draft in your worktree (a local branch with one commit). It passes clippy; its last test fixes have not been run yet.
  2. Review src/levels.rs against DEC-067: level 1 haiku-5-5 xhigh or neon low; level 2 sonnet-5-6 low or neon medium; level 3 opus-5-6 low or gemini-4-neon-xhigh without effort; level 4 opus-5-6 xhigh only; level 5 never dispatched.
  3. Check the override rules: a level set in phase.toml wins; a level holding exactly the defaults an older phase init wrote counts as not set; dropping those defaults is a neutral change in src/accepted.rs.
  4. Check that phase start freezes the lists in CycleState.agent_levels, and that dispatch, model, advance and status use the frozen lists while a cycle runs.
  5. Check that phase status lists the models per level, marks levels set in phase.toml and names old defaults that can be deleted.
  6. Do not edit phase.toml. Run cargo fmt and cargo clippy --all-targets -- -D warnings, then land it as one commit that starts with T-260.
- accept: The built-in lists equal DEC-067; repositories with the old copied lists get the new models without an edit; a running cycle keeps its lists; README and the orchestrator playbook list the same models (tests/levels_tests.rs).
- verify: cargo test --test levels_tests
- verified: 2026-12-24
- commit: b403392fe3dc005ff4dbb8ef91c0741ef27daa93
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, phase-T-260-claude): done — Worker models per level built into src/levels.rs (DEC-067); phase.toml overrides per level, old init defaults ignored and neutral to drop; lists frozen at phase start; status lists models. fmt+clippy clean; tests deferred to TEST.

### T-261 · [M36] Worker models per level built into phase.exe
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase.exe holds the worker models for levels 1 to 4 (DEC-067). Installing a new phase changes them in every project at once, without editing any phase.toml and without phase config accept. Released as v0.11.0.
- why: The owner wants new models to reach every project with the next phase update (asked 2026-12-24).
- summary: One place for the models: update phase.exe and every project uses them.
- commit: 6222a7e
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, claude-opus-5.5): Orchestrator, after T-260 lands: TEST (55 tests failed on the first draft run because their setups used the old lists or had no Antigravity hook; the fixes are in m36-draft, not run yet), BUILD, LIVE_TEST. In LIVE_TEST run the new phase status in all five projects, read only. Then release v0.11.0 (Windows exe), install it, delete the ignored model lists from this repo's phase.toml after phase finish, and delete the branch m36-draft.
- note (2026-12-24, claude-opus-5.5): done — worker models per level built into phase.exe; 1557 tests passed; all five projects show the new models with their phase.toml untouched

### T-262 · [M37] phase 1.0: heavy steps of all projects on this PC take turns
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase.exe coordinates all repositories on this PC (DEC-068). Compute lane: run test, run build, baseline and test-changed, one at a time, at below-normal Windows priority. Live lane: run live-check, one at a time, only while live_check_cmd runs, and it may run beside one compute job. Each lane is first come first served; waiting runs start by themselves. CODE and hands-on testing in LIVE_TEST never wait. No background service, no setting in any phase.toml. A crashed or killed run frees its lane at once. phase queue shows both lanes. Released as v1.0.0.
- why: Tests, builds and live checks of two or more projects at the same time overload the CPU (owner, 2026-12-24).
- summary: Projects take turns: one test or build at a time, and one live check at a time, on the whole computer. Coding and testing by hand never wait.
- commit: 49f5dae
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, claude-opus-5.5): Orchestrator, after the last task lands: TEST, BUILD, LIVE_TEST. In LIVE_TEST start the new binary's phase run test in two throwaway repositories at the same time and check that they run one after the other, kill the running one and check that the waiting one starts, and run phase queue meanwhile. Then release v1.0.0 (Windows exe), install it, clean up. Every project must use the new phase.exe before the queue covers it; there is only one installed copy, so installing is enough. Open for the owner: whether the slot is held only while live_check_cmd runs (planned) or for the whole LIVE_TEST phase.
- note (2026-12-24, claude-opus-5.5): Settled by the owner on 2026-12-24 (DEC-068), replacing the single slot and the open question in the first note: two lanes, the Live lane is held only while live_check_cmd runs, tests and builds run at below-normal priority. LIVE_TEST also checks with two throwaway repositories that a live check runs beside a test, that two live checks do not overlap, and that the test's processes have the below-normal class.
- note (2026-12-24, claude-opus-5.5): done — Heavy steps of all projects on this PC take turns; checked with two throwaway projects: tests, builds and live checks each run one at a time, a live check runs beside a test, and killing a run lets the next one start; 1598 tests passed

### T-263 · Machine-wide queue with a compute lane and a live lane, safe after a crash
- status: done
- owner: phase-T-263-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-262
- why: Every heavy command needs one shared place to wait its turn
- summary: The shared waiting lines themselves: one place each for heavy work and for live checks, the others wait in order, and a crashed run never blocks them.
- files: src/queue.rs, src/lib.rs, src/lock.rs, tests/queue_tests.rs
- read: src/lock.rs, src/atomic.rs, src/error.rs, src/cmd/mod.rs
- steps:
  1. Read DEC-068. Add src/queue.rs and export it in src/lib.rs. Folder: PHASE_QUEUE_DIR when set, else %LOCALAPPDATA%/phase/queue (never inside a repository).
  2. Two lanes, Compute and Live, each with its own lock file and its own tickets. The lanes do not know each other: a compute run and a live run may be active together. The target decides the lane: test, build, baseline and test-changed use Compute; live-check uses Live.
  3. A lane is one FileLock held for the whole run. The OS frees it when the process ends in any way; never decide by age or by pid alone.
  4. Order inside a lane: each waiter writes a ticket whose name sorts by arrival time and then pid, and keeps an OS lock on it. Only the lowest live ticket may take the lane. A ticket whose lock can be taken belongs to a dead process: remove it. A LockFileEx range cannot be read by others, so keep readable data in a sibling file as lock.rs does.
  5. Holder and ticket data: pid, repository root, project folder name, target, since, and expected_ms from the last recorded run when there is one.
  6. acquire(request, wait, on_event) returns a guard with waited_ms and a random token; dropping it frees the lane. on_event reports the start of a wait, a changed position, and at most one line every 5 minutes after that. wait = false returns lock_busy (exit 3) naming the holder.
  7. The run gives its children PHASE_QUEUE_TOKEN. A process whose token equals the token of a current Compute holder is already inside a compute run and never waits, for either lane. A process inside a live run does not wait for Live, but does wait for Compute. This cannot deadlock, because a compute run never waits for Live. When a live run hands on a Compute guard, its children carry both tokens. A stale or unknown token is ignored.
  8. Add lower_priority(): it sets the phase process itself to BELOW_NORMAL_PRIORITY_CLASS, and Windows passes that class on to every child it starts, including todo verify. Never raise a class that is already lower. A failure is only a warning.
  9. If the queue folder cannot be used at all, warn once and run without the queue: a broken folder must not stop a delivery.
  10. Add snapshot() for reading both lanes without changing anything.
  11. Tests with a temp folder: order of three waiters, compute and live active together, two live runs one after the other, killed holder, killed waiter, nested token in both directions, stale token, no-wait, unusable folder, child process has the lower class. No sleep longer than needed.
- accept: Two processes never hold the same lane together; a compute run and a live run can; waiters start in arrival order; killing a holder or waiter frees its place without any cleanup command; a nested run never deadlocks.
- verify: cargo test --test queue_tests
- verified: 2026-12-24
- commit: ef19fa2633264e6038b97ffacb83108834c94a83
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, phase-T-263-claude): done — src/queue.rs added: Queue/acquire/snapshot/lower_priority, QueueGuard::child_token() is the PHASE_QUEUE_TOKEN value; lock::is_locked probes a lock without taking it; check and clippy clean, tests not run yet (CODE)

### T-264 · Tests, builds and live checks wait for their lane
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-262
- why: The queue only helps when every heavy phase command uses it
- summary: Every heavy command of phase waits its turn by itself and then runs as before.
- depends: T-263
- files: src/cmd/run.rs, src/cmd/baseline.rs, src/cmd/test_changed.rs, src/cli.rs, src/queue.rs, .cargo/config.toml, tests/queue_run_tests.rs, tests/run_tests.rs, tests/baseline_tests.rs, tests/test_changed_tests.rs, tests/cli_parse_tests.rs
- read: src/runner.rs, src/state.rs, src/todo_cli.rs
- steps:
  1. Take the Compute lane in phase run test, run build, phase baseline (record only) and phase test-changed (not for --dry-run or --explain), and the Live lane in phase run live-check (DEC-068). run clean, land_check_cmd and all other commands do not queue.
  2. First do the cheap refusals (wrong phase, stale stamp, missing command) so a refused run never waits. Then wait. After the wait, read the config, state and HEAD again and repeat those checks, because they may have changed meanwhile. Never wait while holding the state lock.
  3. run test holds the lane once for everything it runs: test stages, given-back retry, deferred checks and test_cmd.
  4. After it gets the Compute lane, the run calls lower_priority(), so the tests and builds yield to a live check and to the owner's apps. run live-check keeps the normal priority.
  5. run live-check holds the Live lane only until live_check_cmd ends. An app it leaves running does not keep the lane, and the rest of LIVE_TEST holds nothing.
  6. Pass PHASE_QUEUE_TOKEN to the commands that phase starts, so a test_cmd that calls phase test-changed does not wait for itself.
  7. Print the wait through echo_line, for example: Waiting for Zephium (test, running 6 min, usually 12 min); 1 ahead of you. Then: Your turn after 6 min 10 s.
  8. Add --no-wait to these commands: exit 3 at once when the lane is taken.
  9. Add waited_ms to the journal entries run_test, build_bounce, run_build, run_live_check and baseline_record, and to the JSON data. duration_ms stays the pure run time, so the slower-than-last-time warnings do not count waiting.
  10. In-process callers with Ctx.quiet (the tests) do not queue and do not change the priority. Set PHASE_QUEUE_DIR to target/test-queue in .cargo/config.toml, so the tests of this repository never touch the real queue.
  11. Test with the real binary: run test in two repositories does not overlap; live-check in one runs while test runs in the other; two live-checks do not overlap; test_cmd runs at below-normal and live_check_cmd at normal priority; a nested phase call finishes; --no-wait gives exit 3; a phase changed during the wait is refused.
- accept: Tests and builds of two repositories never overlap, nor do two live checks; a live check does not wait for a test or build; compute commands run at below-normal priority; a refused command never waits; the journal carries waited_ms.
- verify: cargo test --test queue_run_tests --test run_tests --test baseline_tests --test test_changed_tests
- attempts: 1
- verified: 2026-12-24
- commit: 61a6bd14cefa82653d483d92ced8b38d847b880c
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, claude-opus-5.5): From T-263: pass QueueGuard::child_token() to every child as PHASE_QUEUE_TOKEN and unset the variable when it is None; print QueueEvent::Unavailable as the warning for an unusable queue folder.
- note (2026-12-24, phase-T-264-claude): done — run test/build, baseline and test-changed take the compute lane at below-normal priority, live-check the live lane; --no-wait, waited_ms in journal and JSON; take_turn in src/cmd/run.rs, WaitStatus::line and spoken_duration in src/queue.rs; PHASE_QUEUE_TOKEN is set in phase's own environment so todo and the test runners pass it on; check and clippy clean, tests not run yet (CODE)
- note (2026-12-24, phase): stuck — verify failed after done: two_live_checks_do_not_overlap | test result: FAILED. 2 passed; 6 failed; 0 ignored; 0 measured; 0 filtered out; finished in 62.79s | error: test failed, to rerun pass `--test queue_run_tests`
- note (2026-12-24, phase): done — verify passed again after give-back

### T-265 · phase queue shows what runs and what waits on this PC
- status: done
- owner: phase-T-265-antigravity
- priority: P2 · difficulty: 2 · type: feature
- milestone: T-262
- why: A waiting project must not look like a hanging one
- summary: One command shows which projects are testing, building or live-checking now and who is next.
- depends: T-263
- files: src/cli.rs, src/cmd/mod.rs, src/cmd/queue.rs, src/cmd/status.rs, tests/queue_cmd_tests.rs, tests/cli_parse_tests.rs
- read: src/queue.rs, src/cmd/help.rs
- steps:
  1. Add phase queue (read only, --json supported). It works in any folder, also outside a git repository and without todo or dossier, so skip the prerequisite check as version does.
  2. Show both lanes, Compute and Live. Per lane: the running project, its target, how long it has run and the usual time, then the waiters in order with their waiting time. Say so when a lane is free.
  3. phase status prints a Queue: line only when this repository runs or waits, or when another project holds the lane this repository needs in its current phase (TEST and BUILD: Compute; LIVE_TEST: Live); add data.queue to its JSON.
  4. Reading never creates, removes or locks anything that could delay a waiter.
- accept: phase queue lists holder and waiters of both lanes in order from any folder; phase status shows the queue only when it matters.
- verify: cargo test --test queue_cmd_tests --test cli_parse_tests
- verified: 2026-12-24
- commit: fbfe97c117ba71d9c818266dd1dfc4552666fe6a
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, phase-T-265-antigravity): done — Added read-only phase queue command (human + JSON, skips prereq check) and Queue: line + data.queue in phase status; check and clippy clean, tests deferred to TEST

### T-266 · Cycle times leave out the waiting and count a failed build correctly
- status: done
- owner: phase-T-266-antigravity
- priority: P2 · difficulty: 2 · type: feature
- milestone: T-262
- why: Waiting for another project would make TEST and BUILD look slower than they are
- summary: The time per phase shows real work, with the waiting listed on its own. Time after a failed build counts as coding.
- files: src/timing.rs, src/cmd/lifecycle.rs, tests/timing_tests.rs, tests/cycle_time_tests.rs
- read: src/cmd/run.rs, src/cmd/status.rs, src/cmd/finish.rs
- steps:
  1. In src/timing.rs read waited_ms (a number, missing in old entries) from run_test, build_bounce, run_build, run_live_check and baseline_record. Subtract it from the phase it happened in, never below 0, and sum it in a new field waited_seconds.
  2. total_seconds stays the sum of the four phases, so it leaves out waiting. format_cycle_times and phase log --cycles add 'waited <time>' only when it is above 0.
  3. Fix the existing gap: a build_bounce entry moves the cycle to CODE, but cycle_times ignores it, so the fixing time is counted as BUILD. Handle it as a transition to CODE and count it as a build run.
- accept: Waiting appears on its own and in no phase; old journals give the same times as before except after a failed build, where the time now counts as CODE.
- verify: cargo test --test timing_tests --test cycle_time_tests
- verified: 2026-12-24
- commit: 797e83a37bf989a8a85d6ca1d9fc786a02cb2a22
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, phase-T-266-antigravity): done — Subtracted waited_ms per phase into waited_seconds, displayed waited time when above 0 in format_cycle_times and phase log --cycles, and handled build_bounce as a transition to CODE and build run

### T-267 · Docs, playbooks and guard for the machine queue; version 1.0.0
- status: done
- owner: phase-T-267-claude
- priority: P2 · difficulty: 2 · type: docs
- milestone: T-262
- why: Agents in every project must know that waiting is normal and must not work around it
- summary: The guides explain the waiting line, and agents cannot switch it off.
- depends: T-264,T-265,T-266
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md, src/assets/worker.md, src/assets/SKILL.md, src/guard/protect.rs, tests/guard_protect_tests.rs, tests/next_help_tests.rs, tests/skill_tests.rs
- read: src/queue.rs, src/cmd/queue.rs, src/cmd/run.rs, src/timing.rs
- steps:
  1. README: a section on the machine queue: the two lanes, what uses which, what never waits, order, the lower priority of tests and builds, --no-wait, phase queue, where the folder is, what happens after a crash.
  2. Playbooks and skill: start heavy commands in the background, because the wait plus the run can outlast a tool call; a Waiting line is normal; never kill or restart a waiting run, since it then loses its place; never run the test or build command directly to skip the line.
  3. Guard: while a cycle runs, refuse an agent shell command that sets PHASE_QUEUE_DIR or PHASE_QUEUE_TOKEN, in the cmd, PowerShell and sh forms.
  4. State the limits plainly in README: commands started outside phase (a direct cargo test, cargo check by workers in CODE, work with no cycle) are not queued, and the lower priority does not reduce disk load.
  5. CHANGELOG 1.0.0 and the version in Cargo.toml and Cargo.lock.
- accept: The guides describe the behaviour that was built; the guard refuses the two variables; phase version prints 1.0.0.
- verify: cargo test --test guard_protect_tests --test next_help_tests --test skill_tests
- verified: 2026-12-24
- commit: 69db309fa48286c0183a2b7cf5f032dae78b4910
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, phase-T-267-claude): done — README machine queue section, playbooks and skill, guard refuses setting PHASE_QUEUE_DIR/TOKEN while a cycle runs, version 1.0.0; check and clippy clean, tests deferred to TEST

### T-268 · Decimal numbers in the journal break its checksum after reading back
- status: done
- owner: claude-opus-5.5
- priority: P0 · difficulty: 2 · type: bug
- why: An integrity mismatch blocks phase start in any project until the owner runs phase repair
- summary: After a finished cycle phase could report a damaged journal and refuse the next start, although nothing was damaged.
- files: Cargo.toml, Cargo.lock, CHANGELOG.md, tests/integrity_tests.rs, DOSSIER/
- steps:
  1. Add a test: a journal entry with decimal numbers, such as the cycle times of phase finish, still verifies after it is read back. It must fail before the fix.
  2. Turn on the float_roundtrip feature of serde_json, so a number is read back exactly as it was written. Journals that show the mismatch now verify again without phase repair.
  3. Release as 1.0.1.
- accept: Every written number verifies after reading back; this repository's own journal is ok again without phase repair.
- verify: cargo test --test integrity_tests
- verified: 2026-12-25
- commit: 633e6eb
- by: Reynan Henry Tandoyo
- note (2026-12-24, claude-opus-5.5): added
- note (2026-12-24, claude-opus-5.5): files added: DOSSIER/ — the bug's finding FND-050 was recorded in the same commit
- note (2026-12-24, claude-opus-5.5): done — Decimal numbers are read back exactly as written; the journal of this repository is ok again without a repair; 1599 tests passed; released as 1.0.1

### T-269 · [M38] Only one project at a time is in LIVE_TEST
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: The monitor, mouse and keyboard belong to one project at a time. A project takes the screen when phase advance enters LIVE_TEST and keeps it through the live check and the hands-on testing. It is free again when that project reaches DONE, goes back to CODE or is switched off. The next project stays in BUILD and advances by itself when the screen is free, first come first served. CODE, tests and builds of other projects go on. phase queue shows who has the screen, for how long, and who waits. There is no time limit; the owner can free the screen with an owner-only command. No phase.toml setting. Released as v1.1.0.
- why: Hands-on testing needs the monitor, so two projects in LIVE_TEST would fight over it (owner, 2026-12-25).
- summary: Only one project on the computer tests by hand at a time, because there is one monitor. The next one waits and starts by itself.
- commit: c6edab7
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): done — Only one project on the computer is in its live test at a time; the next one waits and starts by itself. Checked with three throwaway projects; 1625 tests passed.

### T-270 · The Live lane can be kept by a project for its whole LIVE_TEST
- status: done
- owner: phase-T-270-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-269
- why: A command's file lock ends with the command, but hands-on testing spans many commands, so the queue needs a claim that outlives them
- summary: The waiting line learns that a project can keep the screen between commands, and notices by itself when it no longer needs it.
- final: Needs an understanding of the queue and a few decisions inside the task; the parts share one file and one design
- files: src/queue.rs, tests/queue_tests.rs, src/cmd/run.rs, tests/queue_cmd_tests.rs
- read: src/lock.rs, src/state.rs, src/integrity.rs, src/cmd/run.rs, src/cmd/queue.rs, src/cmd/status.rs
- steps:
  1. Add the screen claim (the dossier decision that replaces DEC-068 is binding): one record live.hold.json in the queue folder with the project name, repo root, git common dir, cycle id and since. Write it with write_atomic.
  2. A claim is valid only while the state file in that common dir says LIVE_TEST with the same cycle id. Judge this on every read, so DONE, back, off, a new cycle, a crash and a deleted repository all free the screen without any release code. A missing state file or folder means free; a state file that exists but cannot be read or parsed right now means still claimed. Never write, lock or create anything in another repository.
  3. Add Target::LiveTest (live-test, Live lane) for the wait of phase advance.
  4. On the Live lane, acquire must also wait while another project has a valid claim. Check the claim before and again after taking live.lock, and give the lock back when the second check fails.
  5. The project that owns the valid claim skips earlier tickets and waits only for live.lock. Otherwise its live check would wait behind a project that waits for this claim, and both would wait forever. Test exactly this case.
  6. The claim is written while live.lock is held, through a method on QueueGuard, for example claim_screen(common_dir, cycle_id). It counts from the moment the state says LIVE_TEST, so a crash between the two leaves the screen free. A guard without a lane (nested in another run, or queue unavailable) writes no claim and does not fail.
  7. Add a function that removes the claim whatever project owns it, for the owner's command; it returns the entry it removed.
  8. snapshot: the Live lane is busy while a claim is valid. Expose the claim as its own Entry (target live-test, since = start of the claim) next to the running command, so reports can show both. Keep compiling the present callers in src/cmd; do not change their output here.
  9. WaitStatus counts the claiming project as one ahead and names it: Waiting for Zephium (live-test, running 6 min); 1 ahead of you.
  10. Tests: a claim blocks another project and not its own; each way a claim ends; own live check with a foreign waiter in line; two waiters keep their order; an unreadable state still blocks; removing the claim lets the waiter in; the compute lane is not affected.
- accept: While one project's state says LIVE_TEST and it claimed the screen, no other project gets the Live lane; the owner of the claim never waits behind others; the claim ends by itself with the phase; the Compute lane behaves as before.
- verify: cargo test --test queue_tests
- verified: 2026-12-25
- commit: 1113ab393dc363012564453abf65f55ec880f647
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-270-claude): files added: src/cmd/run.rs, tests/queue_cmd_tests.rs — Coordinator approved: one match arm for Target::LiveTest and claim: None in the LaneSnapshot literals
- note (2026-12-25, phase-T-270-claude): done — Screen claim live.hold.json in src/queue.rs: QueueGuard::claim_screen and unclaim_screen, remove_screen_claim, LaneSnapshot.claim, Target::LiveTest; tests written, not run in CODE

### T-271 · phase advance waits for the screen before LIVE_TEST
- status: done
- owner: phase-T-271-antigravity
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-269
- why: LIVE_TEST begins with phase advance, so that is where a project has to wait for the monitor
- summary: A project whose build is done waits for the screen and then starts its live test by itself.
- final: One change in advance and live-check that only makes sense together
- depends: T-270
- files: src/cmd/lifecycle.rs, src/cmd/run.rs, src/cli.rs, tests/lifecycle_tests.rs, tests/cycle_time_tests.rs, tests/queue_run_tests.rs, tests/run_tests.rs, tests/cli_parse_tests.rs, src/timing.rs
- read: src/queue.rs, src/timing.rs, src/gates.rs, src/cmd/mod.rs
- steps:
  1. phase advance from BUILD to LIVE_TEST: check the gates first, so a refused advance never waits. Then wait for the Live lane as Target::LiveTest with the same Waiting and Your turn lines as phase run. After the wait read the state and check the gates again. Never wait while holding the state lock.
  2. With the lane lock still held: write the screen claim, change the state to LIVE_TEST, then free the lane lock. When the state change is refused, remove the claim again. Take the highest todo task ID after the wait.
  3. Advance does not lower the process priority. Every other advance (CODE to TEST, TEST to BUILD, LIVE_TEST to DONE) never waits, and back, off and finish need no change, because the claim ends with the phase.
  4. Add --no-wait to phase advance: exit 3 at once when another project has the screen, and the state stays BUILD.
  5. Add waited_ms to the advance journal entry and its JSON. src/timing.rs already leaves waited_ms out of the phase in which the entry was written; prove with a test that the wait does not count as BUILD time.
  6. phase run live-check takes the lane as before and claims the screen for its own cycle when it has no valid claim (a cycle that entered LIVE_TEST with an older phase, or whose claim the owner removed). The claim stays after the command ends. An unavailable queue or a nested run claims nothing and prints no error.
  7. phase set live-test --force (owner) never waits: it claims the screen when it is free, and otherwise prints one note that names the project that has it.
  8. In-process callers without a Ctx, and Ctx.quiet, do not queue and claim nothing, as in phase run.
  9. Test with the real binary and two repositories: the second advance waits while the first is in LIVE_TEST, also between its live check and its end, and goes on by itself when the first reaches DONE, and also after phase back; the first project's own live check runs while the second waits; a test or build of a third runs meanwhile; --no-wait gives exit 3; a killed waiter leaves BUILD unchanged. Follow the helper style of tests/queue_run_tests.rs (fake todo and dossier built once, 300 s deadline, wait for events instead of sleeping).
- accept: Two repositories are never in LIVE_TEST together through phase advance; the waiting one stays in BUILD and advances by itself; a project's own live check never waits for a project that waits for it; the wait is in the journal and not in the BUILD time.
- verify: cargo test --test lifecycle_tests --test cycle_time_tests --test queue_run_tests --test run_tests --test cli_parse_tests
- verified: 2026-12-25
- commit: 1f6c103cc269cb995a55e7044648a2f5916c5a5d
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): The hint for the owner: when the wait of phase advance or run live-check is caused by a screen claim, print once, after the first Waiting line: 'The owner can free the screen with: phase queue free-screen'. T-272 adds that command at the same time.
- note (2026-12-25, claude-opus-5.5): From T-270: call QueueGuard::claim_screen(common_dir, cycle_id) with the absolute Repo::common_dir (false without the Live lane; keeps a valid claim of the same cycle). When the state change is refused call QueueGuard::unclaim_screen(); remove_screen_claim() leaves a claim alone that does not count yet. A wait caused by a claim has status.holder with Target::LiveTest.
- note (2026-12-25, phase-T-271-antigravity): claimed beside T-272 (shared files)
- note (2026-12-25, phase-T-271-antigravity): files added: src/timing.rs — Coordinator approved: call cycle.record_wait on advance entries in cycle_times so waited_ms is excluded from BUILD time
- note (2026-12-25, phase-T-271-antigravity): done — phase advance waits for Live lane and claims screen before LIVE_TEST (--no-wait, waited_ms excluded from BUILD time in src/timing.rs, free-screen hint), run live-check claims screen if missing/freed, set live-test --force claims when free or notes holder; tests written, not run in CODE

### T-272 · phase queue shows who has the screen, and the owner can free it
- status: done
- owner: phase-T-272-claude
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-269
- why: There is no time limit, so a project that forgets its live test must be easy to see and to move aside
- summary: One command shows which project is using the screen and since when. The owner can free it if that project got stuck.
- final: One small command and its display
- depends: T-270
- files: src/cmd/queue.rs, src/cmd/status.rs, src/cmd/mod.rs, src/cli.rs, src/owner.rs, src/guard/protect.rs, tests/queue_cmd_tests.rs, tests/guard_protect_tests.rs, tests/owner_tests.rs, tests/cli_parse_tests.rs
- read: src/queue.rs, src/cmd/baseline.rs
- steps:
  1. phase queue: the Live line names the project that has the screen, for how long, and its running live check when there is one, for example: Live: Zephium (live-test, running 12 min; live-check running 40 s). Then the waiters as before. Add the claim to the JSON; keep the present fields.
  2. phase status: the Queue line says when this repository has the screen and since when, when it waits for it, and in BUILD with a passing build stamp also when another project has it, because the next phase advance would wait. In BUILD the Compute lane is still reported as today.
  3. Add phase queue free-screen, owner-only through owner::require_owner (phase queue without a subcommand stays as it is). It removes the claim whatever project owns it and says whose it was and that this project stays in LIVE_TEST and gets the screen back with its next phase run live-check. With no claim it says that the screen is free and changes nothing. It works in any folder.
  4. phase guard refuses phase queue free-screen for agents like the other owner-only commands (see the list in src/guard/protect.rs), and phase queue stays allowed. Update the doc comments that list the owner-only commands.
  5. While a wait is caused by a claim, the first Waiting output is followed once by a line that says the owner can free it with phase queue free-screen. Do this in phase queue output; the wait output itself belongs to T-271.
  6. Tests: rendering with claim only, claim plus live check, and waiters; status in each case; free-screen without a terminal is refused with the owner's command; the guard refuses it and allows phase queue.
- accept: phase queue shows the project that has the screen and since when; phase status tells a project that it has or waits for the screen; only the owner can free it.
- verify: cargo test --test queue_cmd_tests --test guard_protect_tests --test owner_tests --test cli_parse_tests
- verified: 2026-12-25
- commit: 86d66f621b2b1afa0f7ac617dee0234ba671eb67
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): phase queue output prints the hint 'The owner can free the screen with: phase queue free-screen' only when a claim makes others wait. The hint in the live wait output of phase advance is part of T-271, not of this task.
- note (2026-12-25, claude-opus-5.5): From T-270: use queue::remove_screen_claim() and LaneSnapshot.claim. Until this task lands, phase queue shows a claim without a running command as busy (another phase run).
- note (2026-12-25, phase-T-272-claude): done — phase queue and status show who has the screen; owner-only phase queue free-screen added and guarded; tests written, not run in CODE

### T-273 · Docs, playbooks and skill for one live test at a time; version 1.1.0
- status: done
- owner: phase-T-273-antigravity
- priority: P2 · difficulty: 2 · type: docs
- milestone: T-269
- why: Agents must know that phase advance can now wait for hours and must end LIVE_TEST promptly
- summary: The instructions for people and agents explain that live tests take turns, and the version becomes 1.1.0.
- final: Texts in several files that must agree
- depends: T-271, T-272
- files: README.md, CHANGELOG.md, AGENTS.md, CLAUDE.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md, src/assets/worker.md, src/assets/SKILL.md, src/queue.rs, src/cmd/queue.rs, src/cmd/run.rs, src/cmd/status.rs, src/guard/protect.rs, tests/next_help_tests.rs, tests/skill_tests.rs
- read: src/cli.rs, src/cmd/lifecycle.rs
- steps:
  1. README Machine queue: the Live lane is the whole LIVE_TEST phase of one project; what starts and ends it; waiting projects stay in BUILD; no time limit; phase queue free-screen; phase advance --no-wait. Correct every sentence that says testing by hand never waits, and the command tables.
  2. src/assets/orchestrator.md and SKILL.md: from BUILD start phase advance in the background, because it can wait for another project's live test; never kill a waiting advance; do not start the app or test by hand before LIVE_TEST has begun; finish LIVE_TEST without pauses, and when a question to the owner would keep the screen for long, tell the owner that other projects wait.
  3. Add phase queue free-screen to every list of owner-only commands, also in AGENTS.md and CLAUDE.md, and only outside the managed blocks.
  4. Replace DEC-068 by DEC-069 in code comments and docs where the text states the present rule; leave the old changelog entries as they are.
  5. CHANGELOG 1.1.0 (M38, DEC-069) and version 1.1.0 in Cargo.toml and Cargo.lock.
- accept: No document says that hands-on testing never waits; the playbooks tell agents to run the BUILD to LIVE_TEST advance in the background; phase --version prints 1.1.0.
- verify: cargo test --test next_help_tests --test skill_tests
- verified: 2026-12-25
- commit: 186a7a4133dc055da31bf04a4215a26096ae654d
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): From T-271 and T-272: phase advance --no-wait exists (exit 3); phase queue free-screen exists and is owner-only; a project whose claim the owner removed stays in LIVE_TEST and claims the screen again with its next phase run live-check, after waiting its turn. waited_ms is in the advance journal entry and is left out of the BUILD time.
- note (2026-12-25, phase-T-273-antigravity): done — Updated README, playbooks, skill, owner-only lists, DEC-069 references, CHANGELOG 1.1.0 and Cargo version 1.1.0; cargo fmt, clippy and land check passed (tests deferred to TEST)

### T-274 · [M39] GitHub #28: workers land in order of arrival and hold the land lock only briefly
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: Waiting phase land calls get the land lock in order of arrival and wait as long as the holder is alive. phase status shows who lands and who waits. The land check no longer blocks the other workers: it runs before the lock is taken, runs again only when the target branch moved in a way that matters, and the built-in check is skipped when nothing it checks has changed. What lands is still always checked on top of the current target.
- why: In Zephium one worker waited more than 15 minutes while later ones landed, and three more tasks could not start (GitHub #28).
- summary: Finished work is merged in the order it was finished, and one slow check no longer makes every other worker wait.
- commit: b0adf63
- github: #28
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): done — Finished work is merged in the order it was finished, and one worker's check no longer makes the others wait. Checked with five workers at once in a throwaway project; 1645 tests passed.

### T-275 · phase land serves waiting workers in order of arrival
- status: done
- owner: phase-T-275-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-274
- why: The land lock is retried at random moments and gives up after 600 s, so a worker can be overtaken again and again (GitHub #28)
- summary: Workers that wait to merge their work are served in the order they came.
- final: One design inside phase land; the parts only make sense together
- files: src/queue.rs, src/cmd/land.rs, src/cmd/status.rs, tests/land_tests.rs, tests/queue_tests.rs
- read: src/lock.rs, src/cmd/queue.rs, src/cmd/run.rs
- steps:
  1. Reuse the ticket line of src/queue.rs (arrival tickets that are locked files) for the land lock, per repository, inside the phase folder of the git common dir. The machine-wide queue folder and its two lanes stay as they are; lands of different repositories never wait for each other.
  2. Keep land.lock itself as the lock the holder has, so a land by an older phase still excludes this one.
  3. Replace the 600 s limit: wait as long as the holder is alive. A killed holder or waiter gives up its lock or place at once.
  4. Print who holds the lock and how many are ahead at the start, when the place changes, and every five minutes.
  5. phase status shows a Land: line with the holder (task, since when) and the waiting tasks in order, only while somebody lands or waits; add it to the JSON.
  6. Tests: three waiters land in order of arrival; a killed waiter is skipped; a wait longer than the old limit does not end (with a short test limit, not a real 600 s wait).
- accept: Waiting lands are served in order of arrival and no longer end after 600 s; phase status shows who lands and who waits.
- verify: cargo test --test land_tests --test queue_tests
- verified: 2026-12-25
- commit: b6a4eba56ed69633efeb62fed41f41a0fd43077b
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-275-claude): done — phase land uses arrival tickets (LandLine in src/queue.rs) and waits without a time limit; land.lock stays the held lock, so an older phase still excludes it; after a wait the cycle and worktree are checked again; phase status shows a Land: line and JSON land. Tests written, not run in CODE.

### T-276 · The land check runs before the land lock and only when it matters
- status: done
- owner: phase-T-276-antigravity
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-274
- why: cargo check takes 1 to 3 minutes and runs while every other worker waits, also for a task that changed no code (GitHub #28)
- summary: Checking the code before a merge no longer makes the other workers wait, and is skipped when no code changed.
- final: One design inside phase land; the parts only make sense together
- depends: T-275
- files: src/cmd/land.rs, src/presets.rs, src/config.rs, tests/land_tests.rs, tests/presets_tests.rs, README.md, CHANGELOG.md, src/assets/worker.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md, src/cmd/status.rs
- read: src/git.rs, src/queue.rs, src/accepted.rs
- steps:
  1. Before the worker joins the line: rebase onto the target and run the land check on that commit. Remember the target commit and the checked commit. A conflict or a failing check is refused as today, without taking the lock.
  2. Under the lock: rebase again when the target moved. Run the check again only when the commits that came in changed a file that the check depends on. Otherwise the first result counts. Never land a commit when the check has not passed on it or on one that differs only in files the check does not depend on.
  3. For the built-in Rust check, a file does not matter only when it lies outside every Cargo package and workspace file set, or matches clean_ignore (TODO.md, DOSSIER). Decide from the paths of git diff and the manifests; when unsure, run the check. Skip the built-in check completely when the task branch changed no file that matters.
  4. An owner-configured land_check_cmd (DEC-063) is never skipped on the branch itself; it runs again under the lock whenever the target moved outside clean_ignore.
  5. Print one line that says why a check was skipped or repeated, and add it to the JSON and to the land journal entry.
  6. Tests: the lock is free while the first check runs; a target that moved only in TODO.md causes no second check; one that moved in a .rs file does; a docs-only branch outside the packages skips the built-in check; a failing second check lands nothing.
- accept: No worker waits for another worker's first land check; every landed commit has passed the check in a state that differs at most in files the check does not depend on; a task without code changes lands without the built-in check.
- verify: cargo test --test land_tests --test presets_tests
- verified: 2026-12-25
- commit: 1a37905726a9810370c5733f9fea4f38f6e3c004
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): Also raise the version to 1.2.0 in Cargo.toml and Cargo.lock and write the CHANGELOG entry 1.2.0 (M39, GitHub #28, the decision of 2026-12-25 on phase land in the dossier) for both tasks of the milestone. Correct the playbook sentences on phase land where they no longer hold.
- note (2026-12-25, claude-opus-5.5): files added: Cargo.toml, Cargo.lock, src/assets/orchestrator.md — Needed for version 1.2.0 and the playbook sentences on phase land
- note (2026-12-25, phase-T-276-antigravity): files added: src/cmd/status.rs — Readable Land line, asked by the orchestrator
- note (2026-12-25, phase-T-276-antigravity): done — Land check runs before the land lock, skips built-in Rust check when no Cargo package or workspace file changed, repeats under lock only when target moved in relevant files, logs reason in output/JSON/journal, formats status Land line as 'for <dur>', bumps version to 1.2.0, and updates CHANGELOG, README and playbooks. Tests written and fmt/check/clippy clean; tests deferred to TEST.

### T-277 · [M40] GitHub #29 and three follow-ups: no test runs twice in phase run test
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase run test no longer repeats tests. test_cmd runs first and can report which task checks it covered; when it passes, phase marks those as verified and runs only the rest. The time of the task checks is shown and recorded apart from test_cmd. A check that times out is called that and is tried once more before its task stays given back. Also fixed, all from the M38 and M39 work: land checks run at below-normal priority, because since 1.2.0 several can run at once; phase status says when a project in LIVE_TEST does not have the screen. Released as v1.3.0.
- why: One project lost 12 minutes and more per cycle to task checks that partly repeat test_cmd, and a check that only timed out while compiling cost a finished task (GitHub #29). The two follow-ups are side effects of 1.1.0 and 1.2.0.
- summary: Testing gets faster because the same tests are not run twice. Two small side effects of the last versions are fixed too.
- commit: 3df3763
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): done — The full tests run first and tell which task checks they already did, so nothing is tested twice; a check that ran out of time gets a second try. Two side effects of the last versions are fixed. 1667 tests passed and the live test passed.

### T-278 · test_cmd runs first and can report the task checks it covered
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-277
- why: The deferred task checks run before test_cmd and mostly run the same tests that test_cmd runs again (GitHub #29)
- summary: The full tests run first and tell which task checks they already did, so only the missing ones run afterwards.
- final: One change of the test run; order, report and marking only make sense together
- files: src/cmd/run.rs, src/todo_cli.rs, tests/run_tests.rs, tests/todo_cli_tests.rs
- read: src/runner.rs, src/steps.rs, src/config.rs, src/cmd/lifecycle.rs, src/gates.rs
- steps:
  1. New order in phase run test: test stages, test_cmd, then the retry of given-back tasks, then the deferred wave. This changes the order of DEC-038 and DEC-056; read the newest dossier decision on phase run test first. Everything else of both stays: test_cmd failing does not stop the checks, one report lists both, and TEST passes only when all passed.
  2. Before the stages, write the pending checks of this run (the deferred ones in scope) to a file in the phase run folder, one JSON object per line with task and verify, and create an empty report file. Give their paths to the stages and test_cmd as PHASE_TASK_CHECKS_PATH and PHASE_COVERED_CHECKS_PATH. Both files are new for every run, so an old report never counts.
  3. test_cmd appends the IDs of the tasks whose check it covered, one per line. After test_cmd exits 0 (and every stage passed), mark exactly those with todo verify --mark-verified --only <ids> --note that names test_cmd and the commit, and leave them out of the wave.
  4. Ignore IDs that are not in the list of this run, and print one warning that names them. A missing or empty report means that nothing is covered, so projects without a report keep their behaviour apart from the order.
  5. When test_cmd fails, also when an accepted baseline excuses the failure, nothing is marked. After a plain failure do not run the reported checks in this run: they stay pending, and the output says so. After an excused failure run them as usual, because TEST may pass.
  6. If HEAD changed while test_cmd ran, mark nothing and run all checks.
  7. Add covered (IDs) to deferred_checks in the JSON and the journal, and one human line, for example: task checks: 9 covered by test_cmd, 5 to run.
  8. Without changes on the todo side: the oldest supported todo already has --mark-verified --only; check this against MIN_TODO_VERSION.
  9. Tests: covered checks do not run and are verified after a pass; none is marked after a failure, an excused failure or a changed HEAD; unknown IDs are ignored with a warning; a stale report file is not used; without a report all checks run after test_cmd; the order of the steps.
- accept: A task check that test_cmd reports as covered is not run again and is marked verified only after test_cmd passed with exit 0 on the same commit; all other checks still run; without a report nothing is skipped.
- verify: cargo test --test run_tests --test todo_cli_tests
- attempts: 1
- verified: 2026-12-25
- commit: 9df648e4793fe3c0134dc68b3283f4f386a4ecf2
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-278-claude): done — phase run test runs test_cmd before the task checks and marks the checks it reports as covered; tests written, not run yet (CODE)
- note (2026-12-25, phase): stuck — verify failed after done: run_test_sets_no_changed_file_variable_without_a_start_commit | test result: FAILED. 91 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 9.83s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-279 · Land checks run at below-normal priority
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-277
- why: Since 1.2.0 the land check runs before the land lock, so several workers can compile at once at normal priority, which slows down live tests and the owner's own programs
- summary: When several workers check their code at the same time, the computer stays usable.
- final: Small and clear inside one part
- files: src/cmd/land.rs, src/queue.rs, tests/land_tests.rs, tests/queue_tests.rs
- read: src/cmd/run.rs, src/runner.rs
- steps:
  1. Lower the priority with queue::lower_priority() before the first land check command starts, also for phase land --check. Print a failure as a warning, as take_turn in src/cmd/run.rs does. In-process callers with Ctx.quiet (the tests) do not change their own priority.
  2. The checks stay outside the machine-wide queue: CODE never waits (DEC-069).
  3. Remove the unused waited field of LandGuard and the line in run_land_with_todo that only reads it.
  4. Test with the real binary: a land_check_cmd that writes down its own priority class reports below normal, in phase land and in phase land --check.
- accept: Every land check command runs at below-normal Windows priority; no land check waits for the machine-wide queue.
- verify: cargo test --test land_tests --test queue_tests
- attempts: 1
- verified: 2026-12-25
- commit: ac83b10068ca5bfcb80ece3d1ab7b719fd85da86
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-279-antigravity): done — Lower priority before land checks, remove unused LandGuard.waited, and add real-binary priority test
- note (2026-12-25, phase): stuck — verify failed after done: land_check_runs_at_below_normal_priority_outside_the_machine_queue | test result: FAILED. 52 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 27.36s | error: test failed, to rerun pass `--test land_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-280 · phase status says when a project in LIVE_TEST does not have the screen
- status: done
- owner: phase
- priority: P2 · difficulty: 2 · type: bug
- milestone: T-277
- why: After the owner frees the screen, the old project still says LIVE_TEST and its agent goes on testing by hand next to another project
- summary: A project that lost the screen is told so and how to get it back.
- final: Small and clear inside one part
- files: src/cmd/status.rs, tests/queue_cmd_tests.rs
- read: src/queue.rs, src/cmd/queue.rs, src/cmd/run.rs
- steps:
  1. In LIVE_TEST without an own screen claim, the Queue line of phase status says that this repository does not have the screen, names the project that has it if there is one, and says: do not test by hand; phase run live-check takes the screen when it is free.
  2. This covers a claim the owner removed, phase set live-test --force while another project has the screen, and a cycle that entered LIVE_TEST with a phase older than 1.1.0.
  3. No such line when the queue folder cannot be used, or while this repository waits in the Live lane, which has its own text.
  4. Add has_screen to data.queue in the JSON.
  5. Tests for each case.
- accept: phase status in LIVE_TEST always tells whether this repository has the screen, and how to get it when it does not.
- verify: cargo test --test queue_cmd_tests
- attempts: 1
- verified: 2026-12-25
- commit: 4d6a08881e28dd2724ff7c9f7fd71c64421b7357
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-280-claude): done — phase status says when LIVE_TEST lacks the screen; data.queue.has_screen added; tests written, run in TEST
- note (2026-12-25, phase): stuck — verify failed after done: status_queue_visibility_follows_phase_and_repo_rules | test result: FAILED. 12 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.20s | error: test failed, to rerun pass `--test queue_cmd_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-281 · Time of the task checks, and a second try after a timeout
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-277
- why: The time of the checks shows only as a gap between two journal entries, and a check that timed out while compiling gave back a finished task (GitHub #29)
- summary: The report shows how long the task checks took. A check that ran out of time gets a second chance.
- final: Small and clear inside one part
- depends: T-278
- files: src/cmd/run.rs, src/todo_cli.rs, tests/run_tests.rs
- read: src/timing.rs
- steps:
  1. Measure the time of the retry and the wave together. Print it (task checks: 5 run in 3 min 20 s) and add checks_ms to the run_test journal entry and the JSON. duration_ms of test_cmd stays as it is.
  2. When the wave reports a failure with timed_out, run todo verify --retry-given-back --only <those tasks> once, right after the wave. A check that passes then counts as passed and is no failure of the run; todo makes its task done again.
  3. A check that fails or times out again stays a failure. The report says timed out twice, or timed out and then failed, and names the todo setting verify_timeout_seconds.
  4. Other failures get no second try.
  5. Tests: time in output and journal; timeout then pass; timeout twice; a plain failure is not retried.
- accept: The report and the journal show the time of the task checks apart from test_cmd; a single timeout no longer gives a task back.
- verify: cargo test --test run_tests
- attempts: 1
- verified: 2026-12-25
- commit: d8432bbe10f7a1c2d3cb440f22fad92aaa62e919
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-281-antigravity): done — measured task-check duration in output, JSON and journal (checks_ms), and added a single retry after timed-out wave checks; tests written, not run yet (CODE)
- note (2026-12-25, phase): stuck — verify failed after done: run_test_sets_no_changed_file_variable_without_a_start_commit | test result: FAILED. 91 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 9.12s | error: test failed, to rerun pass `--test run_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-282 · Docs, playbooks and version 1.3.0
- status: done
- owner: phase-T-282-claude
- priority: P2 · difficulty: 2 · type: docs
- milestone: T-277
- why: A project only gains from the coverage report when its test script writes one, so it must be explained
- summary: The instructions explain how a test script reports what it covered, and the version becomes 1.3.0.
- final: Small and clear inside one part
- depends: T-281, T-279, T-280
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md, src/assets/worker.md, src/assets/SKILL.md, src/cmd/init.rs, tests/next_help_tests.rs, tests/skill_tests.rs, tests/init_tests.rs
- read: src/cmd/run.rs, src/cmd/land.rs, src/cmd/status.rs
- steps:
  1. README: the new order of phase run test, PHASE_TASK_CHECKS_PATH and PHASE_COVERED_CHECKS_PATH in the table of variables with a short PowerShell example, the rule that only a task check whose tests really ran may be reported, checks_ms, the second try after a timeout, the priority of land checks, and the screen line of phase status.
  2. Correct every sentence in the README, playbooks, skill and phase init template that names the old order (task checks before test_cmd).
  3. CHANGELOG 1.3.0 (M40, GitHub #29) and version 1.3.0 in Cargo.toml and Cargo.lock.
- accept: The documents describe the new order and how a test script reports covered checks; phase --version prints 1.3.0.
- verify: cargo test --test next_help_tests --test skill_tests --test init_tests
- verified: 2026-12-25
- commit: 1b86fa4dd80f856d2b742d5911fdaf95a4ab8656
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): From T-278: the playbooks still say that the task checks run before test_cmd; correct that. PowerShell 5.1 may append UTF-16 with >>; phase reads that too. When test_cmd fails, the checks it reported stay pending and do not run.
- note (2026-12-25, phase-T-282-claude): done — README, playbooks, skill and init template describe the new phase run test order and covered checks; CHANGELOG and version 1.3.0; tests not run yet (CODE)

### T-283 · [M41] GitHub #30 and #31: test-changed works with programs under cargo 1.100, and live-check works with bash scripts
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase test-changed runs Rust integration tests that start the package's own program, and skips unchanged units again with cargo 1.100, whose build folder looks different. Older cargo versions keep working. phase run live-check works when live_check_cmd is a bash script of Git for Windows, and a failed live check without any output says so. Released as v1.3.1.
- why: In a Rust project with a program, test-changed failed 109 of 199 tests and never skipped one (GitHub #30). A bash script as live check fails without a word (GitHub #31).
- summary: Choosing the tests to run works again for Rust programs with the newest Rust, and bash scripts work as live check.
- commit: 88abde6
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): done — Choosing the tests to run works again for Rust programs with the newest Rust, and bash scripts work as live check. Checked with a real Rust project; 1678 tests passed.

### T-284 · test-changed finds the compile inputs of a program under cargo 1.100
- status: done
- owner: phase-T-284-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-283
- why: One missing file list makes every unit of the package run always, so test-changed never skips anything (GitHub #30)
- summary: phase finds again which files a program was built from, so unchanged tests are skipped.
- final: A wrong match would skip needed tests; the search needs one careful design
- files: src/select/rust_run.rs, tests/select_rust_run_tests.rs
- read: src/cmd/test_changed.rs, src/select/trace.rs
- steps:
  1. Cause, reproduced with cargo 1.100.0: the lib and the test programs have their .d file beside them, but the program itself does not. Its artifact message names target/debug/demo-app.exe, and there is no target/debug/demo-app.d any more. The .d file is target/debug/build/demo-app/<hash>/out/demo_app.d, with - replaced by _ and without a hash in the name. find_dep_info in src/select/rust_run.rs finds nothing, so the inputs of the whole package count as unknown.
  2. In that folder lies the same program (demo_app.exe) as a hard link of the reported one: same file ID, seen on Windows. Keep the present search first, so older cargo versions work as before. When it finds nothing for a program, look in <profile folder>/build/<package>/*/out for a file that is the same file as the reported one, and take the .d file beside it.
  3. There can be several hash folders from other features or older builds. Never pick by name or time alone: a wrong .d file would skip a test that must run. When no folder holds the same file (cargo copies when it cannot link), a file with identical content counts too. Otherwise the inputs stay unknown and the units run, as today.
  4. Paths in the artifact messages mix / and \ on Windows.
  5. Tests: a package with a lib, a program and an integration test, built with the installed cargo, has known inputs that hold src/main.rs and src/lib.rs; two hash folders with different programs pick the right one; no match stays unknown; the old layout with the .d file beside the program still works (made by hand in a temp folder).
- accept: With cargo 1.100, a second phase test-changed without a change skips the units of a package that has a program; a change of src/main.rs selects them; the old layout works as before.
- verify: cargo test --test select_rust_run_tests
- verified: 2026-12-25
- commit: 817360e8759a688683f05088d8209846bdbe019f
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-284-claude): done — find_dep_info finds a program's .d file in build/<package>/<hash>/out by file ID, else by identical content; ambiguous or no match stays unknown. Tests written, not run (CODE).

### T-285 · run live-check works with bash scripts and says when a failed check printed nothing
- status: done
- owner: phase-T-285-antigravity
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-283
- why: The bash of Git for Windows cannot write to a file that is opened for appending only, so the script ends at its first output and even its error message is lost (GitHub #31)
- summary: A bash script can be used as live check, and a check that fails silently tells what to do.
- final: Small and clear inside one part
- files: src/runner.rs, src/cmd/run.rs, tests/runner_tests.rs, tests/run_tests.rs
- read: src/dispatch/launch.rs
- steps:
  1. OutputLog::create in src/runner.rs: open the log with write(true) instead of append(true), and correct its comment.
  2. This is safe: stdout, stderr and every child use one shared handle and so one shared position. Checked with 8 processes (bash and cmd) that wrote 4000 lines at once: all complete, none overwritten. The same check with append(true) made bash fail with exit 1 and an empty log.
  3. Make sure that no other code opens the log for writing a second time; a second opening would have its own position.
  4. When a live check fails and printed nothing, the report says so and suggests to run the command by hand in the repository. Put the same into the JSON as a warning. The exit 2 text stays.
  5. Tests: with Git for Windows installed, a bash command that writes to stdout and stderr passes in a keep_survivors run and both texts are in the output (skip with a printed reason when bash is not there; never use the bash of WSL); several writers at once lose no line; a silent failure prints the hint, a failure with output does not.
- accept: A live_check_cmd that is a bash script runs and its output is shown; a silent failure says that nothing was printed and what to try.
- verify: cargo test --test runner_tests --test run_tests
- verified: 2026-12-25
- commit: b38f9f84f121b96f48f4bbdc13708768eac67f97
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-285-antigravity): done — OutputLog uses write(true), silent live-check failures warn in human and JSON output, and tests added

### T-286 · test-changed gives integration tests the variables cargo gives them
- status: done
- owner: phase-T-286-claude
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-283
- why: phase starts the test programs itself and sets only CARGO_MANIFEST_DIR, so every test that looks for the package's own program fails (GitHub #30)
- summary: Tests that start the project's own program work when phase runs them directly.
- final: Small and clear inside one part
- depends: T-284
- files: src/select/rust_run.rs, src/select/mod.rs, src/cmd/test_changed.rs, tests/select_rust_run_tests.rs, tests/test_changed_tests.rs, src/select/dart_run.rs, src/select/js_run.rs, src/select/python_run.rs, tests/select_dart_run_tests.rs, tests/select_js_run_tests.rs, tests/select_python_run_tests.rs
- read: src/runner.rs, src/select/trace.rs
- steps:
  1. For the units of integration tests and benches set CARGO_BIN_EXE_<name> for every program of the package, with the name as in Cargo.toml (also with -) and the path of the executable from the artifact messages of the same build.
  2. For every directly started unit also set what cargo test sets at run time: CARGO, CARGO_MANIFEST_PATH and the CARGO_PKG_* variables, taken from cargo metadata.
  3. Today direct_command puts CARGO_MANIFEST_DIR into the command text. A cmd line holds only about 8000 characters, so pass the variables in the environment of the run instead (a field of UnitCommand), for traced units and for the second try alone.
  4. Check that the changed environment does not make the trace treat every unit as changed on each run: the paths and values must be the same from run to run.
  5. Tests: an integration test that reads CARGO_BIN_EXE_<name> with std::env::var and starts the program passes through unit_command, with a name that holds a -; compare the CARGO_* variables that a unit sees under phase with those under cargo test for the same package; the second run without a change skips the unit.
- accept: An integration test that finds its program through CARGO_BIN_EXE_<name> at run time, as assert_cmd does, passes in phase test-changed as it does in cargo test.
- verify: cargo test --test select_rust_run_tests --test test_changed_tests
- verified: 2026-12-25
- commit: 0b536f469dbe61828de8c51e4a01d2ee5682e0ed
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-286-claude): files added: src/select/dart_run.rs, src/select/js_run.rs, src/select/python_run.rs, tests/select_dart_run_tests.rs, tests/select_js_run_tests.rs, tests/select_python_run_tests.rs — UnitCommand gets an env field
- note (2026-12-25, phase-T-286-claude): done — UnitCommand has an env field; traced Rust units get CARGO, CARGO_MANIFEST_*, CARGO_PKG_* and, for integration tests, CARGO_BIN_EXE_<name>. Tests written, not run (CODE).

### T-287 · Changelog, README and version 1.3.1
- status: done
- owner: phase-T-287-antigravity
- priority: P2 · difficulty: 2 · type: docs
- milestone: T-283
- why: The fixes are released as 1.3.1
- summary: The notes describe both fixes, and the version becomes 1.3.1.
- final: Four small text changes that belong together
- depends: T-285, T-286
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock
- read: src/select/rust_run.rs, src/runner.rs
- steps:
  1. Add a section 1.3.1 with the date of the day at the top of CHANGELOG.md: one line per fix, with GitHub #30 and #31 and the task IDs.
  2. Set version 1.3.1 in Cargo.toml, then run cargo check --all-targets so that Cargo.lock follows.
  3. In the Test selection part of README.md, add one sentence: Rust units get the same CARGO_* variables as under cargo test, CARGO_BIN_EXE_<name> included.
- accept: CHANGELOG.md has a section 1.3.1 with both issues, and phase --version prints 1.3.1.
- verify: cargo run --quiet -- --version
- verified: 2026-12-25
- commit: 146306f3322982cad9ad138963bf7507de2cccc1
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-287-antigravity): done — Added 1.3.1 changelog entries for #30 and #31, bumped version to 1.3.1 in Cargo.toml and Cargo.lock, and documented Rust CARGO_* variables in README.md

### T-288 · [M42] phase history: a record of all cycles that an agent can read
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase history shows, for one project, every cycle done so far as compact text and as JSON: what it was for, its tasks with level, model and duration, each test, build and live run with result and time, why a run failed, waiting time and outcome, plus totals over all cycles. It is computed from the journal, so all earlier cycles are included and no second record exists. No web page, no view over several projects, no file in the repository. Released as v1.4.0.
- why: The owner wants a record of all cycles, how long they took and what ran, that an LLM can read (owner, 2026-12-25). The journal holds most of it, but only the times are easy to get.
- summary: One command gives an agent the full story of all finished cycles of a project: what was done, how long it took and what went wrong.
- commit: f44d950
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): done — One command, phase history, gives an agent the full story of all cycles of a project. Checked against the raw records of five projects without a difference; 1707 tests passed.

### T-289 · Build the full record of each cycle from the journal
- status: done
- owner: phase-T-289-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-288
- why: Everything phase history prints comes from one place that reads old and new journal entries alike
- summary: phase puts together what happened in each cycle from the log it already keeps.
- final: One model of a cycle; its parts only make sense together
- files: src/history.rs, src/lib.rs, tests/history_tests.rs
- read: src/timing.rs, src/state.rs, src/cmd/run.rs, src/cmd/land.rs, src/cmd/dispatch.rs, tests/cycle_time_tests.rs
- steps:
  1. New module src/history.rs: a pure function from the journal entries and now to one record per cycle. Reuse timing::cycle_times for the times and use the same borders of a cycle; do not compute the times a second time.
  2. Per cycle: id, start, end, outcome (clean, bugs filed, switched off, replaced, still running), scope, tasks, runs, returns to CODE with reason, forced phase changes, waiting time per lane.
  3. Per task: level, runner, model, effort, number of dispatches, dispatched at, landed at, the time between them, land commit, and what the land check did. Also adopted and deferred tasks. A task dispatched again or landed twice is one task with all its attempts.
  4. Per run (test, build, build that went back to CODE, live check): start, duration, waited time, result, commit, time of the task checks, checks given back, failed steps, warnings, and the end of the output of a failed run (output_tail, from the sibling task).
  5. An older entry lacks many fields: waited_ms, checks_ms, stages, steps, land_check, output_tail. A missing value is null in the record, never 0 or an empty list, so nobody mistakes unknown for none.
  6. Totals over the given cycles: count, outcomes, median and longest time per phase and in total, waiting time, first-try test passes, failed runs per target, tasks per model with median duration and number of repeated dispatches.
  7. Entries that cannot be parsed are skipped and counted. No panic on any journal.
  8. Tests: a full cycle; a cycle with a failed test and a return to CODE; two dispatches of one task; off and a new start in between; a running cycle; entries as phase 0.2 wrote them; the times equal those of phase log --cycles.
- accept: One function returns the complete record of every cycle and the totals from the journal alone; unknown values are null; the times agree with phase log --cycles.
- verify: cargo test --test history_tests
- verified: 2026-12-25
- commit: ea83c84a2cc62d4bd7d67c1bd939dd8f20a1c3b2
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-289-claude): done — src/history.rs: history(entries, now), totals(cycles) and parse_journal(raw); unknown values are null; tests not run yet (CODE)

### T-290 · Keep the end of the output of a failed run in the journal
- status: done
- owner: phase-T-290-antigravity
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-288
- why: A failed run is stored only as exit code 101 when the test script reports no steps, so nobody can tell later why it failed
- summary: When a test, build or live check fails, phase remembers the last lines it printed.
- final: Small and clear inside one part
- files: src/cmd/run.rs, tests/run_tests.rs
- read: src/runner.rs, src/steps.rs, src/integrity.rs
- steps:
  1. When test_cmd, a test stage, build_cmd or live_check_cmd fails, add output_tail to its journal entry: the last 30 non-empty lines of its output, at most 3000 characters, cut at the front, without colour codes. Take stderr and stdout in the order that is known; when both are captured apart, the end of each, with a line that names it.
  2. Do not add it to a run that passed. Add it to the JSON of the failed command only when it is not there already.
  3. The journal lies in the git common dir and is never pushed. Say in the doc comment that output can hold private data and must not be copied elsewhere.
  4. Tests: a failed test run, stage, build and live check have it; a passed run does not; long output is cut; colour codes are gone; text that is not UTF-8 does no harm; the integrity check still passes after reading the journal back.
- accept: The journal entry of every failed run holds the end of its output; passed runs are unchanged.
- verify: cargo test --test run_tests --test integrity_tests
- verified: 2026-12-25
- commit: 6feae3d1c4d3518299ae8e1f2ecd2fdf0a9d1280
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-290-antigravity): done — Added output_tail to failed test_cmd, test stage, build_cmd, and live_check_cmd journal entries (and failed live-check JSON report), with ANSI stripping, 30-line/3000-char front truncation, and tests.

### T-291 · phase history prints the record as text and JSON
- status: done
- owner: phase-T-291-claude
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-288
- why: An agent needs one command that answers what happened and how long it took, without reading the raw journal
- summary: One command lists all cycles of the project, or everything about one of them.
- final: Small and clear inside one part
- depends: T-289, T-290
- files: src/cmd/history.rs, src/cmd/mod.rs, src/cli.rs, src/main.rs, tests/history_cmd_tests.rs, tests/cli_parse_tests.rs
- read: src/history.rs, src/cmd/lifecycle.rs, src/cmd/queue.rs, src/todo_cli.rs
- steps:
  1. phase history: first the totals, then the newest cycles, newest first, 10 by default (--limit N, --all). Per cycle a few short lines: date, what it was for, outcome, times, waited time, runs with failures, tasks with model and duration.
  2. phase history <which>: everything about one cycle. <which> is last, a cycle ID, or a task or milestone ID, which picks every cycle that worked on it.
  3. Titles of tasks and milestones come from todo when it can be read, archived ones too; otherwise only the IDs are shown. A failing todo never fails the command.
  4. The text is for an LLM: plain lines with fixed words, no tables, no colours, times as 12m 30s, unknown values as unknown. The default output for 40 cycles stays below about 8000 characters; say how to see more when something was left out.
  5. --json gives the same record with seconds as numbers, null for unknown, and the times in RFC 3339.
  6. Read only: it changes no state, takes no lane and works in every phase. A journal that does not verify is still shown, with a warning at the top.
  7. phase log --cycles stays as it is.
  8. Tests: list, one cycle by each kind of name, unknown name (exit 1 with the known ones), empty journal, missing todo, --json, the size limit.
- accept: phase history answers in one call what each cycle was for, how long it took, which models did which tasks, what ran, what failed and why; --json holds the same.
- verify: cargo test --test history_cmd_tests --test cli_parse_tests
- verified: 2026-12-25
- commit: ca9a38b09e419ddf56a336022112719637ecdf2d
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): From T-289: src/history.rs has history(entries, now), totals(cycles) for any selection of cycles, and parse_journal(raw), which also reads a damaged journal. Null means unknown, for example failed_steps when the test command reported no steps. output_tail of a failed run is up to 30 lines: show it only for one cycle, and only the last few lines of it in the list.
- note (2026-12-25, phase-T-291-claude): done — phase history added (src/cmd/history.rs, tests/history_cmd_tests.rs); cargo check and clippy pass, tests not run yet (CODE)

### T-292 · Docs, playbook and skill for phase history; version 1.4.0
- status: done
- owner: phase-T-292-antigravity
- priority: P2 · difficulty: 2 · type: docs
- milestone: T-288
- why: Agents use a command only when their instructions name it
- summary: The instructions tell agents where to find the history, and the version becomes 1.4.0.
- final: Small and clear inside one part
- depends: T-291
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, AGENTS.md, src/assets/orchestrator.md, src/assets/SKILL.md, tests/next_help_tests.rs, tests/skill_tests.rs
- read: src/cmd/history.rs, src/history.rs, src/cli.rs
- steps:
  1. README: a section on phase history with a short real example, the JSON fields, what is unknown in cycles of older versions, and that output_tail can hold private data; the command table; AGENTS.md source layout (outside the managed blocks).
  2. Orchestrator playbook and skill: use phase history when the owner asks how long things take or what was done, and before planning a cycle whose tasks failed before. One or two sentences, no more.
  3. CHANGELOG 1.4.0 (M42) and version 1.4.0 in Cargo.toml and Cargo.lock.
- accept: The playbook, skill and README name phase history and what it is for; phase --version prints 1.4.0.
- verify: cargo test --test next_help_tests --test skill_tests
- verified: 2026-12-25
- commit: 294858e8329cd39ecb0522ac8d2c3feafee0eaf5
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-292-antigravity): done — Docs, playbook, skill and version 1.4.0 for phase history; cargo fmt, check and clippy pass

### T-293 · [M43] Two projects share the CPU: a second test or build starts when the PC has room
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: The compute lane of the machine-wide queue lets two projects run at once when the PC really has room: the measured CPU use is at most half and enough memory is free. Both runs keep the same below-normal priority, so Windows shares the cores by itself and an idle core is never reserved. When the PC is busy, the next run waits as today. phase run test --alone runs a test without a neighbour. Every run records how many cores and how much memory it used and which run was beside it. Released as v1.5.0.
- why: On 2026-12-25 the projects waited about 165 minutes for the compute lane, against 10 for the screen. In that time a Zephium build held the lane while it used 1 of 16 logical processors, with 14 GB of memory free, because its main crate compiles as one unit.
- summary: Tests and builds of two projects run at the same time when the computer has free processor cores and memory. When it is busy, the second one waits as before.
- commit: 59bcaee
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): done — Two projects can run their tests or builds at the same time when the computer has room; when it is busy, the next one waits and says why. 1761 tests passed and the live test passed, also beside a real project.

### T-294 · Every run records its CPU time and peak memory
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-293
- why: The queue needs the memory a run usually takes before it lets a second one start, and the owner should see whether a run uses the cores at all
- summary: Each test and build writes down how many processor cores and how much memory it used.
- final: One part, but it touches the process handling of every run
- files: src/runner.rs, src/cmd/run.rs, src/cmd/baseline.rs, tests/runner_tests.rs, tests/run_tests.rs, tests/select_dart_run_tests.rs, tests/select_js_run_tests.rs, tests/select_python_run_tests.rs, tests/test_changed_tests.rs
- read: src/history.rs, src/timing.rs, src/cmd/test_changed.rs
- steps:
  1. Before the Job Object of a command in src/runner.rs is closed, query it: JobObjectBasicAccountingInformation (user plus kernel time) and PeakJobMemoryUsed of JobObjectExtendedLimitInformation. Processes that already ended are included in both.
  2. Add cpu_ms and peak_memory_bytes to RunOutcome, both Option: None when there is no Job Object or the query fails. A failed query is never an error of the run.
  3. Add them up for one phase run test or build: the CPU times of the stages, test_cmd and the task checks are summed, of the peaks the largest counts. Processes phase does not start through src/runner.rs may be missing; then leave the value out instead of recording one that is too small.
  4. Write cpu_ms and peak_memory_bytes into the journal entry and the JSON of run test, run build and baseline. Old entries without them stay valid.
  5. Tests: a command that keeps one core busy for a second reports about that CPU time, also when a grandchild did the work; one that holds 200 MB reports at least that; a journal without the values still reads.
- accept: A new test, build or baseline entry holds its CPU time and its peak memory, grandchildren included; a value that cannot be read is absent, never wrong.
- verify: cargo test --test runner_tests --test run_tests
- attempts: 1
- verified: 2026-12-25
- commit: c5e3dae921b57613311326b2613c3a5b7003c2ca
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-294-claude): files added: tests/select_dart_run_tests.rs, tests/select_js_run_tests.rs, tests/select_python_run_tests.rs, tests/test_changed_tests.rs — They build RunOutcome literals, which must name the two new fields to compile
- note (2026-12-25, phase-T-294-claude): done — run test, run build and baseline record cpu_ms and peak_memory_bytes from the Job Object. The keys are left out when unknown, which includes every run test in which todo itself ran a task check, because todo starts those outside src/runner.rs. Tests written, not run (CODE).
- note (2026-12-25, phase): stuck — verify failed after done: run_meter_measures_children_nests_and_keeps_survivors | test result: FAILED. 30 passed; 1 failed; 3 ignored; 0 measured; 0 filtered out; finished in 4.38s | error: test failed, to rerun pass `--test runner_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-295 · Measure the CPU use and the free memory of the whole PC
- status: done
- owner: phase-T-295-antigravity
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-293
- why: A second run may start only when the PC has room, and that must be measured, not guessed from a fixed number of cores
- summary: phase can see how busy the computer is and how much memory is free.
- final: Small and clear, with Windows calls that need care
- files: src/load.rs, src/lib.rs, Cargo.toml, Cargo.lock, tests/load_tests.rs
- read: src/queue.rs, src/lock.rs
- steps:
  1. New module src/load.rs. LoadMeter takes a sample with GetSystemTimes and answers the average CPU use of the whole PC over the last 15 seconds as a share from 0 to 1. It answers None until it has samples over the full 15 seconds. Kernel time of GetSystemTimes contains the idle time.
  2. available_memory() answers ullAvailPhys of GlobalMemoryStatusEx, limited by the free commit (ullAvailPageFile), as Option<u64>. Add the windows-sys feature Win32_System_SystemInformation.
  3. Keep the arithmetic apart from the Windows calls, so that tests feed in samples and times. Outside Windows both answer None.
  4. Tests: idle, half and full use from given samples; a window that is too short gives None; a clock or counter that goes backwards gives None instead of a panic; the real calls answer plausible values on Windows.
- accept: The meter answers the average CPU use of the last 15 seconds and the memory that is free, or None when it does not know.
- verify: cargo test --test load_tests
- verified: 2026-12-25
- commit: 8604f595a22f80acc756b4a0f31f3ea9fdfdda23
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-295-antigravity): done — Added src/load.rs with LoadMeter (GetSystemTimes 15s sliding window) and available_memory (GlobalMemoryStatusEx), plus tests/load_tests.rs; cargo fmt, check, and clippy clean

### T-296 · The compute lane has two seats, and the second is given only when the PC has room
- status: done
- owner: phase
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-293
- why: One run at a time leaves most cores unused whenever a run compiles or tests on one core
- summary: A second project may start its test or build while the first is still running, if the computer has room.
- final: The rules for two holders, the line and nested runs only make sense together
- depends: T-294,T-295
- files: src/queue.rs, tests/queue_tests.rs, tests/queue_cmd_tests.rs, src/cmd/run.rs, src/cmd/lifecycle.rs, tests/land_tests.rs, tests/lifecycle_tests.rs, tests/run_tests.rs, tests/queue_run_tests.rs
- read: src/load.rs, src/cmd/run.rs, src/cmd/queue.rs, src/cmd/status.rs, src/lock.rs
- steps:
  1. Two seats for the Compute lane, each with its own OS lock and record: compute.lock with compute.json as today, and compute.2.lock with compute.2.json. A run takes the first free seat. The Live lane and LandLine do not change.
  2. With no other compute run, the first in line starts at once, as today. Next to a running one, the first in line may start only when all of this is true: a seat is free; the other run is of another repository (compare the common git folder); neither of the two asked to run alone; the average CPU use of the last 15 seconds is at most 50 percent; the free memory is at least the usual peak of both runs plus 2 GB. A run without a known peak counts as 4 GB. Keep these numbers as named constants.
  3. Only the first in line may start. Nobody overtakes, also when a later run would fit, so a large run cannot be passed over for ever.
  4. Anything unknown means wait: no CPU average yet, memory not readable, a seat that is locked but whose record cannot be read.
  5. Check the conditions again after the seat's lock is taken and before the record is written, as the code for the screen does, and give the seat back when they no longer hold.
  6. Request and Entry get alone (bool) and expected_peak_bytes (Option), both with a serde default, so that records of an older phase still read. An older phase knows only compute.lock and stays correct for seat one.
  7. Nested runs: surrounding() accepts the token of either compute holder. A run inside one of them never waits for the other.
  8. QueueGuard gets shared_with(): every run that was beside this one at any time, not only at its start. A run writes its neighbour into both records when it starts; read it before the guard is dropped.
  9. LaneSnapshot gets holders (all of them) and keeps holder as the first. WaitStatus says why the first in line waits: busy CPU, too little memory, the same repository, a run that runs alone, or no free seat.
  10. The meter of src/load.rs goes behind a small trait or a function field of Queue, so that tests set the values.
  11. Tests: two repositories run together with room; the second waits with a busy CPU, too little memory, an unknown value, the same repository, alone on either side; a third always waits; order of arrival is kept; a killed run frees only its own seat; a nested run in seat two does not wait; the seat is given back when the conditions change; an old record without the new fields reads. Correct the existing tests that expect one holder.
- accept: Two runs of different repositories share the compute lane only when CPU and memory were measured as free enough; in every other case, and whenever a value is unknown, the lane behaves as today and in order of arrival.
- verify: cargo test --test queue_tests --test queue_cmd_tests
- attempts: 1
- verified: 2026-12-25
- commit: 609a6d7255706005c8509fe5eda2531efa09aec0
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-296-claude): files added: src/cmd/run.rs, src/cmd/lifecycle.rs, tests/land_tests.rs, tests/lifecycle_tests.rs, tests/run_tests.rs, tests/queue_run_tests.rs — the new struct fields must be filled there so that it compiles
- note (2026-12-25, phase-T-296-claude): done — Compute lane has two seats (compute.lock, compute.2.lock); the first in line starts beside a run only when the PC has room. Added on the coordinator's word: the neighbour must have run for the 15 s window, else the CPU use counts as unknown (WaitReason::Measuring). WaitReason has two more values than the brief: Measuring and Unknown. For T-297: src/queue.rs is not in its files, so the reason has to be printed in src/cmd/run.rs from WaitStatus.reason and WaitReason::as_str; WaitStatus::line is unchanged. With --no-wait a run never starts beside another one, because the CPU average is not known at once. An older phase that takes seat one beside a run in seat two checks no conditions and is not recorded as a neighbour. Tests written, not run (CODE); clippy clean.
- note (2026-12-25, phase): stuck — verify failed after done: an_unknown_free_memory_at_the_start_counts_the_whole_peak | test result: FAILED. 49 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.60s | error: test failed, to rerun pass `--test queue_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-297 · Runs pass on their needs, say who ran beside them, and phase run test --alone
- status: done
- owner: phase-T-297-antigravity
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-293
- why: Tests that depend on the clock can fail on a busy PC, so the agent must see that a run was shared and be able to repeat it alone
- summary: A failed test says whether another project was running beside it, and it can be repeated alone.
- final: One part with a few decisions
- depends: T-296
- files: src/cmd/run.rs, src/cli.rs, src/cmd/baseline.rs, src/cmd/test_changed.rs, tests/queue_run_tests.rs, tests/run_tests.rs, tests/baseline_tests.rs, tests/cli_parse_tests.rs, src/runner.rs, tests/runner_tests.rs
- read: src/queue.rs, src/runner.rs, src/history.rs
- steps:
  1. Measure the whole run, so that a phase run test with task checks gets its values too (today they are absent, because todo starts those checks outside src/runner.rs). In take_turn, when a compute run got its turn on the command line, put the phase process itself into its own Job Object without kill-on-close; every child inherits it, todo and its checks included, and the jobs of src/runner.rs nest inside it. Read CPU time and peak memory from it just before the journal entry is written and use them instead of the RunUsage sum. The sum stays only as the fallback when the Job Object cannot be made and for quiet callers. Survivors of a command must live on after phase ends. Test with the real binary: a run whose task check, started by a fake todo, keeps a core busy and holds 200 MB records at least that.
  2. take_turn fills expected_peak_bytes from the last passed run of the same target in the journal, next to expected_ms.
  3. New option --alone for phase run test: it waits until no other compute run is active and keeps the second seat closed while it runs. phase baseline always runs alone, because its list of accepted failures must not hold failures of a busy PC. --alone is refused for run live-check and run build with exit 2.
  4. Print one line when a run starts beside another one, with the project and the target, and the reason in the waiting line when it has to wait.
  5. Write shared_with (project and target of each neighbour, also of one that came later) into the journal entry and the JSON of run test and run build. It is an empty list for a run that was alone.
  6. A failed run test that was shared prints: Zephium (build) ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone. The command is also in next. Nothing is repeated by itself, and the result stays a failure.
  7. Tests with the real binary and a queue folder of their own: --alone waits and lets nobody in; the hint appears only after a shared failure; shared_with is written for the earlier and the later run.
- accept: A shared run is recorded as shared on both sides, a shared failure names its neighbour and the command to repeat it alone, with --alone no other test or build runs at the same time, and a test run with task checks records CPU time and peak memory with the checks included.
- verify: cargo test --test queue_run_tests --test run_tests --test baseline_tests --test cli_parse_tests
- verified: 2026-12-25
- commit: 5dcf60ea7378f0bfed5071422092fc072a702973
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): files added: src/runner.rs, tests/runner_tests.rs — the job object for the whole run belongs next to the one of a command
- note (2026-12-25, phase-T-297-antigravity): done — Whole-run accounting Job Object (runner::RunMeter, no kill-on-close) measures compute runs including todo task checks with RunUsage sum fallback; take_turn passes expected_peak_bytes from last passed run, prints wait reasons and running-beside notice; added --alone to phase run test (exit 2 on build/live-check/clean) and always-alone baseline; shared_with ([{project, target}]) recorded in run_test/run_build/build_bounce journal and JSON; failed shared run test adds neighbour hint and phase run test --alone to next. Tests written (CODE, not run); fmt/check/clippy clean.

### T-298 · phase queue and phase status show both running projects
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-293
- why: With two runs at once, the owner must see both and why the next one still waits
- summary: The queue display lists every running project and tells why the next one waits.
- final: Small and clear; the steps are written down
- depends: T-296
- files: src/cmd/queue.rs, src/cmd/status.rs, src/queue.rs, tests/queue_cmd_tests.rs, tests/queue_tests.rs
- read: src/load.rs, src/cmd/run.rs
- steps:
  1. phase queue prints one Compute line per running project, in seat order, and then the waiting ones as today.
  2. The first waiting one gets its reason, for example: waits because the CPU is busy. The process that waits writes the reason into its own ticket record, and only when it changed; phase queue stays read-only and measures nothing.
  3. JSON: new holders list and reason; holder stays the first one, so existing readers keep working.
  4. phase status: the Queue line finds this repository in either seat and names the neighbour.
  5. Tests: no, one and two holders, with and without a waiting run, for text and JSON.
- accept: phase queue and phase status show every running test or build and the reason why the first in line waits.
- verify: cargo test --test queue_cmd_tests --test queue_tests
- attempts: 1
- verified: 2026-12-25
- commit: 7da4544e652510e995960daf9d510a320ccb71b6
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-298-claude): done — phase queue prints one Compute line per holder and the first waiter's reason; JSON has holders and reason; status finds either seat and names the neighbour. Tests written, not run (CODE); clippy clean.
- note (2026-12-25, phase): stuck — verify failed after done: an_unknown_free_memory_at_the_start_counts_the_whole_peak | test result: FAILED. 49 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.56s | error: test failed, to rerun pass `--test queue_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-299 · phase history shows the cores, the memory and the neighbour of each run
- status: done
- owner: phase-T-299-antigravity
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-293
- why: Afterwards the owner wants to see whether sharing saved time, or made runs slower or fail
- summary: The record of all cycles shows how much of the computer each run used and whether it was shared.
- final: Small and clear; the steps are written down
- depends: T-297
- files: src/history.rs, src/cmd/history.rs, tests/history_tests.rs, tests/history_cmd_tests.rs
- read: src/cmd/run.rs
- steps:
  1. Per run: average cores (cpu_ms divided by the duration), peak memory and shared_with. All three are unknown for older entries, never 0.
  2. The detail view of one cycle prints them, for example: build 15m 10s, 1.4 cores, 3.4 GB, beside MusicDownloader (test).
  3. The totals get one line: how many runs were shared, and how many of the shared and of the unshared test runs failed.
  4. JSON gets the same values. Tests with new, old and mixed entries.
- accept: phase history shows cores, peak memory and neighbour of each new run, unknown for old ones, and the failures of shared and unshared test runs.
- verify: cargo test --test history_tests --test history_cmd_tests
- verified: 2026-12-25
- commit: 550a6f0a4a49b565faeda670f1ca0a4b44004402
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, phase-T-299-antigravity): done — Added average_cores, peak_memory_bytes, and shared_with to history::Run and SharedRuns to history::Totals; detail view prints cores, memory, and beside/alone/unknown per run; totals prints shared run count and shared vs unshared test failure counts; JSON exposes the same fields with nulls for older entries; tests added for new, old, and mixed entries; fmt/check/clippy clean.

### T-300 · Docs, playbook and skill for shared runs; version 1.5.0
- status: done
- owner: phase-T-300-antigravity
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-293
- why: Agents in the other projects must know that a run can be shared and when to use --alone
- summary: The guides explain how two projects share the computer, and the version is raised.
- final: Small and clear; the steps are written down
- depends: T-297,T-298,T-299
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/, .claude/skills/phase/, .agents/skills/phase/, src/cmd/lifecycle.rs, src/cmd/queue.rs, src/cmd/run.rs, src/cmd/baseline.rs, src/cmd/status.rs, src/guard/protect.rs, src/history.rs, src/owner.rs, tests/land_tests.rs, tests/next_help_tests.rs, tests/queue_cmd_tests.rs, tests/queue_run_tests.rs
- read: src/queue.rs, src/cli.rs
- steps:
  1. README: the section about the machine-wide queue describes the two seats, the conditions with their numbers, --alone, and that there is still nothing to set in phase.toml. Correct every place that says one test or build at a time.
  2. Orchestrator playbook and skill: after a failed shared test that looks like a timeout, use phase run test --alone; do not use it by default.
  3. Changelog and version 1.5.0. Examples show real output of the built program or none.
- accept: No text says any more that only one test or build runs at a time, and the version is 1.5.0.
- verify: cargo test --test next_help_tests --test skill_tests
- verified: 2026-12-25
- commit: 462d6717f773f726c4eb5a2c658aa00dfeaef548
- by: Reynan Henry Tandoyo
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): The decision for the queue is now DEC-074. Replace DEC-069 and DEC-073 with DEC-074 in the README, the assets, the skills, the comments of the source and the test that looks for the number; the old changelog entries stay. Take the memory rule from DEC-074: the usual peak of the waiting run, what the running one still needs up to its usual peak, and 2 GB.
- note (2026-12-25, claude-opus-5.5): files added: src/cmd/lifecycle.rs, src/cmd/queue.rs, src/cmd/run.rs, src/cmd/baseline.rs, src/cmd/status.rs, src/guard/protect.rs, src/history.rs, src/owner.rs, tests/land_tests.rs, tests/next_help_tests.rs, tests/queue_cmd_tests.rs, tests/queue_run_tests.rs — only the decision number in comments and texts changes there
- note (2026-12-25, phase-T-300-antigravity): done — Updated README machine queue and history docs for two compute seats, DEC-074 numbers/memory rule, and --alone; updated orchestrator/worker playbooks and synced Claude/Antigravity skills; bumped version to 1.5.0 with CHANGELOG entry; updated DEC-068/DEC-069/DEC-073 references to DEC-074 across listed source/test files. fmt/check/clippy clean.

### T-301 · The memory check no longer counts twice what the running project already uses
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-293
- why: The check asks for the whole usual peak of both runs as free memory, although the running one has already taken a part of it, so two larger builds would hardly ever share the PC
- summary: The second project can start when there is really enough memory for both, not only when there is far too much.
- final: Small, but the arithmetic decides whether the PC runs out of memory
- depends: T-298
- files: src/queue.rs, tests/queue_tests.rs
- read: src/load.rs, src/cmd/run.rs
- steps:
  1. The record of a running compute command gets the free memory of the PC at its start (Option, serde default), taken from the measurement that let it start.
  2. In check_room, what the running command still needs is its usual peak minus what the free memory has dropped since its start, never below 0 and never above its usual peak. Needed is the usual peak of the waiting run, plus that rest, plus SPARE_MEMORY_BYTES. The 4 GB for a run without a known peak stay.
  3. When the free memory at the start is not known, as in the record of an older phase, count the whole usual peak as today.
  4. Correct the comments of the constants and of check_room.
  5. Tests with a given meter: a running command that already took its peak leaves room for a run that the old rule refused; one that has taken nothing yet is counted in full; memory that became free since its start does not make the rest larger than the peak; an unknown start value counts the whole peak; too little memory still waits.
- accept: The second run starts when the free memory covers its own usual peak, what the running one still needs up to its usual peak, and 2 GB; an unknown start value counts the whole peak.
- verify: cargo test --test queue_tests
- attempts: 1
- verified: 2026-12-25
- commit: 9fa63912702a02d65d8fdcbc79668053e07b1b7a
- note (2026-12-25, claude-opus-5.5): added
- note (2026-12-25, claude-opus-5.5): The decision for this rule is DEC-074, which replaces DEC-073. Change the DEC-073 references in src/queue.rs and tests/queue_tests.rs to DEC-074.
- note (2026-12-25, phase-T-301-claude): done — The compute record keeps the free memory at its start; check_room counts only what the running command still needs of its peak. Tests written, not run (CODE); clippy clean.
- note (2026-12-25, phase): stuck — verify failed after done: an_unknown_free_memory_at_the_start_counts_the_whole_peak | test result: FAILED. 49 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.60s | error: test failed, to rerun pass `--test queue_tests`
- note (2026-12-25, phase): done — verify passed again after give-back

### T-302 · [M44] GitHub #32, #33, #36 to #39: landing without needless checks, a guard that judges only real work orders, and short output
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase land runs the built-in Rust check only when a changed file can really affect it, and fresh worktrees share the compiled dependencies. A task that was dispatched again or landed by the orchestrator can be finished. The guard refuses a direct worker start only while a cycle runs and only for a real work order, and its refusals are short. phase status is short in DONE and OFF. phase help <command> works. Released as v1.6.0.
- why: Six reports from the projects that use phase 1.5.0. In Zephium 3,510 of 3,584 files outside the Rust packages force a full Rust check at every land, although only about 166 can matter.
- summary: Fixes six reported problems: slow landings, tasks that could not be finished after a restart, a wrong refusal, and output that is too long.
- commit: 6ff60a8
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, claude-opus-5.5): done — Landings check Rust code only when it matters, restarted and hand-made landings can be finished, the guard only stops real work orders, and the output is short. 1827 tests and 22 live checks passed.

### T-303 · phase land skips the Rust check unless a Rust file really names the changed file
- status: done
- owner: phase-T-303-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-302
- why: GitHub #32, points 1 to 3. referenced_from_packages compares every single part of a path with the text of every Rust file that can leave its package, so a common folder name such as src always counts as a reference. In Zephium 3,510 of 3,584 outside files are affected today; a trial of the rule below gave 166.
- summary: Changes to interface files no longer start a long Rust check when nothing in the Rust code uses them.
- final: The rule, its exceptions and its output only make sense together
- files: src/presets.rs, tests/presets_tests.rs, src/cmd/land.rs, tests/land_tests.rs
- steps:
  1. Replace the rule of referenced_from_packages in src/presets.rs. For a Rust file that is not a build script, take its string literals that contain .. (normal and raw strings, backslashes read as /). Resolve each against the folder of the file and against its package folder, because concat!(env!("CARGO_MANIFEST_DIR"), "/../x") starts there. An outside path is referenced when a literal resolves to the path itself or to a folder above it. The repository root itself never counts.
  2. A build script (build.rs, or the file named by package.build) can put a path together from parts, so its rule stays wider: the path is referenced when a literal of the script has the file name or the first folder of the path as one whole part. Use the escape markers only to decide which files are read, as today.
  3. Never match one folder name in the middle of a path, such as src, lib, components or tests, on its own.
  4. Compare without case on Windows, as the other path helpers of this file do. A file that cannot be read still gives Unsure, so the check runs.
  5. Return the Rust file that caused the match with each referenced path. phase land prints it before the check, for example: Land check needed: ui/src/a.json is named by crates/app/src/lib.rs. Put it in data.land_check and the journal as well, as an optional field.
  6. Tests: a workspace with a crate that has include_str!("../../ui/src/a.json"): a change to ui/src/b.svelte skips the check and a change to ui/src/a.json runs it; #[path] and CARGO_MANIFEST_DIR forms; a folder literal; a build script that joins the parts; a literal that resolves to the repository root references nothing. Keep the README.md test of tests/presets_tests.rs.
- accept: A change to files that no Rust file names skips the built-in check; a change to a file that a Rust file or a build script names still runs it, and the output says which Rust file caused it.
- verify: cargo test --test presets_tests --test land_tests
- verified: 2026-12-26
- commit: 3dfc8fd8d3230956fbfb815749ccb3eb3869b42a
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-303-claude): done — References are resolved from string literals; build scripts match by file name or first folder; land_check.referenced names the Rust file. Tests not run yet (CODE).

### T-304 · Fresh worktrees share the compiled dependencies of the land check and check one after the other
- status: done
- owner: phase-T-304-antigravity
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-302
- why: GitHub #32, point 4. Every new worktree compiles all dependencies for its own check, so four landing workers started more than 50 rustc processes and left under 3 GB of memory.
- summary: When several workers finish together, their checks take turns and reuse what is already compiled, so the computer stays usable.
- final: One part, but the order of two locks has to be understood
- depends: T-303
- files: src/cmd/land.rs, src/queue.rs, src/cmd/finish.rs, tests/land_tests.rs, tests/queue_tests.rs, tests/finish_tests.rs
- read: src/runner.rs, src/lock.rs, src/cmd/status.rs
- steps:
  1. Only for the built-in Rust check, never for an owner's land_check_cmd, and only when the worktree has no target folder of its own at its root and CARGO_TARGET_DIR is not set. In every other case nothing changes.
  2. In that case set CARGO_TARGET_DIR to <main checkout>/target/phase-land-check, but only when git ignores that folder in the main checkout. When it does not, run the check as today.
  3. Before such a check, wait in a line of its own in the phase folder of the repository, built with the same Line type as LandLine in src/queue.rs under the name land-check. Order of arrival, no time limit, a killed waiter leaves the line. Print one line when the wait starts and when the place changes.
  4. A check that runs under the land lock does not join this line, so the land line never waits for it; it still uses the shared folder. Cargo itself locks the folder.
  5. phase finish deletes target/phase-land-check of the main checkout, because cargo clean --profile dev keeps it. Follow no links there. phase finish --dry-run lists it.
  6. Tests with a fake check command: two worktrees without a target folder run one after the other and see the same CARGO_TARGET_DIR; a worktree with its own target folder does not wait and gets no variable; an owner's land_check_cmd gets none; a folder that git does not ignore is not used; phase finish removes the folder.
- accept: Two workers with fresh worktrees never compile the dependencies at the same time, the second one reuses them, and phase finish leaves no shared check folder behind.
- verify: cargo test --test land_tests --test queue_tests --test finish_tests
- verified: 2026-12-26
- commit: ccaaac80d5bf682408e58a819e48d6854211ff23
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-304-antigravity): done — Built-in Rust land checks in fresh worktrees share target/phase-land-check (when gitignored and CARGO_TARGET_DIR is unset) and serialize via land-check line before the land lock; under-lock checks skip the line; phase finish deletes target/phase-land-check without following links and lists it in --dry-run. Static checks green; tests not run yet (CODE).

### T-305 · phase dispatch --again records the new worktree also when it has the old name
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-302
- why: GitHub #33, point 1. locate_worktree skips every folder that an earlier dispatch of the task used. When the first worktree was removed, Orca gives the new one the same name, so the record has neither folder nor branch and phase land refuses. This happened to Zephium's T-1196 on 2026-12-25.
- summary: A task that is started a second time can be landed like any other.
- final: Small and clear, inside one function and its caller
- files: src/cmd/dispatch.rs, tests/dispatch_tests.rs
- read: src/git.rs
- steps:
  1. Read the list of linked worktrees before the launch command runs. After it, an earlier worktree is skipped only when it was already in that list; a worktree that appeared since then is the new one, whatever its name.
  2. Prefer a worktree that appeared during the launch over one that was there before. Keep the order of today otherwise: the receipt first, then the folder name, then the branch name.
  3. When no worktree is found after a launch with the default launcher, print a warning in the report that phase land will not know the branch, instead of staying silent.
  4. Tests: dispatch, remove the worktree, dispatch --again with a launcher that makes the same folder again: folder and branch are recorded; dispatch --again while the old worktree still exists and the launcher makes <id>-2: the new one is recorded, not the old one.
- accept: After phase dispatch --again the record names the folder and the branch of the new worktree, whether or not it has the name of the old one.
- verify: cargo test --test dispatch_tests
- attempts: 1
- verified: 2026-12-26
- commit: 3449bec044837f1047661fe8ca5b7ceaadccbad4
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-305-antigravity): done — Recorded worktrees appearing during launch (including reused folder names on --again), preferred newly appeared worktrees over preexisting ones, and warned when the default launcher finds no worktree.
- note (2026-12-26, phase): stuck — verify failed after done: dispatch_again_records_a_recreated_worktree_with_the_same_folder_name | test result: FAILED. 50 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 9.75s | error: test failed, to rerun pass `--test dispatch_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-306 · phase land --already-landed finishes a landing that the orchestrator took over
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-302
- why: GitHub #33, point 2. When the orchestrator put a worker's commit on the target branch by hand, phase leave, phase advance and phase adopt all refused, and only a new dispatch was offered.
- summary: Work that was merged by hand can be recorded, so the task counts as finished without starting a new worker.
- final: The check of the contents, the record and the gate only work together
- depends: T-304, T-305
- files: src/cmd/land.rs, src/cli.rs, src/git.rs, src/gates.rs, tests/land_tests.rs, tests/cli_parse_tests.rs, tests/git_tests.rs, tests/gates_tests.rs
- read: src/cmd/dispatch.rs, src/cmd/adopt.rs, src/worktree_ops.rs, src/state.rs
- steps:
  1. Add --already-landed <COMMIT> to phase land; it conflicts with --check. It works in CODE from the main checkout or the task worktree and needs a dispatch record of this cycle.
  2. Refuse unless the commit is contained in the target branch of the main checkout and is newer than the start commit of the cycle.
  3. Check that the worker's changes are really there: for every path the task branch changed since its merge base with the parent of the commit, the content at the commit equals the content at the tip of the task branch. A deleted file must be missing in both. Otherwise refuse and list up to ten differing paths. There is no way around this check; the hint says to resolve it in the worktree and run phase land as usual.
  4. When it holds, write the land record and a land journal entry with taken_over: true. Push nothing and run no land check. When the task is not done yet, run todo done under the agent name of the dispatch record, as a normal land does; when it is done, leave it.
  5. When a dispatch record names no branch, find_dispatch and phase leave use the linked worktree whose folder or branch name matches the task, with the rule of matches_task_worktree_name. More than one match refuses and names them. This also helps records written by older versions.
  6. The gate blocker for a task finished by somebody else names phase land <id> --already-landed <commit> as its fix when the dispatched worker has no land record, and phase dispatch <id> --again as the other way in its text.
  7. Tests: a cherry-picked commit is accepted, then phase leave and the CODE gate pass; a commit that misses one change is refused with the path; a commit outside the target is refused; a record without a branch lands.
- accept: After a cherry-pick by the orchestrator, one command records the landing, phase leave removes the worktree and phase advance passes; a commit without all of the worker's changes is refused.
- verify: cargo test --test land_tests --test git_tests --test gates_tests --test cli_parse_tests
- attempts: 1
- verified: 2026-12-26
- commit: 66cd6a6f7557bfdd8e15288c7bd67c656328cd47
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-306-claude): done — phase land --already-landed <commit> checks that the commit on the target holds every change of the task branch, moves the task branch to it, records the land with taken_over and runs todo done when needed; records without a branch find their worktree by name; the gate blocker names the new command. Clippy green; tests not run yet (CODE).
- note (2026-12-26, phase): stuck — verify failed after done: move_branch_to_moves_the_branch_and_keeps_a_local_change_safe | test result: FAILED. 59 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 9.03s | error: test failed, to rerun pass `--test git_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-307 · phase land waits for a clean main checkout instead of throwing away its check
- status: done
- owner: phase-T-307-antigravity
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-302
- why: GitHub #33, point 3. A land ended with a refusal after a check of many minutes, only because the main checkout had uncommitted changes in the same files.
- summary: A finished worker waits a while when the main folder has unsaved changes, and a repeated try does not start the long check again.
- final: The wait and the kept check both live in the same loop
- depends: T-306, T-310
- files: src/cmd/land.rs, src/queue.rs, src/cmd/status.rs, tests/land_tests.rs, tests/queue_tests.rs
- read: src/git.rs, src/atomic.rs
- steps:
  1. Before the land check, compare the dirty paths of the main checkout with the files the branch changes. When they overlap, print one line that names them, so that they can be committed while the check runs. Do not refuse yet.
  2. When the fast-forward is refused because of local changes, keep the land lock and try again every five seconds for at most ten minutes. Print the files once, and again when they change. Then refuse as today. Keep both times as named constants, and let tests set them.
  3. While it waits, the target may move: go through the same loop as for a moved target, so that the rebase and the check rules of DEC-070 still hold.
  4. The land record that phase status reads gets an optional reason. The Land: line then says, for example: Land: T-012 waits for a clean main checkout (TODO.md, src/a.rs).
  5. After a passed land check, write command, source, target commit and head commit to run/land-check-<task>.json in the phase folder. The next phase land of the task starts from that pass when the command, the source and the rebased head commit are the same; the rules for a moved target decide the rest. Delete the file after the land.
  6. Tests: a dirty file is committed during the wait and the land finishes; the time runs out and the refusal names the file; the second phase land does not run the check command again; a changed head runs it again.
- accept: Uncommitted changes in the main checkout delay a land but do not end it at once, phase status names them, and a passed check of the same commit is not run again.
- verify: cargo test --test land_tests --test queue_tests
- verified: 2026-12-26
- commit: 4a7fa1b579e63e20392aa87bc098b1978b3632d3
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-307-antigravity): done — Added early dirty-main overlap warning before the land check, retry wait loop (5s interval up to 10 min, named constants and test overrides) that follows DEC-070 moved-target rules while holding the land lock, optional LandEntry reason shown on phase status Land: line, and run/land-check-<task>.json pass cache reused on repeat lands and deleted after landing. Static checks (fmt, clippy, cargo check) pass; tests deferred to TEST.

### T-308 · The guard refuses a direct worker start only for a real work order of the running cycle
- status: done
- owner: phase-T-308-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-302
- why: GitHub #39. The guard refused a research subagent because its text named a form called T-1, although no cycle was running. evaluate_protect applies the rule in every phase and takes any T- with a digit for a task.
- summary: Helper agents are no longer stopped because their text happens to contain something that looks like a task number.
- final: The rule for a work order needs a few decisions that stay inside the task
- files: src/guard/protect.rs, src/cmd/guard.rs, tests/guard_protect_tests.rs, tests/guard_cmd_tests.rs
- read: src/state.rs, src/gates.rs, src/guard/shell.rs
- steps:
  1. In OFF and DONE the rule does not apply, neither to subagents nor to orca commands.
  2. Give ProtectContext the cycle state. While a cycle runs, only a task of that cycle counts: listed in open_at_start, scope_only or a dispatch record, or numbered above start_max_task_id; not excluded, not deferred and not landed yet. Compare the numbers, so T-1 and T-001 are the same task. Look at every ID in the text, not only at the first one.
  3. For a subagent the text must also be a work order for that ID: a todo claim, todo brief, todo done, phase land or phase leave command with the ID; or the path of its brief; or an instruction such as implement, fix, build, write, do, finish, complete, solve or work on, followed by the ID with at most three words between them. Naming a task, as in see T-123, review T-123 or the finding of T-123, is allowed.
  4. The three orca launch commands start a worker anyway, so for them a task of the running cycle anywhere in the command is enough, as today.
  5. The DONE and CODE gates stay the safety net: they still refuse a task that was finished without a dispatch record. Say so in the comment of the rule.
  6. Correct the existing tests that expect a refusal in every phase. New tests: the text of GitHub #39 in DONE and in CODE; a task closed before the cycle; see T-123 and review T-123 for an open task; implement T-123 and todo claim T-123 are refused; a landed task is allowed; T-1 against T-001.
- accept: With no cycle running nothing is refused; in a cycle only an instruction to work on an unfinished task of that cycle is refused.
- verify: cargo test --test guard_protect_tests --test guard_cmd_tests
- verified: 2026-12-26
- commit: 38d4e22dbd857b3f59eb20a068881e416052de08
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-308-claude): done — Direct worker starts are refused only while a cycle runs and only for a work order of a task of that cycle

### T-309 · A refusal of the guard shows only the part that matched and says that nothing ran
- status: done
- owner: phase-T-309-antigravity
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-302
- why: GitHub #36. A refusal repeats the whole command, which can be 40 lines with a commit message in it, and does not say that the commands before the blocked one did not run either.
- summary: When a command is refused, the message is short and clear about what happened.
- final: Small and clear; the steps are written down
- depends: T-308
- files: src/guard/rules.rs, src/cmd/guard.rs, tests/guard_rules_tests.rs, tests/guard_cmd_tests.rs
- read: src/guard/shell.rs, src/guard/whole_suite.rs, src/guard/protect.rs
- steps:
  1. first_match returns the command start that matched together with the pattern. todo_check_run, test_changed_run and the whole-suite rule already know their start.
  2. Every reason in src/guard/rules.rs shows that start instead of the whole command: on one line, cut to 200 characters with ... at the end. Cut at a character, not inside one. When the command could not be split, show the text around the match in the same length.
  3. For a refused shell command, denial_text adds the sentence: Nothing in this command was run. Not for file edits and subagents.
  4. When an earlier start of the same command is phase advance, the hint begins with: run phase advance in its own command first. The command is judged by the phase before it.
  5. Tests: a command with a 40-line here-document stays under 700 characters and names the pattern; the sentence is there for a shell command and missing for an edit; git commit && phase advance && cargo test gives the hint; text with characters of several bytes is cut without an error.
- accept: A refusal names the matching part and the pattern, is never longer because of the rest of the command, and says that nothing ran.
- verify: cargo test --test guard_rules_tests --test guard_cmd_tests
- verified: 2026-12-26
- commit: 72fec7a5a07312ff9fba9fcb5e46a0e5303e2654
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-309-antigravity): done — Guard refusals show only the matched command start (1 line, 200 chars), add Nothing in this command was run. for shell commands, and prepend the phase advance hint when chained after phase advance

### T-310 · phase status counts stale files, and is short when no cycle runs
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-302
- why: GitHub #37. phase status prints the files changed since each of the three stamps, so one list appears three times. It was 13.6 of 16.2 KB in one repository, and the session start hook then cuts off the warnings and the next steps.
- summary: The status overview stays short, so that its important lines at the end are not lost.
- final: Small and clear; the steps are written down
- files: src/cmd/status.rs, src/cli.rs, tests/lifecycle_tests.rs, tests/cli_parse_tests.rs, tests/run_tests.rs, tests/cache_size_tests.rs
- read: src/cmd/hooks.rs, src/next.rs
- steps:
  1. The human report prints a count: test: pass at 4d0c5be1 (stale: 84 files changed since). One file is named instead of counted.
  2. New option phase status --full. It lists the stale files; stamps with the same list share one list that names them all.
  3. In DONE and OFF the default report is short: phase, outcome, scope, time, one line for the stamps, deferred and adopted tasks that still need something, pending checks, configuration problems, warnings, the build cache when it is over its limit, integrity and the next steps. Leave out the runs, the finished tasks (only their count) and the worker models. The last line before the next steps names phase status --full. With --full everything is printed as today.
  4. While a cycle runs, only the count of the stale files changes.
  5. The JSON does not change: it always has all lists.
  6. Tests: 84 changed files give a report under 2,000 characters in DONE; --full has the list once; a warning and the next steps are in the short report; the JSON still has stale_paths for every stamp.
- accept: In DONE and OFF phase status stays under about 2 KB however many files changed, and every list is still available with --full and --json.
- verify: cargo test --test lifecycle_tests --test cli_parse_tests --test run_tests
- attempts: 1
- verified: 2026-12-26
- commit: bcab25185eff8496afb5b483a637da4e47dcf070
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-310-antigravity): files added: tests/cache_size_tests.rs — the short report leaves out the build cache line
- note (2026-12-26, phase-T-310-antigravity): done — Added stale-file counts, phase status --full with deduplicated stale lists, short DONE/OFF status reports, and tests.
- note (2026-12-26, phase): stuck — verify failed after done: status_counts_stale_files_and_names_a_single_stale_file | test result: FAILED. 76 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 8.13s | error: test failed, to rerun pass `--test lifecycle_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-311 · phase help <command> prints the help of that command, and phase help lists all commands
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-302
- why: GitHub #38. phase help lists status but phase help status is refused. The list is also written by hand and misses land, leave, finish, adopt, history, queue, baseline and test-changed.
- summary: The built-in help works for every command.
- final: Small and clear; the steps are written down
- files: src/cmd/help.rs, src/cli.rs, tests/next_help_tests.rs, tests/cli_parse_tests.rs
- read: src/owner.rs, src/output.rs
- steps:
  1. phase help takes one or more words. orchestrator and worker stay the playbooks and win over a command name.
  2. Any other words are looked up in the clap definition, also below a command (phase help run test). Print the same text as phase <command> --help. With --json the data has topic and content, as for a playbook.
  3. An unknown word is still refused with exit code 2. The hint names phase help and, when a command name is similar, that command.
  4. Build the list of commands of phase help from the clap definition instead of the COMMANDS table, so that it cannot miss one. Hidden commands stay hidden. Mark the owner-only commands as today.
  5. Tests: phase help status equals phase status --help; phase help run test; every visible command of the clap definition is in the list; an unknown topic is refused.
- accept: phase help <command> gives the same text as phase <command> --help for every command that phase help lists, and the list is complete.
- verify: cargo test --test next_help_tests --test cli_parse_tests
- attempts: 1
- verified: 2026-12-26
- commit: 9ee6737ad001251b5b880a0b3e3e62447f370119
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-311-claude): claimed beside T-310 (shared files)
- note (2026-12-26, phase-T-311-claude): done — phase help takes words and prints a command's --help text; the command list comes from clap; clippy clean, tests deferred to TEST
- note (2026-12-26, phase): stuck — verify failed after done: help_of_a_command_equals_its_help_flag | test result: FAILED. 8 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s | error: test failed, to rerun pass `--test next_help_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-312 · Docs, playbook and skill for M44; version 1.6.0
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-302
- why: Agents in the other projects must know the new commands and the shorter output
- summary: The guides describe the changes, and the version is raised.
- final: Small and clear; the steps are written down
- depends: T-307,T-309,T-311,T-321
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/, .claude/skills/phase/, .agents/skills/phase/, tests/next_help_tests.rs, tests/skill_tests.rs
- read: src/cli.rs, src/cmd/land.rs, src/cmd/status.rs, src/guard/protect.rs
- steps:
  1. README: the land check (when the built-in Rust check is skipped, the shared folder and the turns), phase land --already-landed, the wait for a clean main checkout, when the guard refuses a worker start, phase status --full, phase help <command>.
  2. Orchestrator playbook and skill: after a landing by hand use phase land <id> --already-landed <commit>; commit the main checkout when phase status says a land waits for it.
  3. Changelog and version 1.6.0, with the issue numbers. Take option names and messages from the source, and show real output or none.
- accept: Every new option is described in the README and the playbook, and the version is 1.6.0.
- verify: cargo test --test next_help_tests --test skill_tests
- attempts: 1
- verified: 2026-12-26
- commit: 85ae16e6a2e4efdb3f8beeb63cd3ac64063a2f2c
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-312-claude): done — Documented the M44 land check, --already-landed, main-checkout wait, guard launch rule, status --full and help <command>; skill files regenerated; changelog and version 1.6.0. fmt and clippy clean, tests deferred to TEST.
- note (2026-12-26, phase): stuck — verify failed after done: help_of_a_command_equals_its_help_flag | test result: FAILED. 8 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.02s | error: test failed, to rerun pass `--test next_help_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-313 · [M45] GitHub #34, #35 and #40: runs after DONE are recorded, tests that fail only under load are told apart, and short measurements are possible
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: After DONE, phase run test, build and live-check record a plain run that opens no gate. A project can switch on that failed test steps run once more, alone, and phase shows which ones passed only then (DEC-075). phase run probe runs one short measurement in CODE or TEST with a time limit and never gives a stamp (DEC-076). Released as v1.7.0.
- why: Three wishes from the projects that use phase 1.5.0. Each one is work that agents now do by hand, outside the queue and without a record.
- summary: Three new abilities: checks after a finished cycle are remembered, tests that only fail on a busy computer are recognised, and an agent can take a quick measurement before it writes code.
- commit: c48349e
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, claude-opus-5.5): done — Checks after a finished cycle are remembered, tests that fail only on a busy computer are told apart, and agents can take a short measurement before they write code. 1902 tests and 45 live checks passed.

### T-314 · phase run test, build and live-check work in DONE and OFF as plain runs
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-313
- why: GitHub #40. After small fixes outside a cycle the checks are run by hand: outside the queue, and phase keeps saying live-check: fail.
- summary: Checks that are repeated after a finished cycle wait their turn and are remembered.
- final: One new module, but it must not touch the finished cycle
- depends: T-312
- files: src/cmd/run.rs, src/cmd/plain_run.rs, src/cmd/mod.rs, src/state.rs, tests/run_tests.rs, tests/state_tests.rs, tests/plain_run_tests.rs, tests/queue_run_tests.rs
- read: src/queue.rs, src/integrity.rs, src/cmd/lifecycle.rs, src/history.rs
- steps:
  1. In DONE and OFF, phase run test, build and live-check go to a new module src/cmd/plain_run.rs. In the four phases of a cycle nothing changes, also not their refusals.
  2. A plain run uses the commands of the accepted configuration. When phase.toml differs from it, print a warning that names phase start. Without an accepted configuration it refuses as today.
  3. It takes its turn in the machine-wide queue like any other run, with --no-wait and --alone. A live check takes the Live lane only while its command runs and claims no screen, because no project is in LIVE_TEST.
  4. test runs the test stages and test_cmd with the variables of a normal run, but no task checks. build and live-check need no earlier stamp.
  5. The result goes to a new optional state field after_cycle with the last run of each target (RunRecord), and to the journal as plain_run with target, commit, outcome, times, CPU, memory and neighbour. Stamps, runs, outcome and phase of the finished cycle do not change. phase start clears the field. An older state file without it still reads.
  6. A failed plain run exits with 1, keeps its output tail in the journal and changes no phase; a failed build does not go back to CODE. last_run_needs also reads plain runs.
  7. Tests: each target in DONE and in OFF; the stamps and the outcome stay as they were; phase start clears the field; the task checks do not run; phase run test in CODE is still refused; the integrity check passes afterwards.
- accept: In DONE and OFF the three commands run through the queue and are recorded with commit, time and duration, while the finished cycle stays exactly as it was.
- verify: cargo test --test plain_run_tests --test run_tests --test state_tests --test queue_run_tests
- attempts: 1
- verified: 2026-12-26
- commit: 2c1e614d193e54c67f31cd2c1a813fa8e75f65c1
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-314-claude): done — Plain runs in DONE and OFF: new src/cmd/plain_run.rs, state field after_cycle, journal action plain_run; tests written, not run yet (CODE)
- note (2026-12-26, phase): stuck — verify failed after done: a_plain_test_gets_the_variables_of_a_normal_run | test result: FAILED. 10 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.80s | error: test failed, to rerun pass `--test plain_run_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-315 · phase status, phase history and phase start show the runs made after a cycle
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-313
- why: GitHub #40. The next agent must see that everything passed after the fixes, so that it does not repeat 20 minutes of checks.
- summary: The overview says when the checks passed again after a cycle had ended with a problem.
- final: Small and clear; the steps are written down
- depends: T-314
- files: src/cmd/status.rs, src/history.rs, src/cmd/history.rs, src/cmd/lifecycle.rs, tests/history_tests.rs, tests/history_cmd_tests.rs, tests/lifecycle_tests.rs, tests/plain_run_tests.rs
- read: src/state.rs, src/cmd/plain_run.rs
- steps:
  1. phase status in DONE and OFF prints one line right after the outcome: Since the cycle: test pass, build pass, live-check pass at 3a8ad50. Different commits are named one by one. A result whose files changed since says stale. The line is also in the short report; the JSON has after_cycle.
  2. History: a plain_run entry belongs to the cycle that closed last, as later_runs. The text shows them in one line under the cycle and in full in the detail view. They do not count in the times and totals of the cycle. Entries before the first cycle are skipped without an error.
  3. phase start on a commit whose plain test run passed prints that as information. It gives no stamp.
  4. Tests: a cycle that ended with bugs_filed and three passing plain runs shows both; a changed file makes the line stale; the totals do not change; phase start names the run.
- accept: After fixes outside a cycle, phase status and phase history show that the checks passed, and at which commit.
- verify: cargo test --test history_tests --test history_cmd_tests --test lifecycle_tests --test plain_run_tests
- attempts: 1
- verified: 2026-12-26
- commit: 4da86f6943695672779c6668e6dbf8dfb8b3de89
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-315-claude): done — phase status shows 'Since the cycle' line and after_cycle in JSON, history has later_runs, phase start names a passed plain test run; tests written, not run yet (CODE)
- note (2026-12-26, phase): stuck — verify failed after done: a_plain_test_gets_the_variables_of_a_normal_run | test result: FAILED. 10 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.12s | error: test failed, to rerun pass `--test plain_run_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-316 · Failed test steps can run once more, alone, in the same phase run test
- status: done
- owner: phase-T-316-claude
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-313
- why: GitHub #35, decided in DEC-075. Six tests failed only because the PC was busy. Finding that out took a look by hand, a rerun by hand and a second full run.
- summary: A project can choose that failed tests get one second try on a quiet computer, so that real errors and overload are told apart.
- final: Giving the seat back and joining again must not block two projects; it cannot be split safely
- depends: T-314
- files: src/cmd/run.rs, src/cmd/retry_alone.rs, src/cmd/mod.rs, src/config.rs, src/accepted.rs, src/cmd/init.rs, src/state.rs, tests/run_tests.rs, tests/retry_alone_tests.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs, tests/queue_run_tests.rs
- read: src/queue.rs, src/runner.rs, src/steps.rs, src/cmd/baseline.rs
- steps:
  1. New key retry_failed_alone in phase.toml, false by default. Switching it on loosens the rules, so the owner accepts it; switching it off is stricter.
  2. It applies when test_cmd failed, the run reported steps, at least one step failed and no accepted baseline excuses the failure. A failed test stage and a run without steps are never repeated. Failed task checks keep their own rules.
  3. Give the compute seat back and join the line again with alone = true. Never wait for the neighbour while holding a seat: two runs that both want to be alone would block each other. The queue token of the environment has to follow the new seat, and the whole-run Job Object must not be attached twice.
  4. Run test_cmd a second time with PHASE_RERUN_STEPS set to the failed steps and the new variable PHASE_RETRY_ALONE=1. Use the same changed-file variables.
  5. A step that is reported as ok in the second run passed only alone. A step that fails again, is skipped or is not reported counts as failed. When HEAD or a tracked file changed between the two runs, the retry does not count.
  6. When every failed step passed alone, the run passes and gives a stamp. The report lists the steps under Passed only when alone, warns that they are sensitive to load and puts one todo add for each into next. Otherwise the run fails and shows two lists: failed twice, and passed only when alone.
  7. The journal and the run record get passed_only_alone and the time of the second run; the record of the first run stays complete. At most one retry for each phase run test.
  8. Tests with a script that fails only on its first call: pass, fail twice, a mix, a step that is missing in the second run, a file changed in between, the key switched off, two repositories that both retry at the same time and both finish.
- accept: With the key on, one phase run test says which failed steps are real and which passed alone; with the key off nothing changes; two projects that retry at the same time never block each other.
- verify: cargo test --test retry_alone_tests --test run_tests --test config_tests --test accepted_tests --test init_tests --test queue_run_tests
- verified: 2026-12-26
- commit: b32ebc0a58398870c957c468f7adcd78aaf49b32
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-316-claude): done — retry_failed_alone: failed test_cmd steps run once more, alone (new src/cmd/retry_alone.rs). Journal and report: passed_only_alone and retry_alone {duration_ms, waited_ms, failed_twice, problem}; state: runs.test_retry next to runs.test. For T-317: started_at and average cores in history must add retry_alone.duration_ms and waited_ms. Plain runs in DONE and OFF do not retry. Tests written, not run yet (CODE)

### T-317 · phase history and phase status show steps that passed only when alone
- status: done
- owner: phase-T-317-antigravity
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-313
- why: GitHub #35. Tests that are sensitive to load must be found and fixed, not forgotten.
- summary: The record lists the tests that only pass on a quiet computer, and how often that happened.
- final: Small and clear; the steps are written down
- depends: T-315, T-316
- files: src/history.rs, src/cmd/history.rs, src/cmd/status.rs, tests/history_tests.rs, tests/history_cmd_tests.rs, tests/lifecycle_tests.rs
- read: src/state.rs, src/cmd/retry_alone.rs
- steps:
  1. Each test run in phase history shows passed_only_alone in the text and the JSON. Older entries have null.
  2. The totals count how often each step passed only alone, the most frequent first, at most ten in the text and all in the JSON.
  3. The Runs block of phase status names the number of such steps of the last test run.
  4. Tests: two cycles with the same step count two; old entries read; the text stops at ten.
- accept: phase history names every step that passed only alone and how often.
- verify: cargo test --test history_tests --test history_cmd_tests --test lifecycle_tests
- verified: 2026-12-26
- commit: 8166c35a73083cfbe7dbe730e817864e08049218
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, claude-opus-5.5): The second run of T-316 is in the run_test journal entry as retry_alone, with its own duration_ms and waited_ms, and in the state as runs.test_retry. src/history.rs must add both times when it computes started_at and the average cores of a run, or both are wrong for a run with a second run. Read src/cmd/retry_alone.rs for the exact names. The time of the first run (seconds) stays as it is; show the time of the second run next to it. Add a test for started_at and average_cores of such a run.
- note (2026-12-26, phase-T-317-antigravity): done — Added passed_only_alone and retry_alone_seconds to history runs and totals (top 10 in text, all in JSON), included retry_alone duration_ms and waited_ms in started_at and average_cores, and showed passed-only-alone count and retry time in phase status Runs block; tests written, not run yet (CODE)

### T-318 · Commands started by phase can have a time limit
- status: done
- owner: phase-T-318-antigravity
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-313
- why: GitHub #34 needs a hard limit, and src/runner.rs has none
- summary: A command can be stopped after a set time, together with everything it started.
- final: Small and clear, inside one file
- files: src/runner.rs, tests/runner_tests.rs, tests/select_dart_run_tests.rs, tests/select_js_run_tests.rs, tests/select_python_run_tests.rs, tests/test_changed_tests.rs
- steps:
  1. RunOptions gets time_limit (optional duration, none by default) and RunOutcome gets timed_out.
  2. When the limit is reached, end the whole process tree through the Job Object that exists already, not only the shell. Return the output so far, the real duration, timed_out = true and a failing exit code.
  3. CPU time and peak memory are read before the job is closed, as for a normal end.
  4. Tests: a command that starts a child and sleeps is stopped after one second and the child is gone; a fast command is not touched; without a limit nothing changes.
- accept: A command with a time limit ends in time with all its children, and the outcome says that it was stopped.
- verify: cargo test --test runner_tests
- verified: 2026-12-26
- commit: 5e43cd04a3b6741196db2d020762cacfeae15f62
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-318-antigravity): done — Added RunOptions::time_limit and RunOutcome::timed_out with process-tree termination and usage accounting

### T-319 · phase run probe runs one short measurement in CODE or TEST
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-313
- why: GitHub #34, decided in DEC-076. A fix needed one measured number first, but a small release program can be built neither in CODE nor in TEST, so the value was chosen before it was measured.
- summary: An agent can build and run a small measuring program for a few minutes before it writes the real code.
- final: The limits, the guard and the record of a probe only make sense together
- depends: T-317, T-318
- files: src/cmd/probe.rs, src/cmd/run.rs, src/cmd/mod.rs, src/cli.rs, src/config.rs, src/accepted.rs, src/presets.rs, src/cmd/init.rs, src/state.rs, src/queue.rs, src/history.rs, src/cmd/history.rs, tests/probe_tests.rs, tests/cli_parse_tests.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/history_tests.rs, tests/guard_rules_tests.rs, tests/queue_tests.rs, tests/state_tests.rs
- read: src/runner.rs, src/guard/shell.rs, src/guard/whole_suite.rs
- steps:
  1. phase run probe --reason "<what is measured>" -- <command>. It works in CODE and TEST, from the main checkout or a task worktree, and runs in the folder it was started in. In other phases it refuses and says why.
  2. Two keys in phase.toml: probe_minutes, 10 by default, 0 switches it off; probes_per_cycle, 5 by default. A higher value loosens the rules and needs the owner; a lower one is stricter.
  3. Refuse a command that starts a test runner (one list for each preset in src/presets.rs, matched at the command starts of src/guard/shell.rs) or that contains test_cmd, build_cmd or live_check_cmd. A command that cannot be split is refused.
  4. It waits in the Compute lane like a test and runs with the time limit of src/runner.rs. The time in the line does not count.
  5. Count the probes of the cycle in the state under the lock before the command starts, so that two workers cannot both take the last one. phase start sets the count to zero.
  6. Journal entry probe with command, reason, agent, task (from the dispatch record of the worktree), outcome, duration, CPU and memory. Never a stamp and never a run record. phase history shows the probes of a cycle in one line, and all of them in the detail view.
  7. The guard lets phase run probe through as it lets every phase command through; a test makes sure of it, also for a build command after the --.
  8. Tests: a build command runs in CODE; cargo test and test_cmd are refused; the limit stops the command; the sixth probe is refused; 0 switches it off; no stamp and no gate changes; it waits its turn.
- accept: In CODE and TEST an agent can run a few short measurements for each cycle; tests, the app build and anything over the time limit are refused or stopped, and every probe is in the record.
- verify: cargo test --test probe_tests --test cli_parse_tests --test config_tests --test accepted_tests --test history_tests --test guard_rules_tests --test queue_tests
- attempts: 1
- verified: 2026-12-26
- commit: f65e059579d531461bbf40a9776135021d7b4a67
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-319-antigravity): files added: tests/state_tests.rs — the new state field must be filled there
- note (2026-12-26, phase-T-319-claude): files already listed: tests/state_tests.rs — the new state field must be filled there
- note (2026-12-26, phase-T-319-claude): done — phase run probe added with limits, refusals, compute lane, journal and history; average_cores leaves out retry_alone.waited_ms; check and clippy pass, tests written but not run yet (CODE)
- note (2026-12-26, phase): stuck — verify failed after done: every_command_answers_json_with_one_consistent_envelope | test result: FAILED. 45 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.89s | error: test failed, to rerun pass `--test cli_parse_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-320 · Docs, playbook and skill for M45; version 1.7.0
- status: done
- owner: phase-T-320-claude
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-313
- why: Agents in the other projects must know when to use the new runs (DEC-075, DEC-076), and the owner must know the new settings
- summary: The guides describe the three new abilities, and the version is raised.
- final: Small and clear; the steps are written down
- depends: T-315, T-319
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, AGENTS.md, src/assets/, .claude/skills/phase/, .agents/skills/phase/, tests/next_help_tests.rs, tests/skill_tests.rs
- read: src/cmd/plain_run.rs, src/cmd/retry_alone.rs, src/cmd/probe.rs, src/config.rs
- steps:
  1. README: plain runs in DONE and OFF, retry_failed_alone with PHASE_RETRY_ALONE and what a test script has to do for it, phase run probe with its two keys and limits.
  2. Orchestrator playbook and skill: after fixes outside a cycle use phase run test, build and live-check instead of the commands themselves; file a task for each step that passed only alone; use a probe only for a number that decides the design.
  3. AGENTS.md: the table of commands and the rules for each phase name the probe and the plain runs.
  4. Changelog and version 1.7.0, with the issue numbers. Take names and messages from the source, and show real output or none.
- accept: Every new command, key and variable is described, and the version is 1.7.0.
- verify: cargo test --test next_help_tests --test skill_tests
- verified: 2026-12-26
- commit: a1940babaff7e8078b87ab45eace79d37b33a2c0
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-320-claude): done — README, changelog, AGENTS.md, playbooks, skill and version 1.7.0 for M45; the probe text already describes the cargo build --example/--bench exception that the orchestrator adds in TEST; added tests not run yet (CODE)

### T-321 · The Rust check also runs for files that shared Rust code, a macro crate or a split build script reads
- status: done
- owner: phase-T-321-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-302
- why: Found by the worker of T-303: with #[path = "../shared/mod.rs"] a change to shared/sub.rs, which mod.rs declares, now skips the check although it can break the compile. A crate with procedural macros and a build script made of several files can read files at compile time in the same way.
- summary: Closes a gap in the new rule, so that a landing never skips a check that is really needed.
- final: The rule needs a few decisions that stay inside the task
- files: src/presets.rs, tests/presets_tests.rs
- read: src/cmd/land.rs, tests/land_tests.rs
- steps:
  1. A literal that resolves to a .rs file outside the packages references that file and everything below its folder, because the modules it declares live there. When the folder is the repository root, only .rs files in the root and the folder named like the file count.
  2. Read such an outside .rs file as one more source, with the same rules and its own folder as the base, and go on until no new file is found. Each file is read once, so a circle ends.
  3. Treat all sources of a package with proc-macro = true in [lib] like a build script: they run while other crates compile, so the wider rule of build scripts applies.
  4. When package.build names a file in a folder of its own, such as build/main.rs, all .rs files of that folder count as build script.
  5. Paths put together with .parent().join() in any other Rust file stay out: they are read when a program or test runs, not by cargo check. Say so in the comment.
  6. Tests: shared/sub.rs behind #[path = "../shared/mod.rs"] runs the check; an include_str! inside that shared file; two shared files that name each other; a macro crate that joins the parts of a path; build/main.rs with a second file; .parent().join() in a normal test file still skips.
- accept: Every file that cargo check can read at compile time through these ways runs the check, and a change to files that no Rust code names still skips it.
- verify: cargo test --test presets_tests
- verified: 2026-12-26
- commit: 86500b6b1584fcecd159e13eb78b11060c9648d9
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-321-claude): done — Shared Rust files outside the packages are read as sources with their folder; macro crates and split build scripts follow the build script rule; tests written, not run in CODE

### T-322 · [M46] GitHub #42 and #43: phase finish keeps the build cache until it is over the limit
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: phase finish still removes merged worktrees every time, but runs the clean command only when the build cache is above max_build_cache_gb (DEC-077). It says why it kept or cleaned the cache, also with --dry-run and --json. clean_cmd and max_build_cache_gb are documented. Released as v1.8.0.
- why: The clean after every cycle makes the next test run compile everything again: 1.5 to 2 minutes per cycle, measured in a Rust and web project.
- summary: The compiled files of a project stay after a finished cycle, so the next tests start faster. They are deleted only when they take too much disk space.
- commit: e2e3f50
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, claude-opus-5.5): done — The compiled files stay after a finished cycle and are deleted only when they take more space than the limit; phase says which of the two happened. 1925 tests and 21 live checks passed.

### T-323 · The build cache is measured in one shared place, also for Rust projects in a subfolder
- status: done
- owner: phase-T-323-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-322
- why: GitHub #43, DEC-077. phase finish has to use the same measurement as phase status. That measurement looks only at target in the top folder, so a project with crates/Cargo.toml or src-tauri/Cargo.toml counts as 0 GB; with the new rule its cache would never be cleaned.
- summary: phase measures how much disk space the compiled files take, also when the Rust code is not in the top folder.
- final: Moving the measurement and the subfolder rule belong together
- files: src/build_cache.rs, src/lib.rs, src/cmd/status.rs, src/config.rs, tests/cache_size_tests.rs, tests/config_tests.rs
- read: src/cmd/finish.rs, src/presets.rs, src/git.rs
- steps:
  1. Move the measurement out of src/cmd/status.rs (build_cache_status, BuildCacheStatus, StoredBuildCache, cache_fingerprint, load_recent_measurement, dir_size_no_follow, format_bytes, format_gb and what only they need) into the new src/build_cache.rs. Keep pub use in status.rs for names other code or tests import. The JSON of phase status does not change.
  2. In src/config.rs add build_cache_dirs_in(root), which returns paths relative to root: the preset folders of build_cache_dirs(), and for the rust preset also <folder>/target for every Cargo folder that cargo_folders_below(root) finds, whether or not there is a Cargo.toml at root. No duplicates, and no folder that lies inside another one of the list, so nothing is counted twice.
  3. Measure each checkout (main and linked worktrees) with its own build_cache_dirs_in(checkout). The fingerprint of the stored measurement covers these paths too.
  4. Give the module a function that phase finish can use: it always walks (never a stored value), and it takes a list of paths to leave out (worktrees and folders that --dry-run would remove). A result with left-out paths is never stored; a normal one is stored as today.
  5. Tests: target of crates/Cargo.toml and of src-tauri/Cargo.toml is counted in the main checkout and in a linked worktree; root target is counted once when both exist; left-out paths are not counted and not stored; links are still not followed; python and node have no folder.
- accept: phase status shows the real size for a Rust project in a subfolder, its JSON keeps its shape, and phase finish can call one function that measures fresh and leaves out given paths.
- verify: cargo test --test cache_size_tests --test config_tests --test next_wiring_tests
- verified: 2026-12-26
- commit: 62e041270f8259f7050c3077fc7e72bf423f836b
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-323-claude): done — New src/build_cache.rs; phase finish can call measure_build_cache(repo, config, left_out). Clippy passes; tests are written but not run yet (CODE).

### T-324 · phase finish runs the clean command only when the build cache is above max_build_cache_gb
- status: done
- owner: phase-T-324-antigravity
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-322
- why: GitHub #43, DEC-077. The clean after every cycle costs 1.5 to 2 minutes of compiling in the next TEST, while the worker folders it was made for are already removed.
- summary: After a finished cycle the compiled files stay on the disk unless they are larger than the limit, and phase says which of the two happened.
- final: The rule, its report and the preview only make sense together
- depends: T-323
- files: src/cmd/finish.rs, src/cli.rs, tests/finish_tests.rs, tests/cli_parse_tests.rs
- read: src/build_cache.rs, src/cmd/run.rs, src/cmd/status.rs, src/config.rs
- steps:
  1. Order in src/cmd/finish.rs: remove the worktrees, remove target/phase-land-check, then measure the build cache fresh with src/build_cache.rs, then decide.
  2. Rule: above max_build_cache_gb run the clean command; at or below it keep the cache; max_build_cache_gb = 0 (no limit set) clean every time as before; a config without any build-cache folder (python, node, no preset) and with a clean_cmd clean every time as before. Without a clean command nothing changes.
  3. CleanData gets: reason (over_limit, under_limit, no_limit, no_cache_folder), cache_bytes, limit_gb, and cache_bytes_after when the command ran. The fields that exist stay. Fields that do not apply are left out of the JSON.
  4. Human line when kept: Build cache kept: 12.4 GB (limit 20 GB). When cleaned: the size before, the size after and the limit, together with the command and its result. When it still is above the limit after the clean, say so and name what is left to do (for the rust preset the release build stays).
  5. Measure again after the clean and store that value, so that phase status does not warn with the old size.
  6. --dry-run leaves out the worktrees and the phase-land-check folder that it would remove, and says whether it would clean and why. It changes and stores nothing.
  7. phase run clean stays as it is: it always cleans.
  8. Help in src/cli.rs: phase finish names max_build_cache_gb, clean_cmd and the rule; phase run clean names clean_cmd, the preset defaults and that it cleans whatever the size is.
  9. Update the module comment and the DEC-024 references that DEC-077 replaces in these files.
  10. Tests in tests/finish_tests.rs: below the limit (kept, command not run), above the limit (cleaned, size after reported), limit 0, a preset without a cache folder, a Rust workspace in a subfolder above the limit, a merged worktree whose target alone is above the limit (removed, then kept), --dry-run for the same case says kept, --dry-run above the limit says it would clean, an old stored size is not used. The existing clean tests stay valid.
- accept: phase finish keeps a cache below the limit and cleans one above it, says which and why in text and JSON, and --dry-run predicts the same result.
- verify: cargo test --test finish_tests --test cli_parse_tests --test cache_size_tests
- verified: 2026-12-26
- commit: 4c5920dc59f1478bec9bacf3dc0d76c0537f749b
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-324-antigravity): done — Updated phase finish to clean only when the freshly measured build cache exceeds max_build_cache_gb (DEC-077), added CleanReason and cache size fields to CleanData, updated CLI help, and added integration/help tests. cargo fmt, check, clippy, and land check pass; tests deferred to TEST.

### T-325 · README, playbook, skill and phase init describe clean_cmd and the new clean rule; version 1.8.0
- status: done
- owner: phase-T-325-claude
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-322
- why: GitHub #42: clean_cmd works but the table of phase.toml does not list it. GitHub #43 changes when phase finish cleans.
- summary: The guides explain when compiled files are deleted, how to change the limit and the command, and what needs the owner.
- final: Small text changes that must say the same thing
- depends: T-324
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md, .claude/skills/phase/SKILL.md, .agents/skills/phase/SKILL.md, src/cmd/init.rs, tests/init_tests.rs
- read: src/cmd/finish.rs, src/cli.rs, src/config.rs, src/presets.rs, src/accepted.rs, src/build_cache.rs
- steps:
  1. README, table of phase.toml: add clean_cmd (default per preset: rust cargo clean --profile dev, which keeps the release build and also finds Cargo folders one or two levels down; flutter flutter clean; python and node none) and max_build_cache_gb (20; 0 turns the warning off and phase finish then cleans every time). Say what needs phase config accept: every change of clean_cmd, and raising max_build_cache_gb or setting it to 0; lowering it is accepted by phase start.
  2. README, Cleaning up after DONE: the new rule, what --dry-run says, the new JSON fields, and DEC-077 in place of DEC-024. Say that a target folder moved with CARGO_TARGET_DIR or a cargo config is not measured, so there phase run clean is the way. Check the command table for finish and run clean.
  3. src/assets/orchestrator.md and both SKILL.md copies: phase finish runs the clean command only above the limit; the copies stay identical to what phase init writes.
  4. src/cmd/init.rs: the template gets a comment and a commented line for max_build_cache_gb; the clean_cmd line names DEC-077.
  5. Version 1.8.0 in Cargo.toml and Cargo.lock, and a CHANGELOG entry in the style of 1.7.0 with #42 and #43.
- accept: A reader finds clean_cmd and max_build_cache_gb with their defaults and the owner rule in the README, and every guide describes the rule that phase finish follows.
- verify: cargo test --test init_tests --test next_help_tests --test skill_tests
- verified: 2026-12-26
- commit: fd5554f936148d9c7a87c74e8f24440f9f36c48f
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-325-claude): done — Documented clean_cmd, max_build_cache_gb and the DEC-077 clean rule in README, playbook, skill and init template; version 1.8.0 with CHANGELOG. Tests deferred to TEST.

### T-326 · [M47] GitHub #44 and #45: Flutter test files share one traced call, and cargo options for phase test-changed
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: The selected Flutter test files of a package run in one flutter test call with a trace, a result and a pass record per file (DEC-078). [test_select] rust_args passes cargo options such as --all-features to every cargo call of phase test-changed. --explain names the import path to a Dart file. Released as v1.9.0.
- why: phase test-changed is slower than a whole Flutter run today, and projects with a cargo feature cannot use it. Both must work before it is enforced (GitHub #46).
- summary: Choosing only the needed tests becomes fast for Flutter apps and possible for Rust projects that need special build options.
- commit: 4b3b8c0
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, claude-opus-5.5): done — Flutter test files that were picked run in one call and still get their own results: 40 files took 11 seconds. Rust projects can name the build options their tests need. 1976 tests and the live checks with a real Flutter app and a copy of todo passed.

### T-327 · [test_select] rust_args reaches every cargo call of phase test-changed
- status: done
- owner: phase-T-327-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-326
- why: GitHub #45. The tests of the todo repository need --all-features, which phase test-changed cannot pass, so it runs the whole suite.
- summary: A Rust project can name the build options its tests need, and phase uses them everywhere when it picks and runs tests.
- final: One option that has to reach every cargo call
- files: src/config.rs, src/accepted.rs, src/cmd/init.rs, src/select/mod.rs, src/select/rust.rs, src/select/rust_run.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs, tests/select_rust_tests.rs, tests/select_rust_run_tests.rs, tests/test_changed_tests.rs, src/cmd/test_changed.rs
- read: src/select/store.rs, src/select/engine.rs, src/cmd/test_changed.rs, src/presets.rs
- steps:
  1. New key [test_select] rust_args: a list of strings, empty by default, one argument per entry. RustGraph and RustRunner get it from the registry in src/select/mod.rs; RustBuild gets it too (src/cmd/test_changed.rs calls RustBuild::build, so give it the arguments through the runner or a parameter without a wider change there; add the file with todo set --add-files if needed).
  2. Refuse at config load, with the reason, what would change which tests run or where the output goes: an empty entry, --, -p, --package, --workspace, --all, --exclude, --lib, --bin(s), --test(s), --example(s), --bench(es), --all-targets, --doc, --no-run, --message-format, --manifest-path, --target-dir, and any entry that does not start with - unless it is the value of the option before it (--features a,b).
  3. Pass them to every cargo test call: the build with --no-run (traced and untraced), the single unit run, the doc tests and the list of the lib tests. Pass to cargo metadata only what it accepts: --features / -F with the value, --all-features, --no-default-features, --locked, --offline, --frozen, also in the = form.
  4. The toolchain line of a Rust project names the options when there are any, so that a changed rust_args makes every old pass record of the project invalid. Without options the line stays byte for byte as it is today, so existing records stay valid.
  5. When several builds of one test exist in target/, use the dep-info of the executable that this build reported (see the note in rust_run.rs); check the same for the local crates.
  6. Classify a change of rust_args as Neutral like python_runner, except that dropping --all-features, or a feature from --features, or adding --no-default-features is Loosening, because fewer tests exist then.
  7. phase init: a commented line in the [test_select] part of the template.
  8. Tests: a small crate with #[cfg(feature = "x")] tests in the lib and in tests/, and one source file that only the feature code uses. With --all-features the tests are found, run and recorded; a change of that source file selects them; without the option nothing changes; a changed rust_args selects every unit; each refused argument.
- accept: With rust_args = ["--all-features"] tests behind a feature are found, run and recorded, a change in feature-only code selects them, and without the option phase behaves as before.
- verify: cargo test --test select_rust_tests --test select_rust_run_tests --test config_tests --test accepted_tests --test init_tests
- verified: 2026-12-26
- commit: 194ffbb25fbe934c9f5bd04ae46ea2804e539c81
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-327-claude): files added: src/cmd/test_changed.rs — RustBuild::build gets the rust_args as a parameter
- note (2026-12-26, phase-T-327-claude): done — rust_args reaches every cargo test call and cargo metadata; refused options fail at config load; toolchain line names the options; stale program dep-info no longer used. Tests written, not run (CODE).

### T-328 · The tracer splits a shared flutter test call into one trace per test file
- status: done
- owner: phase-T-328-claude
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-326
- why: GitHub #44, DEC-078. One call for many files is only useful when phase still knows what each file read.
- summary: phase can tell which running test program belongs to which test file, so many files can run together and still be told apart.
- final: Hook, log format and reader must be changed together
- files: tracer/windows/hook.cpp, src/select/trace_windows.rs, src/select/trace.rs, tests/select_trace_windows_tests.rs, tests/select_trace_tests.rs
- read: tracer/windows/launch.cpp, build.rs, src/cmd/test_changed.rs, src/select/dart_run.rs
- steps:
  1. Measured on 2026-12-26 with Flutter 3.50.4: flutter test starts one flutter_tester.exe per test file as a child of one dartvm.exe. Its last argument is %TEMP%\flutter_tools.X\flutter_test_listener.Y\listener.dart.dill. The listener.dart beside it exists while the process runs and holds one line: import 'file:///C:/path/a_test.dart' as test; (percent-encoded URI). The folder is deleted when the file is finished, so the hook has to read it.
  2. hook.cpp: when the DLL starts in a process whose executable is flutter_tester.exe, take the last command line argument, drop .dill, read that file (at most 64 KB, UTF-8) and write one line T <pid> <uri> after the P line. Any problem (no such argument, no file, no such import, more than one) writes no T line and never disturbs the process. The read itself must not appear in the log.
  3. trace_windows.rs: ParsedTrace keeps the log of each process beside the merged one, plus the T lines. The merged log stays as it is today for every existing caller.
  4. Tracer trait: a new method that runs a command and returns the outcome and a split trace: the log of each test file (its tester process and all processes below it, by the parent ids of the P lines) and the shared log (all other processes). The default for other tracers puts everything in the shared log and says why it could not split. Untraceable reasons of a process stay with the part it belongs to; a process that cannot be placed goes to the shared log. A tester process without a T line, two testers for one file, or a reused process id makes the split unusable, with the reason.
  5. Tests with recorded log folders (no Flutter needed): three testers with children, a missing T line, a killed tester, a path with a space and an umlaut in the URI, a reused id. One test runs the real hook in a small program copied to flutter_tester.exe with a listener.dart beside its argument; look at how the existing tests start the tracer. One ignored test for a real flutter test call.
- accept: For a traced flutter test call with several files phase gets one log for each test file and one shared log, and every case that cannot be split says why; the merged trace of all other runs is unchanged.
- verify: cargo test --test select_trace_windows_tests --test select_trace_tests
- verified: 2026-12-26
- commit: bebc8c96da1cbb3189d3b1a244f5dadb15fd4394
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-328-claude): done — The hook writes T <pid> <uri> per flutter_tester; Tracer::run_split returns SplitTrace (files by absolute path, shared, unusable reason). Lint is green; the tests, including two with the real hook, have not run yet (CODE). The ignored real flutter test must be run by hand in TEST.

### T-329 · phase test-changed runs the selected Flutter files of a package in one traced call
- status: done
- owner: phase
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-326
- why: GitHub #44, DEC-078: six small files take 77 s one by one and 18 s in one call.
- summary: Flutter tests that were picked run together in one go, and each file still gets its own result and its own record.
- final: Scheduling, attribution and the retry rules depend on each other
- depends: T-327,T-328
- files: src/select/mod.rs, src/select/dart_run.rs, src/cmd/test_changed.rs, src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/select_dart_run_tests.rs, tests/test_changed_tests.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs, src/select/store.rs
- read: src/select/trace.rs, src/select/trace_windows.rs, src/select/dart.rs, src/select/engine.rs, src/select/store.rs
- steps:
  1. Key [test_select] dart_batch = true by default (Neutral change). false gives the behaviour of 1.8.0.
  2. StackRunner: an optional command for several units of one project (default: none). DartRunner gives it only for packages that use Flutter; dart test packages keep one run per file. The results come from the JSON stream per file (fold_outcome); for a shared call the seconds of a file are from its first test start to its last test end, not the sum.
  3. Split a long list into several calls that stay below the 8191 characters of cmd.exe with a margin for the wrapper. Files with different run arguments do not share a call. A single file, and every unit marked serial, runs alone as today.
  4. In the pool a shared call counts as one Dart job of its project, so two calls of one package never run at the same time.
  5. What a file observed: the log of its own tester processes, plus the shared log. From the shared log drop, for one file, a .dart file of the repository that is in the import graph (Deps::Files) of another file of the call and not in its own; keep a .dart file that is in nobody's graph. A unit with Deps::Global keeps everything. When the trace could not be split, every file gets everything the call observed (nothing dropped), and clash detection is skipped for that call.
  6. Each file that passed gets its own traced pass record and PHASE-STEP line. A failed file goes through the present ladder: alone with the tracer, then alone without; one that passes alone is marked serial. A file that does not compile must not change the result of the others. A run without a done event records no pass; its files then run one by one.
  7. Clash detection compares the per-file traces inside a call and with the other jobs of the batch, without the shared part, which every file has.
  8. --audit and --all use the same way. The untraced run (tracer off) already uses one call; split it for the length limit too.
  9. Tests with a fake runner and tracer: one call for six files, one record per file; a fixture read by one file selects only that file next time; a failing file and a file with a compile error do not touch the others; an unusable split falls back; a serial file runs alone; long lists are split; dart_batch = false; dart packages are unchanged.
- accept: Six selected Flutter files run in one flutter test call, each with its own PHASE-STEP line and pass record; a fixture that one file reads selects only that file next time; a broken file does not change the result of the others.
- verify: cargo test --test select_dart_run_tests --test test_changed_tests --test config_tests --test accepted_tests
- attempts: 1
- verified: 2026-12-26
- commit: 94d0771563c3cae371f6b67a09bceb184f50f5e4
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-329-claude): files added: src/select/store.rs — phase 1.8.0 marked every two Flutter files of one batch serial, because each flutter test call writes build/test_cache; a serial file never joins a shared call, so these old marks must be dropped once (one renamed key in passes.json)
- note (2026-12-26, phase-T-329-claude): done — Selected Flutter files of a package share one traced flutter test call, each with its own result, PHASE-STEP line and pass record; dart_batch = false keeps one call per file. Lint is green; no test has run yet (CODE), and nothing ran against a real flutter test. Also run the unit test in src/cmd/test_changed.rs (cargo test --lib), which the verify line does not cover. For the planner: (1) store.rs was added to the files: 1.8.0 marked any two Flutter files of a batch serial, because every flutter test call writes build/test_cache, and a serial file never joins a call; clash detection now takes only the test process of a Flutter file, and the old serial marks of all stacks are dropped once (key serial_units). (2) A file that passed without a tester process (a library-level @Skip) does not count as unmatched; the call falls back only when the tracer cannot split it or a tester ran a file that is not in the call. (3) When a call fails as a whole, files that then pass alone are not marked serial. (4) Integration tests never join a call: flutter test refuses to mix them. (5) Known limit: with a warm build cache the Dart compiler probably reads the sources of tests outside the call too (invalidateIfInitializingFromDill is in its snapshot); as the brief asks, a source no file of the call imports stays with every file, so later runs may select more files than needed, never fewer.
- note (2026-12-26, phase): stuck — verify failed after done: an_untraced_flutter_run_splits_a_long_list_too | test result: FAILED. 54 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 15.25s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-330 · phase test-changed names the import path that makes a Dart test depend on a file
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-326
- why: GitHub #44: one settings file selected all 161 test files through flutter_test_config.dart, and the output only said a dependency of the unit.
- summary: When one changed file starts surprisingly many tests, phase shows the chain of imports that causes it.
- final: Graph and output of one small feature
- depends: T-329
- files: src/select/mod.rs, src/select/dart.rs, src/cmd/test_changed.rs, tests/select_dart_tests.rs, tests/test_changed_tests.rs
- read: src/select/engine.rs, src/select/rust.rs
- steps:
  1. StackGraph: an optional method that gives the shortest import path from a unit to one of its files (default: none). DartGraph implements it with the walk of collect_unit_deps, flutter_test_config.dart included.
  2. --explain <path> shows it for a unit whose import graph holds the path, for example: via test/flutter_test_config.dart -> lib/library_access.dart -> lib/settings.dart. Also as a list in the JSON. Compute it only for the units of --explain.
  3. --dry-run: when a changed file selects every unit of a Dart project and reaches at least one of them only through flutter_test_config.dart, print one hint line that names the config file and the import to look at; the same in the JSON.
  4. Tests: a direct import, a path over three files, a path over flutter_test_config.dart, the hint, no hint for an ordinary shared file, other stacks unchanged.
- accept: --explain names the chain of imports for Dart files, and --dry-run points to flutter_test_config.dart when it makes one file select all tests.
- verify: cargo test --test select_dart_tests --test test_changed_tests
- attempts: 1
- verified: 2026-12-26
- commit: 550ad64de836befac87fa69144f5a7831c76b763
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-330-antigravity): done — Added StackGraph::import_path (default None) with DartGraph BFS walk including flutter_test_config.dart, on-demand import path output (via ... and JSON import_path) in --explain, and the --dry-run hint (human and JSON hints) when a changed file selects every unit of a Dart project only through flutter_test_config.dart. Static checks (fmt, check, clippy --all-targets -D warnings, land check) are green; tests in select_dart_tests.rs and test_changed_tests.rs await TEST.
- note (2026-12-26, phase): stuck — verify failed after done: an_untraced_flutter_run_splits_a_long_list_too | test result: FAILED. 54 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 14.76s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-331 · Docs for shared Flutter calls and rust_args; version 1.9.0
- status: done
- owner: phase-T-331-antigravity
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-326
- why: GitHub #44 and #45: projects need to know the new keys and what changed.
- summary: The guides explain the faster Flutter runs, the Rust build options and the new hints.
- final: Small text changes that must say the same thing
- depends: T-330
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md, .claude/skills/phase/SKILL.md, .agents/skills/phase/SKILL.md, docs/musicdownloader-example.toml
- read: src/config.rs, src/accepted.rs, src/cmd/test_changed.rs, src/select/dart_run.rs, src/cli.rs
- steps:
  1. README: the parts about phase test-changed and the [test_select] keys: rust_args (which arguments are refused, what a change does to old records, when it needs the owner), dart_batch, how one call is traced per file and the fallback (DEC-078), dart test packages stay one by one, the import path in --explain and the hint. Replace every statement that Dart files run one at a time or DEC-050.
  2. Playbook and both SKILL.md copies only where they say something that changed; the copies stay identical to what phase writes.
  3. Version 1.9.0 in Cargo.toml and Cargo.lock; CHANGELOG in the style of 1.8.0 with #44 and #45.
- accept: The README describes rust_args, dart_batch and the shared Flutter calls as they work, and nothing says the old rule any more.
- verify: cargo test --test next_help_tests --test skill_tests
- verified: 2026-12-26
- commit: 945dab7f042b116988577e3c8508a410fee75b8c
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-331-antigravity): done — Documented [test_select] rust_args, dart_batch, shared Flutter calls (DEC-078), --explain Dart import paths and --dry-run hint in README, orchestrator playbook and both SKILL.md copies; bumped version to 1.9.0 in Cargo.toml, Cargo.lock and CHANGELOG.md. Static checks (fmt, check, clippy) are green; next_help_tests and skill_tests await TEST.

### T-332 · [M48] GitHub #46: phase test-changed is enforced, exceptions only from the owner
- status: done
- owner: claude-opus-5.5
- priority: P1 · type: milestone
- goal: In a cycle a passing test run gives a stamp only when phase test-changed ran for every supported stack with tests, unless the owner accepted an exception with a reason and an end (DEC-079). phase status and phase history show how many tests were picked. A whole run stays possible with phase run test --all. phase init sets it up from the first cycle. Released as v1.10.0.
- why: None of the six repositories on this PC uses phase test-changed in its cycle. One project spent 2 h 45 min on 11 whole runs in four cycles.
- summary: Projects can no longer run all their tests after every small fix without the owner agreeing to it.
- commit: cd675b7
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, claude-opus-5.5): done — phase now makes sure that each cycle runs only the tests a change needs: without phase test-changed a cycle gets no test stamp, and only the owner can allow an exception. phase status and phase history show how many tests were picked, and phase run test --all still runs everything.

### T-333 · Config: [test_select] enforce and [[test_select.exception]], and phase init sets test_cmd
- status: done
- owner: phase-T-333-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-332
- why: GitHub #46, DEC-079: the rule is on by default, and only the owner may switch it off or make an exception.
- summary: The settings for the new rule: on by default, with exceptions that need a reason and an end date.
- final: Keys, their checks and their owner rule belong together
- depends: T-331
- files: src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs
- read: src/select/mod.rs, src/cmd/config.rs, src/presets.rs
- steps:
  1. [test_select] enforce = true by default. false is Loosening, back to true is Stricter.
  2. [[test_select.exception]] with stack (rust, python, js, dart), reason (not empty) and until: a phase version (1.9.0) or a date (2027-01-31). All three are required; a second exception for one stack is an error. A method tells whether an exception is expired for a given version and date: from the version or the day in until on.
  3. Classification: an added exception, a later until and a change between version and date are Loosening; a removed exception or an earlier until is Stricter; a new reason is Neutral.
  4. phase init: when the project has a preset whose stack phase test-changed supports, write test_cmd = "phase test-changed" as a real line, not a comment, and put the lint commands as a commented [[test_stages]] example. Comments explain enforce and exception.
  5. Tests for every rule above.
- accept: phase.toml knows enforce and exceptions with a checked reason and end, only the owner can loosen them, and phase init writes test_cmd = "phase test-changed" for a supported stack.
- verify: cargo test --test config_tests --test accepted_tests --test init_tests
- verified: 2026-12-26
- commit: 97411a555d5dbe6bbc157e7cd10e68297c833edb
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-333-claude): done — Added [test_select] enforce (default true) and [[test_select.exception]] (stack, reason, until) with validation, is_expired(version, today), accessors test_select_enforced() and test_select_exception(stack), and change classification. phase init writes test_cmd = "phase test-changed" and commented lint stages when a preset is found. Static checks are green, tests not run yet (CODE). For T-335: configure_commands_and_hooks in tests/e2e_lifecycle.rs replaces the old commented test_cmd line, which phase init no longer writes for the rust preset; it must replace test_cmd = "phase test-changed" instead.

### T-334 · phase test-changed leaves a mark that phase run test records
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-332
- why: GitHub #46: phase knows for sure whether phase test-changed ran; the text of a command does not say it.
- summary: A test run remembers how many tests were picked and how many were skipped.
- final: Writer, reader and record of one small file
- depends: T-340
- files: src/select/mark.rs, src/select/mod.rs, src/cmd/test_changed.rs, src/cmd/run.rs, src/cmd/plain_run.rs, src/state.rs, tests/test_changed_tests.rs, tests/run_tests.rs, tests/plain_run_tests.rs, tests/state_tests.rs, tests/lifecycle_tests.rs, tests/retry_alone_tests.rs
- read: src/cmd/retry_alone.rs, src/select/store.rs, src/integrity.rs
- steps:
  1. phase run test gives the stages and test_cmd the path of a fresh empty file in PHASE_TEST_SELECTION_PATH (add it to PHASE_RUN_VARS, which phase takes out of the environment of its own children where needed).
  2. phase test-changed, when it runs tests (not --dry-run, not --explain) and the variable is set, appends one JSON line after the run: the repository root, whether it ran with --all or --audit, whether it was traced, and for each stack found the number of units, picked and skipped. An unwritable file is a warning, never a failure.
  3. phase run test reads the lines of its own repository (several are joined for each stack) and puts them as selection in the RunRecord, in the journal entry and in the JSON. A plain run in DONE and OFF does the same. The new state fields are left out when empty, so older states keep their hash.
  4. The human report says for example: tests: 21 of 161 picked, 140 skipped.
  5. The second run of failed steps (DEC-075) adds to the same record without counting units twice.
  6. phase test-changed --audit writes the time, the commit, the number of units and the missed ones to a file last-audit.json next to the pass store.
  7. Tests: a direct call, a call inside a script, two calls for two stacks, no call, a line of another repository, a broken line, --all, a plain run, the audit file.
- accept: After phase run test the record says which stacks phase test-changed handled and how many tests it picked and skipped, also when a script called it.
- verify: cargo test --test test_changed_tests --test run_tests --test plain_run_tests --test state_tests
- attempts: 1
- verified: 2026-12-26
- commit: 4ec95b0654363b7cba359c2c9bc90c91e70339a8
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-334-claude): files added: tests/lifecycle_tests.rs, tests/retry_alone_tests.rs — The new RunRecord field needs selection: None in their literals; approved by the coordinator
- note (2026-12-26, phase-T-334-claude): done — phase run test (cycle, second run and plain run) gives its commands a fresh file in PHASE_TEST_SELECTION_PATH; phase test-changed appends one JSON line per run (src/select/mark.rs: Mark). The joined TestSelection (all, audit, traced, counts per stack name) is in RunRecord.selection, the journal and the JSON, and the report prints 'tests: X of Y picked, Z skipped'. selection is None when phase test-changed did not run. --audit writes test-select/last-audit.json (LastAudit). fmt and clippy pass; the new tests have not run yet, they wait for TEST.
- note (2026-12-26, phase): stuck — verify failed after done: phase_run_test_all_passes_env_var_directly_and_through_a_script_and_runs_every_unit | test result: FAILED. 62 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 25.80s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-335 · A cycle gets no test stamp and no start without phase test-changed
- status: done
- owner: phase-T-335-claude
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-332
- why: GitHub #46, DEC-079: agents ignored the advice and the warning.
- summary: phase refuses a cycle that would run all tests every time, and says exactly which line to change.
- final: One rule seen from start, run and stamp
- depends: T-333,T-334
- files: src/select/rule.rs, src/select/mod.rs, src/cmd/lifecycle.rs, src/cmd/run.rs, src/cmd/plain_run.rs, src/cmd/test_changed.rs, src/state.rs, src/cmd/status.rs, tests/test_rule_tests.rs, tests/lifecycle_tests.rs, tests/run_tests.rs, tests/plain_run_tests.rs, tests/e2e_lifecycle.rs, tests/state_tests.rs, src/select/mark.rs
- read: src/config.rs, src/accepted.rs, src/select/mark.rs, src/guard/shell.rs, src/guard/whole_suite.rs, src/cmd/baseline.rs
- steps:
  1. New src/select/rule.rs. A stack counts as found when the registry of src/select/mod.rs finds a project of it with at least one test unit that [test_select] ignore does not leave out; a stack whose search fails counts as found when files of it exist, with the reason in the message.
  2. phase start, with enforce = true: refuse (gate_refused) when a found stack has no valid exception and neither test_cmd nor a test stage starts phase test-changed. Look at the command starts of src/guard/shell.rs, and when a command names a file of the repository, in the text of that file. Refuse also a test_cmd that starts phase test-changed --all. The message names the stacks and gives as fixes the exact line test_cmd = "phase test-changed", the hint to move lint and format to [[test_stages]], and [[test_select.exception]] for the owner. Refuse too when an exception of a found stack is expired, naming its until and reason.
  3. phase start stores in the state that this cycle is under the rule (left out when false, so old states keep their hash). A cycle started by an older phase has no such field: there everything stays as it was, with one warning.
  4. phase run test in a cycle under the rule: the same check before anything runs. After test_cmd passed, compare the mark with the found stacks: a stack without a mark and without an exception, or a mark with --all, makes the run fail: no stamp, TEST stays open, the message says what was missing and which line to write. An exception that was valid at phase start stays valid for the cycle.
  5. phase test-changed leaves out the units of a stack with an accepted exception and says so in one line, because the project runs them itself.
  6. Plain runs in DONE and OFF never fail for this; they print the same text as a warning. phase baseline is not touched.
  7. The old warning of config_warnings goes away where the rule applies and stays for enforce = false. test_scope keeps its meaning for the guard only and does not switch the rule off.
  8. phase status shows a refusal that waits (test_cmd or an expired exception) as a warning in DONE and OFF, from the cheap text check only, without searching the stacks when no preset of a supported stack is set.
  9. Tests: whole suite written directly, hidden in a script, a script that calls phase test-changed, two stacks with one missing, exception valid, expired by version and by date, --all, a repository without tests, an old running cycle, enforce = false, a plain run.
  10. From T-333: phase init now writes a real test_cmd = "phase test-changed" line for a Rust project, so configure_commands_and_hooks in tests/e2e_lifecycle.rs, which replaces the old commented test_cmd line, must replace the new line. Look for other tests that do the same.
- accept: A whole-suite test_cmd, direct or hidden in a script, gets no test stamp and names the line to write; an expired exception stops phase start; a running cycle of an older version is not touched.
- verify: cargo test --test test_rule_tests --test lifecycle_tests --test run_tests --test plain_run_tests --test e2e_lifecycle --test state_tests
- verified: 2026-12-26
- commit: 2dc20832c15cadcf321f664198c159dff430a689
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-335-claude): files added: src/select/mark.rs — The joined TestSelection must tell per stack whether a normal phase test-changed ran, not only --all or --audit (orchestrator's addition)
- note (2026-12-26, phase-T-335-claude): done — phase start and phase run test refuse commands that visibly do not use phase test-changed (or only with --all/--audit) when a stack with tests has no valid exception; after the tests passed the marks decide per stack, and --all or --audit alone gives no stamp. New: src/select/rule.rs (check_start, check_commands, check_selection, waiting_refusals), CycleState.test_rule (TestRule with the exceptions valid at start), TestSelection.whole in mark.rs (stacks that only --all/--audit ran), journal key unselected. phase test-changed leaves out stacks with an accepted exception. phase status warns in DONE and OFF from the presets and the command text only. fmt and clippy pass; the tests have not run yet (CODE). For T-336: check_selection fails a run whose stacks are only in TestSelection.whole, so the owner's phase run test --all must be exempt. For the owner: phase.toml of this repository runs cargo test, so phase start of 1.10.0 will refuse here until lint moves to [[test_stages]] and test_cmd is phase test-changed. The first accepted phase.toml of a repository may still hold enforce = false or an exception without the owner (accepted.rs, as for every other setting).

### T-336 · phase run test --all runs every test on request
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-332
- why: GitHub #46: a whole run must stay possible, for example before a release.
- summary: The owner can still ask for a run of all tests, and anyone can between two cycles.
- final: One option with its owner check
- depends: T-335
- files: src/cli.rs, src/cmd/run.rs, src/cmd/plain_run.rs, src/cmd/test_changed.rs, src/select/rule.rs, tests/run_tests.rs, tests/plain_run_tests.rs, tests/cli_parse_tests.rs, tests/owner_tests.rs, tests/test_changed_tests.rs, src/guard/protect.rs, tests/guard_protect_tests.rs
- read: src/cmd/baseline.rs, src/owner.rs, src/guard/protect.rs, src/guard/rules.rs
- steps:
  1. phase run test --all: phase test-changed inside this run selects every unit (through an environment variable of phase, also in a script). It is recorded as a run with all tests and gives a stamp in a cycle.
  2. In a cycle it needs the owner in an interactive terminal, like the other owner commands; the guard blocks it for agents there. In DONE and OFF anyone may run it.
  3. It may be used together with --alone. The report and the journal say that all tests ran.
  4. Tests: refused without a terminal in TEST, allowed in DONE, every unit runs, a script passes it on, the guard blocks it only in a cycle.
- accept: phase run test --all runs every test: in a cycle only for the owner, in DONE and OFF for anyone.
- verify: cargo test --test run_tests --test plain_run_tests --test cli_parse_tests --test owner_tests --test test_changed_tests --test guard_protect_tests
- attempts: 1
- verified: 2026-12-26
- commit: 7656af4c83e455b889c7b0862f043e294df6d862
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-336-antigravity): files added: src/guard/protect.rs, tests/guard_protect_tests.rs — the guard must block --all in a cycle
- note (2026-12-26, phase-T-336-antigravity): done — Added phase run test --all (usable with --alone): sets PHASE_TEST_ALL=1 (unset otherwise) so phase test-changed selects every unit directly and through scripts, requires interactive owner confirmation in a cycle (allowed for anyone in DONE and OFF), blocks agents via guard owner_command only while a cycle runs, exempts owner --all runs from TestSelection.whole in check_selection while still refusing direct --all/--audit test_cmd, --audit marks, and missing stacks, and records all: true in reports and journal. Added tests across cli_parse_tests, guard_protect_tests, owner_tests, plain_run_tests, run_tests, and test_changed_tests. fmt, clippy, and land check pass; tests deferred to TEST (CODE).
- note (2026-12-26, phase): stuck — verify failed after done: phase_run_test_all_passes_env_var_directly_and_through_a_script_and_runs_every_unit | test result: FAILED. 62 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 19.21s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-337 · phase status and phase history show how many tests were picked
- status: done
- owner: phase-T-337-antigravity
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-332
- why: GitHub #46: the owner should see at once when a project runs everything.
- summary: Reports show how many tests were picked and skipped, which exceptions are open and when the selection was last checked.
- final: Two reports from the same record
- depends: T-335
- files: src/cmd/status.rs, src/history.rs, src/cmd/history.rs, tests/history_tests.rs, tests/history_cmd_tests.rs, tests/cycle_time_tests.rs, tests/test_rule_tests.rs
- read: src/state.rs, src/select/mark.rs, src/config.rs, src/timing.rs
- steps:
  1. phase status, short and full: after a test run tests: 21 of 161 picked, 140 skipped (for each stack when there are several). Open exceptions with stack, reason and until, and whether they are expired. One line about the last audit when there is one; when the project uses the selection and ten or more cycles finished since the last audit (or there was none), a hint to run phase test-changed --audit in DONE.
  2. phase history: the share for each cycle in the list, and for each run in the detail view; runs with all tests are marked. Cycles from before this version show nothing, not zero.
  3. All of it in the JSON too, with keys left out when there is nothing.
  4. Tests for each line, for old journals and for several stacks.
- accept: phase status and phase history say how many tests each run picked and skipped, and phase status lists open exceptions and the last audit.
- verify: cargo test --test history_tests --test history_cmd_tests --test cycle_time_tests --test test_rule_tests
- verified: 2026-12-26
- commit: 26790ac4dfc4359fa3c5751e76578ba466aa933d
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-337-antigravity): done — phase status (short and full) now shows picked/skipped test counts (per stack when several), open test_select exceptions with expiry, the last audit line with cycles since, and an audit hint in DONE/OFF after 10+ finished cycles without an audit or since the last one; phase history shows test selection shares per cycle in list view and per run in detail view with all-tests runs marked and old cycles omitted; JSON omits absent/empty keys. fmt, check and clippy pass (tests wait for TEST).

### T-338 · One clear rule in README, playbooks, skill and AGENTS.md block; version 1.10.0
- status: done
- owner: phase-T-338-antigravity
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-332
- why: GitHub #46: the playbook offered several ways, and agents picked the wrong one.
- summary: Every guide now gives one clear instruction for tests instead of several options.
- final: Small text changes that must say the same thing
- depends: T-336,T-337,T-341
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, AGENTS.md, src/assets/orchestrator.md, src/assets/worker.md, src/cmd/agents.rs, .claude/skills/phase/SKILL.md, .agents/skills/phase/SKILL.md, tests/agents_completions_tests.rs, tests/skill_tests.rs, tests/next_help_tests.rs
- read: src/select/rule.rs, src/select/mark.rs, src/config.rs, src/cli.rs, src/cmd/status.rs
- steps:
  1. Playbook, skill and the block phase writes to AGENTS.md: one sentence in place of the options: Tests are chosen by phase test-changed. Never write your own selection and never set a whole-suite test_cmd. Remove the advice to build a selection from PHASE_CHANGED_FILES; the variables stay documented in the README for stages.
  2. README: a section about the rule: when phase start and phase run test refuse, how a script is judged, exceptions (owner, reason, until), enforce, phase run test --all, the marks in status and history, the audit hint, and that a running cycle keeps its old rules. The [test_select] table and the command table. A short list for moving an existing project: lint and format to [[test_stages]], test_cmd = "phase test-changed", phase test-changed --all once in DONE, phase test-changed --audit once, phase config accept by the owner.
  3. Update AGENTS.md of this repository through phase agents install or the same text.
  4. Version 1.10.0 in Cargo.toml and Cargo.lock; CHANGELOG in the style of 1.9.0 with #46, with a clear note that phase start now refuses projects that run whole suites.
  5. README: add PHASE_TEST_SELECTION_PATH to the table of run variables (T-334), and say in the part about the environment that session, terminal and agent variables are taken out of the test runs and do not count, and that the reason names the variables that changed (T-340). CHANGELOG names T-340 too.
- accept: Every guide gives the same single rule, and the README explains exceptions, the whole run and how to move a project.
- verify: cargo test --test agents_completions_tests --test skill_tests --test next_help_tests
- verified: 2026-12-26
- commit: caf94e0c87dacd64984ce0cef19ece4156b3da71
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-338-antigravity): done — Updated playbooks, skill, AGENTS.md block and README with the single phase test-changed rule, enforcement/exceptions/migration docs, PHASE_TEST_SELECTION_PATH/PHASE_TEST_ALL (T-342), T-340 env filtering, T-341 first-config acceptance, and bumped version to 1.10.0 with CHANGELOG. fmt, check, clippy and land check pass; tests deferred to TEST (CODE).

### T-339 · A Dart source that only tests outside the shared call import does not count for the files of the call
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-326
- why: Found by the worker of T-329: with a warm build cache the Flutter compiler probably also reads sources that only other tests of the package import. They would then select every file of the call later: safe, but more tests than needed.
- summary: Fewer tests start after a change, because a file counts only for the tests that really use it.
- final: One condition and its test
- depends: T-330
- files: src/cmd/test_changed.rs, tests/test_changed_tests.rs
- read: src/select/mod.rs, src/select/dart.rs
- steps:
  1. trace_files in src/cmd/test_changed.rs builds the set imported from the units of the call. Build it from all units of the project instead (Project.units with Deps::Files), picked or not. The rest of the rule stays: a file keeps a Dart source that is in its own import graph, that its own process touched, or that is in no unit's graph; a unit with Deps::Global keeps everything.
  2. Adjust the comments that say files of the call (the module comment and trace_files).
  3. Test: the shared log holds a source that only an unselected test of the package imports; after the run a change of that source selects only that test. Keep the test that a source in nobody's graph counts for every file.
- accept: After a shared call, a change of a Dart source selects only the tests whose import graph or own process used it, also when the compiler read it from the cache.
- verify: cargo test --test test_changed_tests
- attempts: 1
- verified: 2026-12-26
- commit: da249bf18e59b301dc40fc7b0c195a5cec72246c
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-339-antigravity): done — Built trace_files imported set from all Project.units (Deps::Files) instead of only the call jobs, updated module and trace_files comments, and added test_changed_tests coverage for warm-cache Dart sources imported only by unselected tests. Static checks (fmt, check, clippy --all-targets -D warnings, land check) passed; tests await TEST.
- note (2026-12-26, phase): stuck — verify failed after done: an_untraced_flutter_run_splits_a_long_list_too | test result: FAILED. 54 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 15.42s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-340 · A new agent session or shell must not make every test run again
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-332
- why: Found in the live test of 1.9.0: the environment digest counts every variable, also ones that only name the session (CLAUDE_CODE_SESSION_ID, CLAUDE_CODE_MESSAGING_TOKEN, CLAUDE_PID, ORCA_AGENT_SESSION_ID, SHLVL, PWD, _). All 165 units of the todo repository ran again from another shell. With phase test-changed enforced, every new session would run everything.
- summary: Tests that did not change stay skipped when another agent or another terminal starts the run, and phase names the setting that changed when it does matter.
- final: The list, the clean start and the digest are only right together
- depends: T-331
- files: src/select/trace.rs, src/select/store.rs, src/select/engine.rs, src/cmd/test_changed.rs, tests/select_trace_tests.rs, tests/select_engine_tests.rs, tests/test_changed_tests.rs, src/select/rust_run.rs, src/select/dart_run.rs, src/select/python_run.rs, src/select/js_run.rs
- read: src/select/rust_run.rs, src/select/dart_run.rs, src/runner.rs, src/select/trace_windows.rs
- steps:
  1. A built-in list of variables that only name a session, a terminal or an agent, exact names and prefixes, compared without case: CLAUDE_*, CLAUDECODE, AI_AGENT, ORCA_*, ANTIGRAVITY_*, GEMINI_CLI*, CODEX_*, TODO_AGENT, TODO_SESSION, DOSSIER_AGENT, SHLVL, PWD, OLDPWD, _, EFC_*, CHROME_CRASHPAD_PIPE_NAME, WT_SESSION, WT_PROFILE_ID, TERM_SESSION_ID, VSCODE_*, SESSIONNAME, FPS_BROWSER_*. Keep the list in one place with a comment for each group.
  2. Selection stays complete (DEC-044) because the tests cannot see these variables either: every unit run of phase test-changed, traced and untraced, alone and shared, and the cargo calls that build tests start without them. Only then may the digest leave them out. The PHASE_ variables stay as they are.
  3. On Windows the digest compares variable names without case.
  4. The pass store keeps, once for each environment digest in use, a short hash of the value of each variable (never the value), and drops the ones no record uses. The reason then names what changed: environment changed: PATH, JAVA_HOME (at most five names, then the number of others). Without the stored names the old text stays.
  5. Old records have another digest, so everything runs once after the update; say so in one line of the report when all units are selected for this reason.
  6. Tests: another value of each group selects nothing; the unit run does not see the variables; a changed PATH selects and is named; Path and PATH are the same on Windows; an old store loads; values are not in the store.
- accept: Another session, terminal or agent selects no unchanged unit, the tests do not see the left-out variables, and a real change of the environment is named in the reason.
- verify: cargo test --test select_trace_tests --test select_engine_tests --test test_changed_tests
- attempts: 1
- verified: 2026-12-26
- commit: 54187ddfba696e69446413c7d612132c26aeb26b
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-340-antigravity): files added: src/select/rust_run.rs, src/select/dart_run.rs, src/select/python_run.rs, src/select/js_run.rs — Coordinator approved editing the four stack runners to unset session env vars on child commands
- note (2026-12-26, phase-T-340-antigravity): done — Added grouped case-insensitive SESSION_ENV_RULES and shared env-stripping helpers in src/select/trace.rs, stripped session vars from all traced/untraced unit runs and Rust build/list calls while keeping PHASE_* intact, made env_digest case-insensitive on Windows, stored per-digest variable value hashes (pruned when unused) in PassStore to name up to 5 changed env vars in Reason::EnvChanged, added one-line report note for pre-update env digests, and added tests across select_trace_tests, select_engine_tests and test_changed_tests. Static checks (fmt, check, clippy --all-targets -D warnings, land check) passed; tests await TEST.
- note (2026-12-26, phase): stuck — verify failed after done: phase_run_test_all_passes_env_var_directly_and_through_a_script_and_runs_every_unit | test result: FAILED. 62 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 20.26s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-26, phase): done — verify passed again after give-back

### T-341 · The first phase start does not accept a weakened test rule without the owner
- status: done
- owner: phase-T-341-claude
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-332
- why: DEC-079: only the owner accepts enforce = false or a [[test_select.exception]]. Today the first phase.toml of a repository is accepted unread at phase start, so an agent can write either without the owner.
- summary: In a new repository the first cycle no longer accepts a switched-off test rule or an exception by itself; the owner has to accept it.
- final: One rule in one function with its tests
- depends: T-335
- files: src/accepted.rs, src/cmd/config.rs, tests/accepted_tests.rs, tests/lifecycle_tests.rs, tests/test_rule_tests.rs
- read: src/select/rule.rs, src/cmd/lifecycle.rs, src/owner.rs
- steps:
  1. src/accepted.rs, accept_for_start: when no accepted copy exists and the working phase.toml has [test_select] enforce = false or any [[test_select.exception]], refuse with the same kind of gate refusal as for loosening changes (keys test_select.enforce and test_select.exception.<stack>, OWNER_ACCEPT_COMMAND as hint and fix) and write nothing. Everything else in a first phase.toml is accepted as before.
  2. src/cmd/config.rs: phase config accept already works without an accepted copy; keep that. Its report and the text of phase config diff without an accepted copy name these keys, and diff says the owner must accept instead of saying the next phase start accepts it.
  3. Tests in tests/accepted_tests.rs: a first file with enforce = false, one with an exception, and one without either; nothing is written on a refusal; after an owner accept the start works.
  4. tests/lifecycle_tests.rs starts cycles with enforce = false as the first file: write the accepted copy there first with accepted::write_accepted_bytes. Look for other tests that do the same with git grep.
- accept: The first phase start refuses enforce = false and exceptions until the owner ran phase config accept, and every other first phase.toml starts as before.
- verify: cargo test --test accepted_tests --test lifecycle_tests
- verified: 2026-12-26
- commit: a92778e82a83430df7a8646ba2357e3a8332c83e
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-341-claude): files added: tests/test_rule_tests.rs — first starts with a weakened rule now need the accepted copy (forced: files held by T-337)
- note (2026-12-26, phase-T-341-claude): done — A first phase.toml with enforce = false or a test_select.exception refuses until phase config accept; config diff and accept name the keys. Also adjusted tests/test_rule_tests.rs. Tests not run yet (CODE).

### T-342 · Tests started by phase test-changed do not inherit its own two variables
- status: done
- owner: phase-T-342-claude
- priority: P1 · difficulty: 1 · type: bug
- milestone: T-332
- why: phase test-changed passes PHASE_TEST_ALL and PHASE_TEST_SELECTION_PATH on to every test it starts. A test that itself runs phase test-changed, as in this repository, then picks every unit and writes into the mark file of the outer run.
- summary: A run of all tests no longer passes its switch on to the tests themselves, so tests that start phase behave as usual.
- depends: T-336
- files: src/select/trace.rs, tests/select_trace_tests.rs
- read: src/cmd/run.rs, src/select/mark.rs
- steps:
  1. In src/select/trace.rs, SESSION_ENV_RULES: add at the end of the list the comment line "// Meant only for `phase test-changed` itself, not for the tests it starts." and two entries: EnvRule::Exact("PHASE_TEST_ALL"), EnvRule::Exact("PHASE_TEST_SELECTION_PATH").
  2. In the doc comments of SESSION_ENV_RULES, strip_session_env and strip_session_env_options, change "`PHASE_*` variables stay untouched." to "Every other `PHASE_*` variable stays untouched." Change the same words in the module comment at the top of the file if they are there.
  3. In tests/select_trace_tests.rs, test session_variables_of_every_group_are_left_out_case_insensitively: add ("PHASE_TEST_ALL", "1") and ("phase_test_selection_path", "C:/marks") to session_vars. Leave non_session as it is.
- accept: Tests started by phase test-changed do not see PHASE_TEST_ALL or PHASE_TEST_SELECTION_PATH, and still see PHASE_CHANGED_FILES and the other run variables.
- verify: cargo test --test select_trace_tests
- verified: 2026-12-26
- commit: 1426a7d1fd093a9c3209eebc698306eec3b241c0
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-342-claude): done — Added PHASE_TEST_ALL and PHASE_TEST_SELECTION_PATH to SESSION_ENV_RULES with a comment, reworded the three PHASE_* doc comments to 'Every other PHASE_* variable stays untouched', and added both names to session_vars in session_variables_of_every_group_are_left_out_case_insensitively; rustfmt --check and cargo check --all-targets pass, cargo test deferred to TEST.

### T-343 · The PROMPT variable of cmd does not make every test run again
- status: done
- owner: phase-T-343-antigravity
- priority: P1 · difficulty: 1 · type: bug
- milestone: T-332
- why: phase run test starts test_cmd through cmd.exe, which sets PROMPT. A direct phase test-changed from Git Bash has no PROMPT, so after phase test-changed --all the next phase run test runs every test again with 'environment changed: PROMPT'.
- summary: Tests that passed in a direct run are no longer repeated in the next cycle only because Windows adds a harmless variable.
- depends: T-342
- files: src/select/trace.rs, tests/select_trace_tests.rs, README.md, CHANGELOG.md
- steps:
  1. In src/select/trace.rs, SESSION_ENV_RULES: directly after the line EnvRule::Exact("_"), add the comment line "// The prompt text that cmd.exe sets for everything it starts." and EnvRule::Exact("PROMPT").
  2. In tests/select_trace_tests.rs, test session_variables_of_every_group_are_left_out_case_insensitively: add ("PROMPT", "$P$G") to session_vars, and "GIT_TERMINAL_PROMPT" to the list non_session.
  3. In README.md, section "Moving an existing project", step 3 becomes: Run `phase test-changed --all` once in DONE, from the same kind of shell the cycles use (Git Bash and PowerShell give tests a different environment, so a change between them runs every test again).
  4. In CHANGELOG.md, section 1.10.0, the line that ends with (T-340): change the end to (T-340, T-343) and add before it: This includes `PROMPT`, which cmd.exe adds.
- accept: PROMPT does not count in the environment digest and is not passed on to the tests.
- verify: cargo test --test select_trace_tests
- verified: 2026-12-26
- commit: b234742a5d44ba98ee54935c8836dece9552e271
- by: Reynan Henry Tandoyo
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-26, phase-T-343-antigravity): done — Added PROMPT to SESSION_ENV_RULES with comment, updated select_trace_tests, README.md, and CHANGELOG.md; cargo fmt --check and cargo check --all-targets pass, cargo test deferred to TEST.

### T-345 · [M49] GitHub #47, #48, #56, #64: runs after a small change are fast, free CPU is used, no Rust test is lost
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: phase test-changed runs a test again only when something it depends on changed: in this repository a run without changes picks at most 8 of the 89 test units of 1.10.0 (23 before), no unit runs twice, a Vitest project selects nothing in a second run (GitHub #47), and phase test-changed --audit reports 0 missed. Up to four projects share the PC when CPU and memory allow it (GitHub #48). Every Rust test target that cargo test builds has a unit, and targets left out because of a feature are named (GitHub #58, #64). Released as v1.12.0, after M50.
- summary: Runs after a small change get shorter, and projects wait less for each other when the PC has room.
- commit: 042d479
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): done — GitHub #48, #56 and #64 fixed, the largest causes of #47 fixed, released as v1.12.0. Up to four projects share the PC when CPU and memory allow it; a run with nothing to do does not wait; files that phase, Dart and npm keep about their own runs, two Windows devices and doc units without doc tests no longer make tests run again; Git Bash is traced; features that a dependency turns on count for required-features, and Rust targets left out are named.

### T-346 · Files that phase and Dart keep about their own runs are no inputs of a test
- status: done
- owner: phase-T-346-claude
- priority: P1 · difficulty: 1 · type: perf
- milestone: T-345
- why: 9 of 89 test units of this repository run every time because %LOCALAPPDATA%\phase\queue changes with each phase run, and any Flutter run on the PC changes two telemetry files of Dart that other units opened. Together about 4 of the 10 minutes of test time of a run without changes.
- summary: Tests no longer run again only because another run changed the waiting list of phase or the usage log of Dart.
- files: src/select/trace.rs, tests/select_trace_tests.rs
- read: src/queue.rs
- steps:
  1. src/select/trace.rs, TraceRoots::for_repo: after the three push_unique calls, add to roots.dropped: the folder in the variable PHASE_QUEUE_DIR when it is set and not empty, else %LOCALAPPDATA%\phase\queue when LOCALAPPDATA is set; and, when APPDATA is set, the two files %APPDATA%\.dart-tool\dart-flutter-telemetry-session.json and %APPDATA%\.dart-tool\dart-flutter-telemetry.log. Use crate::queue::QUEUE_DIR_ENV for the name.
  2. Put the paths in one function run_state_paths(get: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf>, so that a test can give the variables, and call it with std::env::var_os.
  3. Doc comments of TraceRoots::dropped and for_repo: name these paths and why (they only say when something ran, DEC-044).
  4. tests/select_trace_tests.rs: run_state_paths with both variables, with PHASE_QUEUE_DIR, with none; and Normalizer drops an opened path below the queue folder and the two files, but keeps %LOCALAPPDATA%\phase\other.txt and %APPDATA%\.dart-tool\package_config.json.
- accept: A change in the queue folder or in the two telemetry files selects no test; every other file next to them still does.
- verify: cargo test --test select_trace_tests
- verified: 2026-12-27
- commit: e06e37717a4b3dc7be7cc022460cdeefb0df04a4
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-346-claude): done — Trace drops phase's queue folder and Dart's two telemetry files (run_state_paths, DEC-082); the tests are in tests/select_trace_tests.rs and run in TEST; cargo check, clippy and fmt are clean.

### T-347 · The tracer ignores two Windows devices that are no files (disk name, network drives)
- status: done
- owner: phase-T-347-claude
- priority: P1 · difficulty: 2 · type: perf
- milestone: T-345
- why: GitHub #47: Vite runs 'net use' in each Vitest run, which opens \Device\DfsClient, so all 99 Vitest files of a project always run. FND-056: the linker opens \??\PhysicalDrive0, so e2e_lifecycle, next_wiring_tests, prereq_tests and select_rust_run_tests always run here. normalize_dos_path_classified already answers NonDiskDevice for both, but GetFileType says FILE_TYPE_DISK, and record_open_paths then writes an 'unresolved path' line all the same.
- summary: Vitest files, and tests that link programs, can be skipped again when nothing changed.
- final: C++ hook change with a traced test
- files: tracer/windows/hook.cpp, tests/select_trace_windows_tests.rs
- read: src/select/trace_windows.rs
- steps:
  1. tracer/windows/hook.cpp: a helper is_known_device_name for exactly these names, any case, nothing after them: \Device\DfsClient, also as \??\DfsClient and \\.\DfsClient, and \??\PhysicalDrive<digits> and \\.\PhysicalDrive<digits>.
  2. record_open_paths: when neither the final nor the requested path resolved and the requested name is such a name, return without a U line. DfsClient counts with every access, because it is the control device of the DFS client. A PhysicalDrive counts only without FILE_READ_DATA and without a write access, because a raw read could read a file; pass the desired access in from each caller that has it.
  3. Every other unresolved name keeps its line, also a path below \Device\DfsClient. A real UNC path stays an observation as today.
  4. Look at the other callers of record_unresolved_path (lines 1288, 1320, 1357, 1487) and use the helper where the same two names can arrive.
  5. tests/select_trace_windows_tests.rs: traced 'net use' is traceable; a traced python process opens \\.\PhysicalDrive0 through ctypes and CreateFileW with access 0 (traceable) and, with GENERIC_READ, stays untraceable or is refused by Windows.
  6. A test marked #[ignore] like the one for Flutter, run by hand before the release: a small real Vitest project (npm install), one passing run, then phase test-changed --dry-run selects nothing. If another reason appears there, fix it or file it.
- accept: A second --dry-run of a small Vitest project selects nothing, a program that only asks a disk for its name is traceable, and one that wants to read the disk is not.
- verify: cargo test --test select_trace_windows_tests
- verified: 2026-12-27
- commit: 1ee7fb6ffb7ea1119fc920693ab62d1e9fdf913d
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-347-claude): done — is_known_device_name in hook.cpp; net use, PhysicalDrive0 and ignored Vitest tests added, run in TEST

### T-348 · A test that only fails under the tracer runs once, not twice
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: perf
- milestone: T-345
- why: select_completeness_tests, select_trace_windows_tests and test_changed_tests fail under the tracer each time and then run again alone without it. The second run also waits until everything else is done.
- summary: Tests that cannot be watched by phase are run once without watching instead of failing first and then running again.
- final: Scheduling decision that must not skip a test
- files: src/cmd/test_changed.rs, src/select/store.rs, tests/test_changed_tests.rs
- read: src/select/engine.rs, src/select/trace.rs
- steps:
  1. store.rs: TracedPass gets an optional phase_version, written for a pass with TRACER_ONLY_FAILURE_REASON; old records without it stay readable.
  2. test_changed.rs: a unit whose last pass has that reason and the version of this phase runs once, untraced, in the parallel part, and is recorded with the same reason again. It still runs every time: nothing is skipped that ran before.
  3. It is tried under the tracer again with --all, with --audit, after a phase update, and when the unit's own source or executable changed.
  4. The warning 'failed under the tracer but passed untraced' appears only when it was really tried. --dry-run keeps the reason.
  5. Tests with the fake tracer: runs once, tried again in each case of step 3, an untraced failure is a real failure.
- accept: Such a unit runs once in a normal run, is still run every time, and is tried under the tracer again after a change, with --all, with --audit and after a phase update.
- verify: cargo test --test test_changed_tests
- attempts: 1
- verified: 2026-12-27
- commit: 5f52fb1145d30e97076594bbebef3c4a2e4de7dc
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-348-claude): done — A unit known to fail only under the tracer runs once, untraced, in the parallel part; tried under the tracer again with --all, --audit, another phase version or a changed test file/executable. If it fails beside other units it runs alone once more, untraced.
- note (2026-12-27, phase): stuck — verify failed after done: a_run_with_nothing_to_run_does_not_queue_and_leaves_its_mark | test result: FAILED. 85 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 43.00s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-27, phase): done — verify passed again after give-back

### T-349 · The tracer follows Git Bash and what it starts, and names a program it lost
- status: done
- owner: phase-T-349-claude
- priority: P1 · difficulty: 4 · type: perf
- milestone: T-345
- why: FND-056: the hook cannot enter Git for Windows' usr\bin\bash.exe and sh.exe ('child <pid> could not get tracer DLL (error 0)'); they and everything they start, git hooks and a local git push are lost ('was started outside the traced path'). So git_tests, land_tests, runner_tests, queue_run_tests and hooks_tests always run, and so does each test in another project that starts bash. git, cmd, start /b, 32-bit cmd, ping, taskkill, powershell, pwsh, node and rustc are followed. The reason names only a process number, so nobody can see which program it was.
- summary: phase can watch tests that start Git Bash or git hooks, so those tests no longer run every time.
- final: Cause is open and a wrong fix could miss a test
- depends: T-347
- files: tracer/windows/hook.cpp, tracer/windows/launch.cpp, src/select/trace_windows.rs, tests/select_trace_windows_tests.rs
- read: src/runner.rs, src/cmd/land.rs, tests/runner_tests.rs, tests/git_tests.rs, tracer/windows/detours/creatwth.cpp
- steps:
  1. Find why DetourUpdateProcessWithDll fails for usr\bin\bash.exe and usr\bin\sh.exe (MSYS2 programs with a high fixed image base): 'error 0' hides the real error, so keep the error from before the helper is tried. Reproduce it with one traced bash -c "echo hi".
  2. Fix the injection for them. Then check the fork of MSYS2 (a subshell starts a suspended copy of itself and copies its memory): the copy must be traced too, or the unit stays untraceable.
  3. If it cannot be done safely, say so in the module comment with the reason; do not guess what bash read. Whenever it is not certain, the unit keeps running every time (DEC-044).
  4. The three reasons about a process name its program: the hook writes the image name (QueryFullProcessImageNameW) with the C line and the U lines of a child, the J line has it already, and trace_windows.rs puts it into the text.
  5. Tests, each skipped when Git Bash is missing: bash -c that reads a file, a subshell that reads a file, a git commit with a hook that reads a file. Each trace holds the file that was read. One test that a program phase cannot follow is named in the reason.
- accept: A traced bash -c, a subshell and a git hook report the files they read and are traceable, or the module comment says why this is impossible; every reason about a lost process names its program.
- verify: cargo test --test select_trace_windows_tests
- verified: 2026-12-27
- commit: c47b0ea3c44442252eacb5928f97aaba7c5daead
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-349-claude): done — Cause: not the image base. Detours 4.0.1 (FindAndAllocateNearBase) starts at the end of the section sizes; for bash.exe and sh.exe (8 of 245 programs in Git's usr\bin) that is in the first page of a free 64 KB block, the distance gets negative, is read as over 4 GB, and it fails without an error code. hook.cpp reserves that block and tries again; the vendored Detours stays unchanged. MSYS2 forks are traced (own DLL and log per copy). Measured with 3 probes: subshells, pipelines, login shell, perl fork, commit hook, push with hooks: output as untraced, nothing lost; about 1000 forks complete; a fork takes 18 ms traced, 12 ms plain (median). Reasons name the program and keep the first error. Added: a child is also missed when a traced process got its ID later. Open: (1) a 32-bit program that starts bash still loses it (64-bit Detours helper), the reason names it; (2) single stalls of up to 4.7 s in the first two probes on a busy PC did not come back in 600 forks, cause unknown; (3) the new tests are written, not run: they run in TEST.

### T-350 · README, CHANGELOG and version 1.12.0
- status: done
- owner: phase-T-350-claude
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-345
- why: Release of the milestone.
- summary: The guides say which files no longer make a test run again and how many projects run at once.
- final: A release needs four files, all of them small text changes
- depends: T-346,T-347,T-348,T-349,T-357,T-358,T-359,T-360,T-361,T-368,T-392,T-393,T-390
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock
- read: src/select/trace.rs, src/cmd/test_changed.rs, src/select/trace_windows.rs
- steps:
  1. Cargo.toml and Cargo.lock: version 1.12.0.
  2. CHANGELOG.md: a section ## 1.12.0 in the style of 1.10.0, one line per task of the milestone, with GitHub #47, #48, #56, #58 and #64.
  3. README.md, Test selection: the queue folder of phase, the two telemetry files of Dart, \Device\DfsClient and a question to PhysicalDrive0 for its properties are no inputs; a unit that fails only under the tracer runs once per run and is tried under the tracer again with --all, --audit, after a phase update and after a change; when a doc unit is skipped; the reasons name the program that could not be followed, and what holds for Git Bash.
  4. README.md, Machine queue: four seats, the rule for CPU and memory with all neighbours, the 15 seconds after a start, --alone, 'names its neighbours', the table, and in Limits: every project on the PC needs 1.12.0 to use seats 3 and 4, an older one waits for them. The decision number becomes the one that replaces DEC-074. Search for 'two' in that section.
  5. README.md, Test selection, the paragraph 'A unit that fails under the tracer is retried alone': since T-348 a unit that fails only under the tracer runs once, untraced, beside the others; it is tried under the tracer again with --all and --audit, after a phase update and when its own test file or executable changed, and the warning appears only then.
  6. README.md and CHANGELOG.md also name T-368 (a run with nothing to do does not wait in the queue, GitHub #56) and T-392 (npm's log folder is no input).
  7. README.md and CHANGELOG.md also name T-393 (features that a dependency turns on count for required-features, as cargo itself counts them, GitHub #64) and T-390 (the line that names Rust targets left out because a feature is off).
- accept: The version is 1.12.0, and no sentence in the README says that only two projects share the compute lane.
- verify: cargo test --test next_help_tests
- verified: 2026-12-27
- commit: e4e3f1f038d733b0eb94186c0dbe35b7de636953
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-350-claude): done — README, CHANGELOG 1.12.0 and version bump

### T-351 · [M50] GitHub #49: phase test-changed leaves no test out
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: Every test that the project's own runner would run belongs to a unit of phase test-changed: Rust (cargo test), Vitest and Jest, and pytest. When phase cannot tell, the run says so. Checked in small repositories by comparing the tests that ran with cargo test, vitest list and pytest --collect-only. Released as v1.11.0, before M49.
- summary: phase finds every test of a project, also those that a macro, a special file name or a setting hides from it today.
- commit: 9a39d60
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): done — GitHub #49 fixed and released as v1.11.0. Every library has a rest unit, so tests in modules that the source text does not show run too; programs, examples and benches with test = true have units; Vitest, Jest and pytest are asked which files they run as tests, and a runner that cannot answer is a warning.

### T-352 · Rust: every unit test of a library belongs to exactly one unit
- status: done
- owner: phase
- priority: P0 · difficulty: 3 · type: bug
- milestone: T-351
- why: GitHub #49: units come from the source text, so tests in a module declared by a macro have no unit and are left out without a word. Seen as well (2026-12-27): a plain #[test] in a file that also has a test module, or in a normal inline module, has no unit. A library whose only tests are such tests is not even built. The issue proposes one remembered unit per found module; one rest unit per library is chosen instead, because it needs no memory, is counted by every --dry-run and can never be out of date.
- summary: Library tests in modules that phase cannot see in the source text are found and run too.
- final: Decides how tests are assigned, a mistake leaves tests out
- files: src/select/rust.rs, src/select/rust_run.rs, src/cmd/test_changed.rs, tests/select_rust_tests.rs, tests/select_rust_run_tests.rs, tests/test_changed_tests.rs
- read: src/select/mod.rs, src/select/engine.rs, src/select/rule.rs
- steps:
  1. rust.rs: each library target with test = true in cargo metadata always gets the unit rust:<pkg>:lib (kind lib, empty target), the rest unit. Its dependencies are Deps::Global until it has a trace. A library with test = false gets no lib unit at all, as with cargo test. The module units stay as they are.
  2. rust_run.rs: one function assigns every name on the list of the built test program (--list --format terse) to exactly one unit: the module unit with the longest matching module path, else the rest unit. It gets the module paths of all units of the package from the project, not only of the selected ones. The traced way (RustBuild::unit_command) and the untraced way (run_lib_unit) both use it.
  3. The command line has a limit (MAX_EXACT_FILTER_LEN). When the exact names of the rest unit do not fit, it runs the whole test program without a filter: a test may then run twice, but none is left out.
  4. The run prints which tests ran in the rest unit although they lie in a module: 'rust:demo:lib also runs 1 test in modules that phase does not see in the source: report::tests::it_works', at most 10 names and then 'and N more'; --json has all of them. With --all and --audit it also names the module units that matched no test.
  5. When the list cannot be read, the lib units fail as they do today; they never pass with 0 tests because of that.
  6. Tests: the example of GitHub #49, a macro module with a child module that has tests, a top-level #[test] next to a test module, an inline module without cfg(test), nested test modules (each test runs once), a list that is too long, test = false.
- accept: For each example cargo test and phase test-changed --all run the same library tests, each once, traced and untraced; the run names the tests outside the known modules.
- verify: cargo test --test select_rust_tests --test select_rust_run_tests --test test_changed_tests
- attempts: 1
- verified: 2026-12-27
- commit: 79146c1938530500906df09ed27c1c94d47935a6
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-352-claude): done — Every library with test = true has the rest unit rust:<pkg>:lib; each listed test belongs to one unit; the report names hidden tests and units without tests. Tests written, not run (CODE).
- note (2026-12-27, phase): stuck — verify failed after done: subprocess_python_js_and_flutter_runs_strip_session_variables | test result: FAILED. 70 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 27.09s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-27, phase): done — verify passed again after give-back

### T-353 · Rust: programs, examples and benches that cargo test runs get a unit
- status: done
- owner: phase-T-353-antigravity
- priority: P0 · difficulty: 3 · type: bug
- milestone: T-351
- why: FND-057, found while planning GitHub #49: a bin gets a unit only when its source text shows a test, so a macro hides it; examples and benches with test = true get none at all, although cargo test runs their tests.
- summary: Tests in programs, examples and benches are run whenever the project's own test command runs them.
- final: Has to match cargo's own rules exactly
- depends: T-352
- files: src/select/rust.rs, src/select/rust_run.rs, src/select/mod.rs, src/select/rule.rs, tests/select_rust_tests.rs, tests/select_rust_run_tests.rs, tests/test_rule_tests.rs
- read: src/cmd/test_changed.rs
- steps:
  1. rust.rs: every bin, example and bench target with test = true in cargo metadata gets a unit: rust:<pkg>:bin:<name>, rust:<pkg>:example:<name>, rust:<pkg>:bench:<name>. A bin no longer needs a visible test. Dependencies as for a bin today.
  2. A target whose required-features are not all switched on by the default features and [test_select] rust_args gets no unit, because cargo test leaves it out as well and cargo test --bin <name> would fail. Read required-features and the package's features table from cargo metadata; this also holds for integration tests.
  3. rust_run.rs: the kinds example and bench in PackageTargets, group_targets, unit_key, Artifact::test_key, run_unit (--example <name>, --bench <name>) and the variables: cargo sets CARGO_BIN_EXE_<name> for benches as for integration tests.
  4. rule.rs, found_stacks: a repository whose only Rust units are bins without a visible test does not become a stack with tests, so phase start refuses nothing that it accepts today. The run itself still builds and runs them.
  5. Tests: a bin whose tests are behind a macro, an example and a bench with test = true and without, a bin with required-features on and off, a bin without tests (runs once, then is skipped), and phase start in a repository with only such a bin.
- accept: For a package with all these targets cargo test and phase test-changed --all run the same tests, a target without its required features is left out by both, and a program without tests does not put a repository under the rule.
- verify: cargo test --test select_rust_tests --test select_rust_run_tests --test test_rule_tests
- verified: 2026-12-27
- commit: 41362a5b9e67091728b7472661a6b3861d2fbdb7
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-353-antigravity): forced claim (files held by T-354)
- note (2026-12-27, phase-T-353-antigravity): done — Every bin, example and bench target with test = true and enabled required-features gets a unit; rust_run builds and runs examples and benches (with CARGO_BIN_EXE_ for benches); found_stacks ignores bins without visible tests so phase start stays compatible. Static checks and clippy clean; tests written, not run (CODE).

### T-354 · JS: test files that only the project's own pattern names are found
- status: done
- owner: phase
- priority: P0 · difficulty: 4 · type: bug
- milestone: T-351
- why: FND-057, found while planning GitHub #49: units are the files *.test.*, *.spec.* and __tests__/. With test.include = ['checks/**/*.js'] in vitest.config.js the file checks/a.js has no unit and is left out without a word. The config is code, so only the runner knows the answer.
- summary: phase asks Vitest or Jest which test files there are, so files with unusual names are run too.
- final: New step between runner, store and selection
- depends: T-352
- files: src/select/mod.rs, src/select/js.rs, src/select/js_run.rs, src/select/store.rs, src/cmd/test_changed.rs, tests/select_js_tests.rs, tests/select_js_run_tests.rs, tests/test_changed_tests.rs
- read: src/select/rule.rs, src/select/python_run.rs
- steps:
  1. mod.rs: StackRunner gets a method that lists the test files of a project as the runner sees them, repository-relative; the default answer is 'not supported'. js_run.rs: vitest list --filesOnly --json and jest --listTests, with the configured js_runner.
  2. test_changed.rs asks before it selects: always with --all and --audit, else when the project's file names, its config and lock files or the toolchain changed since the last answer. The answer is kept in the pass store with the digest of these. --dry-run and --explain never start the runner; they use the last answer and say when it is out of date.
  3. Every listed file without a unit gets one, built like the others (same id form, same import graph). phase start and the stamp rule (rule.rs, found_stacks) count them through the same way.
  4. A file that phase knows and the runner does not list keeps its unit.
  5. When the runner cannot list (old version, error), the run prints a warning that names the project and the reason, and --all and --audit say that it is not proven that every test file was found.
  6. Tests with a fake runner: an extra file, no change (not asked again), a changed config, a new file, a runner that cannot list.
- accept: With a custom include pattern every file of vitest list has a unit, a second run without changes does not ask again, and a runner that cannot answer gives a clear warning.
- verify: cargo test --test select_js_tests --test select_js_run_tests --test test_changed_tests
- attempts: 2
- verified: 2026-12-27
- commit: d0d9d8cf32c517ec86605d33b56129e0231514ab
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-354-claude): stuck — land conflict: src/select/mod.rs
- note (2026-12-27, claude-opus-5.5): unblocked — Keep both trait methods (discover_for_rule and list_requests), rebase on main and land again
- note (2026-12-27, phase-T-354-claude): done — Vitest and Jest are asked for their test files (always with --all/--audit, else when file names, configs, lock files or toolchain changed); each listed file without a unit gets one; the answer is in the pass store and the JS graph reads it there, so phase start and the stamp rule count it. A runner that cannot list is a warning, asked again next run; npx may not install one only to be asked. For T-355: implement StackGraph::list_requests, StackRunner::list_test_files and read store::listed_files in discover. Tests written, not run (CODE); the vitest output format was read in the source of Vitest 4.1.12 and 5.0.2, no real Vitest or Jest was run.
- note (2026-12-27, phase): stuck — verify failed after done: subprocess_python_js_and_flutter_runs_strip_session_variables | test result: FAILED. 70 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 27.19s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-27, phase): done — verify passed again after give-back

### T-355 · Python: doctests and other tests that only pytest knows are found
- status: done
- owner: phase-T-355-antigravity
- priority: P0 · difficulty: 3 · type: bug
- milestone: T-351
- why: FND-057, found while planning GitHub #49: with addopts = '--doctest-modules' pytest runs m.py::m.f, but phase has a unit only for files that match python_files, so doctests, --doctest-glob files and files collected by a plugin are left out without a word.
- summary: phase asks pytest which files hold tests, so doctests in normal modules are run too.
- final: When to ask again needs care, a miss leaves tests out
- depends: T-354
- files: src/select/python.rs, src/select/python_run.rs, tests/select_python_tests.rs, tests/select_python_run_tests.rs, src/select/mod.rs, src/select/js.rs, src/select/js_run.rs, src/cmd/test_changed.rs
- read: src/select/mod.rs, src/select/js_run.rs, src/cmd/test_changed.rs
- steps:
  1. python_run.rs: the listing method of the JS task with <python_runner> --collect-only -q; the file is the part of each line before the first '::'. Exit code 5 means no tests. An error (exit code 2 to 4) is 'cannot list' with the last lines of pytest.
  2. The digest that decides whether to ask again holds, besides file names and config, the content of all .py files when a doctest option is configured (addopts in every config file phase reads), because a new doctest changes no file name.
  3. A listed file without a unit gets one, with the import graph of a normal Python file.
  4. Tests: doctest-modules, doctest-glob with a .txt file, python_files as today, a new doctest in a known project, a collection error.
- accept: For a project with doctests pytest --collect-only and phase test-changed --all name the same files, and a new doctest is found by the next run.
- verify: cargo test --test select_python_tests --test select_python_run_tests
- verified: 2026-12-27
- commit: a4d87faa29c11b3e0dc61938751673dc952a9904
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-355-antigravity): files added: src/select/mod.rs, src/select/js.rs, src/select/js_run.rs, src/cmd/test_changed.rs — The worker hit its usage limit; the orchestrator finished the task and closed five gaps found in review
- note (2026-12-27, phase-T-355-antigravity): done — landed by phase land

### T-356 · README, CHANGELOG and version 1.11.0: no test is left out
- status: done
- owner: phase-T-356-claude
- priority: P0 · difficulty: 2 · type: docs
- milestone: T-351
- why: Release of the milestone.
- summary: The guides say how phase finds every test and what it prints when it is not sure.
- final: A release needs four files, all of them small text changes
- depends: T-353,T-355,T-367
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock
- read: src/select/rust.rs, src/select/rust_run.rs, src/select/js_run.rs, src/select/python_run.rs, src/cmd/test_changed.rs
- steps:
  1. Cargo.toml and Cargo.lock: version 1.11.0.
  2. CHANGELOG.md: a section ## 1.11.0 in the style of 1.10.0, one line per task, with GitHub #49; first a note that some projects get more units and run tests that were left out before.
  3. README.md, section Test selection: the unit table (rest unit of a library, bin, example, bench), required-features, how Vitest, Jest and pytest are asked and when, the two messages (tests outside known modules, runner cannot list). In 'Moving an existing project' add the step: compare the number of tests that ran with the old way.
- accept: The version is 1.11.0 and the README names every kind of unit and both messages.
- verify: cargo test --test next_help_tests
- verified: 2026-12-27
- commit: 35f3e9c5970de64b3cedf0d2ac0ff1ddd0053776
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-356-claude): done — README, CHANGELOG and version 1.11.0 documented; verify deferred to TEST

### T-357 · Rust doc tests: a crate without doc tests does not run them every time
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: perf
- milestone: T-345
- why: GitHub #47, smaller point: the doc unit always runs, because rustdoc cannot be traced as one unit, also for a crate without any doc test.
- summary: Looking for documentation tests is skipped when there were none and nothing changed.
- final: Skipping needs complete inputs, a miss leaves tests out
- depends: T-348
- files: src/select/rust_run.rs, src/cmd/test_changed.rs, tests/select_rust_run_tests.rs, tests/test_changed_tests.rs
- read: src/select/rust.rs, src/select/store.rs, src/select/engine.rs
- steps:
  1. rust_run.rs: the result of a doc unit says how many doc tests ran ('running N tests' of cargo test --doc, added up).
  2. When it passed with 0 tests, the pass is recorded with real inputs instead of 'always runs': every file of the workspace folder and of its local path dependencies that git lists (all kinds, also .md), the static dependencies of the unit, environment, toolchain and rust_args as for the others.
  3. It keeps running every time when phase cannot be sure: at least one doc test ran, the static dependencies are Deps::Global, a package it uses has a build script, or the number cannot be read.
  4. Tests: a crate without doc tests is skipped in the second run; a new doc test in a .rs file and in an included .md file is found; a crate with doc tests and one with build.rs run every time.
- accept: A crate whose doc unit ran 0 tests is skipped until a file of its workspace changes, and a new doc test is always found.
- verify: cargo test --test select_rust_run_tests --test test_changed_tests
- attempts: 1
- verified: 2026-12-27
- commit: 4340588d7c0d19202beeaa3872b0295a0fac9f1c
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-357-claude): done — A Rust doc unit that ran 0 doc tests is recorded with the files and folder listings of its workspace and of the local packages it uses, and is skipped until one changes. It always runs when a doc test ran, the count is unknown, deps are Global, or a local package it uses has a build script (registry crates' build scripts do not count, they cannot change local docs). phase itself has a build.rs, so its own doc unit still always runs. Tests written, not run (CODE).
- note (2026-12-27, phase): stuck — verify failed after done: a_run_with_nothing_to_run_does_not_queue_and_leaves_its_mark | test result: FAILED. 85 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 42.40s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-27, phase): done — verify passed again after give-back

### T-358 · Queue: up to four projects run together when CPU and memory allow it
- status: done
- owner: phase-T-358-claude
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-345
- why: GitHub #48: with two fixed seats three projects waited up to 8 minutes while the PC used 33 to 38 percent of the CPU and had 9 GB free. Replaces the limit of two in DEC-074.
- summary: A third and a fourth project start beside the running ones when the PC has room for all of them.
- final: Concurrency between processes and two versions of phase
- files: src/queue.rs, tests/queue_tests.rs
- read: src/load.rs, src/lock.rs, src/cmd/run.rs, src/cmd/queue.rs, DOSSIER/decisions/DEC-074-*.md
- steps:
  1. Lane::seat_names: compute, compute.2, compute.3, compute.4. Four is the upper limit. The Live lane keeps one.
  2. find_seat returns all running neighbours. The checks hold for every one of them, in today's order: alone, same repository, unreadable (Unknown), memory, measuring, CPU.
  3. Memory: free >= usual peak of the waiting run + what the running ones still need together + 2 GB. Together means the sum of their usual peaks minus the free memory that is gone since the earliest of them started, never below 0. Do not add up memory_still_needed per run: memory that a later run took would be counted for the earlier one as well. When the free memory at the start of any of them is unknown, subtract nothing. With one neighbour the result is the same as today.
  4. Measuring: every neighbour must have run for at least DEFAULT_WINDOW (15 seconds), so two waiters never start on the same reading.
  5. Recording: the new run lists all neighbours, and each neighbour gets the new one (tell_neighbour). A start that is tried again must not add a second entry for the same run (same pid and repository). HeldLane keeps a list. If one neighbour cannot be told although it still runs, the start fails as today.
  6. An older phase knows only the first two seats and must not start when the new rule would refuse. A run in seat 3 or 4 therefore keeps its ticket until it ends: an older phase waits for every earlier ticket. When all records are written it marks its ticket as running, and the new version ignores marked tickets for the order, for 'ahead of you' and in the list of waiters. Explain this in the module comment.
  7. Texts of WaitReason: NoFreeSeat 'four runs are already active', Alone 'one of the runs must run alone', SameRepository 'an active run is of the same repository'. The JSON names stay. Comments that say 'both seats' or 'the other seat' are corrected, also in surrounding().
  8. Tests with the test meter: a third and a fourth run start; the fifth waits with NoFreeSeat; too little memory for all together although it is enough for two; busy CPU; a neighbour younger than 15 seconds; an alone run waits for all and lets none in; the same repository in any seat; several waiters that ask at the same moment start one after the other in order; a run in seat 3 blocks an older waiter (a ticket and a record without the new fields); shared_with on all sides without duplicates; a killed run frees seat 3 and its ticket.
- accept: A third and a fourth run start only when CPU and memory allow all of them, --alone and baseline stay without any neighbour, nobody overtakes, and an older phase never starts beside runs that the new rule would refuse.
- verify: cargo test --test queue_tests
- verified: 2026-12-27
- commit: bc39e719c0398e4e632d2ec67f75380fb5401194
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-358-claude): done — Compute lane has four seats; checks hold for all neighbours; a run in seat 3 or 4 keeps a ticket marked is_running. Tests are written but not run (CODE). For T-360: tests/queue_run_tests.rs still expects the old text 'one of the two must run alone' in 4 places (lines 1322, 1343, 1421, 1454) and fails until it says 'one of the runs must run alone'. Also in src/cmd/run.rs the comment of take_turn_with still says 'second compute seat'. Known limit: a phase older than this version started inside a run in seat 3 or 4 does not know its parent's seat and would wait for the parent's ticket.

### T-359 · phase status names every neighbour, and the help texts fit up to four runs
- status: done
- owner: phase-T-359-claude
- priority: P1 · difficulty: 1 · type: feature
- milestone: T-345
- why: GitHub #48: phase status shows one neighbour at most.
- summary: phase status lists all projects that run beside this one.
- depends: T-358
- files: src/cmd/status.rs, src/cli.rs, tests/queue_cmd_tests.rs
- read: src/cmd/queue.rs
- steps:
  1. src/cmd/status.rs, the function that writes 'running <target> on <lane> lane': replace .find(|(other, _)| *other != seat) by a filter over all other holders, joined with ', ': 'beside A (test, ...), B (build, ...)'. Without another holder nothing is added, as today.
  2. src/cli.rs, the help of --alone in RunTestArgs: 'Wait until no other compute run is active and let no other one start while this test runs.'
  3. tests/queue_cmd_tests.rs: compute_snapshot is also tested with 3 and 4 seats: phase queue prints a line for each, --json has all in holders, and status names all neighbours.
- accept: With three other running projects phase status names all three and phase queue shows four lines.
- verify: cargo test --test queue_cmd_tests
- verified: 2026-12-27
- commit: cbfc27e544d556c92d5a0098987fe6dac6f18625
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-359-claude): done — Status names all neighbours beside a run in the compute lane; --alone help changed; queue tests cover 3 and 4 seats. Tests are not run here: the verify check runs in TEST.

### T-360 · Three real runs side by side, and a known memory need for phase test-changed
- status: done
- owner: phase-T-360-claude
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-345
- why: GitHub #48. A direct phase test-changed has no recorded memory peak, so it always counts as 4 GB and lets a third project wait without need.
- summary: Tests with real processes show that three projects share the PC and that a failure names all neighbours.
- final: Needs the right places in long test helpers
- depends: T-358
- files: src/cmd/run.rs, tests/queue_run_tests.rs
- read: src/queue.rs, src/cmd/plain_run.rs
- steps:
  1. src/cmd/run.rs, last_run_needs: for Target::TestChanged use the peak of the project's last recorded phase run test that has a selection (plain run or in a cycle) when there is none of its own. expected_ms stays as it is.
  2. tests/queue_run_tests.rs, next to the tests for two runs: three real projects run together; each one's journal has the two others in shared_with; a failed shared test names both neighbours and suggests phase run test --alone; --alone waits until all have ended; phase baseline does as well.
  3. Use the helpers of that file and reuse the fake programs; no fixed waits.
- accept: Three real projects run at the same time in a test, a failure names both neighbours, and phase test-changed uses a known peak.
- verify: cargo test --test queue_run_tests
- verified: 2026-12-27
- commit: da4f3e719fb57a8c897ce983fbb8b6062b95a3d9
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-360-claude): done — Direct test-changed takes the memory peak of the last passed test run with a selection; three-run tests added; old two-run wait texts and comments fixed. Tests written but not run (CODE); check and clippy are clean.

### T-361 · Playbooks and skill: up to four projects share the compute lane
- status: done
- owner: phase-T-361-claude
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-345
- why: GitHub #48: five guides say 'up to two projects'.
- summary: The guides for agents say how many projects can run at once.
- final: One sentence in seven files that must stay the same
- depends: T-358
- files: src/assets/orchestrator.md, src/assets/worker.md, src/assets/SKILL.md, .claude/skills/phase/SKILL.md, .agents/skills/phase/SKILL.md, tests/skill_tests.rs, tests/next_help_tests.rs
- read: src/cmd/skill.rs
- steps:
  1. In the three files in src/assets: 'up to two projects share the compute lane when the PC has room' becomes 'up to four projects share the compute lane when CPU and memory allow it'. Search for 'two projects', 'two seats' and 'second seat' and correct each place that means the compute lane; 'one project at a time in LIVE_TEST' stays. The decision number becomes the one that replaces DEC-074 (dossier show DEC-074 names it).
  2. The two installed copies .claude/skills/phase/SKILL.md and .agents/skills/phase/SKILL.md get the same text as phase skill install would write.
  3. Correct tests that check the old text.
- accept: No guide says that only two projects can share the compute lane, and the installed skill copies are the same as the source.
- verify: cargo test --test skill_tests --test next_help_tests
- verified: 2026-12-27
- commit: 9a291b04e45c25b46b9e5ad8dad3ba13396a50cc
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-361-claude): done — Playbooks, skill and both installed copies say up to four projects (DEC-083); next_help_tests checks the new text; tests not run (CODE)

### T-362 · [M51] GitHub #47, #50, #53, #54, #55, #57, #59: shared Vitest call, runners, new worktrees and task checks
- status: open
- owner: —
- type: milestone
- goal: phase test-changed runs the selected Vitest files of a project in one vitest call under the tracer, and each file still has its own result, trace and pass record, as for Flutter (DEC-078). For a project with about 100 files a run of all of them takes at most twice as long as npx vitest run, and a change of one source file selects only the test files that use it. Files in browser mode and projects with a js_runner script of their own keep one call per file.  It also has the tasks of M54: a new Python test file runs only itself (#59), a missing target folder or a new worktree selects no Rust test by itself (#55), tests for node:test and cargo's runner work (#53, #54), covered task checks do not run twice (#50), the skill file has one kind of line ending (#57). A Rust test whose built program is the same is skipped (T-403). Released as v2.0.0.
- summary: Projects with many Vitest files test them in seconds instead of minutes.
- note (2026-12-27, claude-opus-5.5): added

### T-363 · The tracer tells the processes of a shared Vitest call apart
- status: done
- owner: phase-T-363-claude
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-362
- why: GitHub #47, comment of 2026-12-26: 99 files take 15 s in one call and 3 min 14 s with one call each. Checked on 2026-12-27 with Vitest 5.1.2: with pool forks and isolation each test file has its own process, a child of the vitest process, and Vitest sets VITEST_WORKER_ID in it after the start (process.env in dist/chunks/init), so the number is not in the environment the process is started with. The same number is diagnostic().workerId of the file in a reporter.
- summary: phase knows which process ran which Vitest file.
- final: Hook change that decides which test a file belongs to
- depends: T-373
- files: tracer/windows/hook.cpp, src/select/trace.rs, src/select/trace_windows.rs, tests/select_trace_windows_tests.rs
- read: src/select/dart_run.rs, src/cmd/test_changed.rs
- steps:
  1. hook.cpp: hook SetEnvironmentVariableW. When the name is VITEST_WORKER_ID, write the line 'V <pid> <value>' once for each new value. No other variable is logged.
  2. trace_windows.rs: run_split can also be asked to split by worker number. What a process with one V line and its children observed belongs to that number; everything else is shared (the vitest process, its other children).
  3. A process with two different numbers, two processes with the same number at the same time, or a selected file without a process makes the run 'not split', with a reason, as for Flutter.
  4. The Flutter split stays as it is; both use the same SplitTrace.
  5. Tests with small traced node programs that set the variable themselves (skipped without node): two workers that read different files, a child of a worker, a worker that sets two numbers, the parent's reads are shared.
- accept: A traced program with two marked child processes gives each one's own files and the shared rest, and every unclear case is reported as not split.
- verify: cargo test --test select_trace_windows_tests
- commit: 60481df2002a532122dfe044252bc412c5c66565
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-363-claude): done — For T-364: Tracer::run_split_by_worker(command, options, log_dir) gives a SplitTrace whose files are keyed by the worker number ("1", "2"); then SplitTrace::by_test_file(&BTreeMap<test file, BTreeSet<worker number>>) puts the test files in. Pass every selected file, also one without a number (empty set), and all numbers of a file that several Vitest projects have. It is not split, with a reason, when a file has no process (threads, browser), two files share a process (no isolation) or a worker ran none of the files. run_split keeps its signature, because test_changed.rs and the fake tracer use it; the fake tracer of T-364 must add run_split_by_worker, the default is not split. NotSplit.testers is None for Vitest: which processes ran tests is not known then. Stricter than the brief: two workers with one number are never split, also one after the other, because Vitest kills its workers and the log has no end time; Vitest 5.1.2 gives no number twice in one run (read in its source). Other than for Flutter: a worker that is surely below another worker comes from a vitest call that a test made (it counts from 1 again), so it belongs only to the outer worker. A test that sets VITEST_WORKER_ID itself to another value makes the call not split. The tests, also those with Node, compile and are not run: they run in TEST.

### T-364 · Vitest files that were selected run in one call, each with its own record
- status: claimed
- owner: phase-T-364-claude
- claimed: 2026-12-27T10:53+01:00
- session: 5b98faa3-49a8-4dcf-9ff8-89639da0c105
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-362
- why: GitHub #47, comment of 2026-12-26. The vitest process reads and transforms the source files for all test files, so the tracer alone cannot say which file belongs to which test; the module graph of Vitest can. Checked on 2026-12-27: walking importedModules from the test file in viteEnvironment.moduleGraph gives the files each test really used, also one loaded with import(`../src/${n}.js`).
- summary: The selected Vitest files of a project run together, and phase still knows for each one what it depends on.
- final: Splitting reads wrongly would skip a needed test
- depends: T-363,T-365,T-398
- files: src/select/js_run.rs, src/select/mod.rs, src/select/trace.rs, src/assets/vitest-reporter.mjs, src/cmd/test_changed.rs, tests/select_js_run_batch_tests.rs, tests/test_changed_vitest_batch_tests.rs
- read: src/select/dart_run.rs, src/select/trace.rs, src/select/mod.rs, src/select/js.rs
- steps:
  1. src/assets/vitest-reporter.mjs, embedded like the playbooks and written to the report folder of the call: at the end of the run it writes for each test module its file, workerId, the pool, isolate, and the files of its module graph (from viteEnvironment.moduleGraph, all importedModules, with cycles). It adds nothing to the output and never fails the run.
  2. js_run.rs: shared_commands and shared_results for Vitest, with --reporter=json and this reporter. A long list of files is split into several calls below the limit of cmd.exe. Jest keeps one call per file.
  3. Who gets what: observations of a worker process belong to its test file. Of the shared process, a file of the repository that is in the module graph of at least one test file belongs to exactly those test files; every other observation (config, setup files, node_modules, listed folders, missing paths) belongs to every file of the call. All files of a test's module graph are inputs of it even when the tracer saw no read, because Vitest may use a cached transform.
  4. Who shares a call is judged per file, not per project: files that Vitest runs in browser mode, in a pool other than forks or without isolation keep one call per file, the others of the same project share one (a project of 813 files has 491 in browser mode, comment in GitHub #47). The reason is printed once. The same when the reporter's file is missing or a file has no module graph. phase never changes the pool of the project.
  5. A file that fails in the shared call runs again alone; a file marked serial never joins one (as for Flutter). Vitest calls of one project never run at the same time.
  6. Tests with a fake vitest and the fake tracer: split, a shared source file, a file only one test uses, a config change, threads, no reporter file, a failing file, a long list. One #[ignore] test with a real Vitest project (npm install): all files in one call, a change of one source selects only its tests, a second --dry-run selects nothing.
- accept: With a real Vitest project all selected files run in one call, a changed source selects exactly the tests that use it, and whenever the call cannot be split each file runs alone as before.
- verify: cargo test --test 'select_js_run_*' --test test_changed_vitest_batch_tests
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-364-claude): Paused on 2026-12-27 at the coordinator's request, claim kept. Done: only reading (js_run.rs, dart_run.rs, trace.rs, mod.rs, trace_windows.rs, test_changed.rs and the tests). No code is written and there is no commit; branch reynanTandoyo/t-364 is clean at 60481df. Missing: all six steps. Found while reading: (1) src/select/mod.rs is not in the file list but must change: registry() builds JsRunner::new(js_runner) and never passes config.vitest_batch(), so vitest_batch = false would have no effect. (2) test_changed.rs: run_batch_job calls run_split for every job; a shared Vitest call needs run_split_by_worker and then by_test_file with the worker numbers from the reporter. (3) trace_files divides only .dart sources; Vitest needs its own rule by module graph, and NotSplit.testers is None there. (4) PoolQueue keeps only Dart calls of one project apart (dart_project); Vitest calls need the same. (5) A call that is not split gives every file everything today; for Vitest the brief wants one call per file instead. (6) The fake tracer in tests/test_changed_tests.rs needs run_split_by_worker and must write the reporter's file. If that file is split, the files and verify lines of T-364 need the new names.
- note (2026-12-27, claude-opus-5.5): forced release (owner was phase-T-364-claude)

### T-365 · [test_select] vitest_batch switches the shared Vitest call off
- status: done
- owner: phase-T-365-claude
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-362
- why: As dart_batch for Flutter (DEC-078): a way out when a project's tests disturb each other in one call.
- summary: A project can go back to one Vitest start per file.
- final: Five files with one small key
- files: src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs
- read: src/select/dart_run.rs
- steps:
  1. config.rs: vitest_batch next to dart_batch, with an accessor. Without the key it is on, but off when js_runner is set: a script of the project may expect exactly one file per call (comment in GitHub #47 of 2026-12-27). An explicit true or false always counts.
  2. accepted.rs: a change is classified as the one of dart_batch.
  3. cmd/init.rs: the commented line next to dart_batch.
  4. Tests next to those of dart_batch, also with js_runner.
- accept: vitest_batch is on by default, off by default with a js_runner, and an explicit value wins.
- verify: cargo test --test config_tests --test accepted_tests --test init_tests
- commit: 9ae6ebff1c89d8192689d1b5b09f2e7cb25b7750
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-365-claude): done — vitest_batch added: unset is on, off with js_runner; explicit value counts; accepted change is Neutral. cargo check and clippy clean; tests deferred to TEST.

### T-366 · README, CHANGELOG and version 2.0.0: shared Vitest call, runners and task checks
- status: open
- owner: —
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-362
- why: Release of the milestone.
- summary: The guides explain the shared Vitest call.
- final: A release needs four files, all of them small text changes
- depends: T-364,T-375,T-376,T-386,T-387,T-388,T-389,T-403
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md
- read: src/select/js_run.rs, src/assets/vitest-reporter.mjs
- steps:
  1. Cargo.toml and Cargo.lock: version 2.0.0.
  2. CHANGELOG.md: a section ## 2.0.0 in the style of 1.14.0, with GitHub #47. Say that vitest_batch = false switches the shared call off and that a project with its own js_runner keeps one call per file.
  3. README.md, Test selection: the shared Vitest call next to the Flutter part: which input belongs to which file, when files run alone (threads, no isolation, browser mode, js_runner), vitest_batch in the config table and the example.
  4. CHANGELOG.md: the same section ## 2.0.0, one line per task, with GitHub #50, #53, #55, #59, #54 and #57. Also the changes since 1.14.0 that have no task here: git show aaf914c, ab908bc and the T-402 commits after them (fewer starts of git, cargo and PowerShell files that are no inputs, when the tracer is tried again), and T-403.
  5. README.md: what a new Python test file selects, build outputs of cargo are judged by their sources, covered checks without a script, node:test files, the runner and the [env] table of the cargo config. orchestrator.md: the sentence about test_cmd and covered checks.
- accept: The version is 2.0.0, the README says when Vitest files share a call and explains each other point.
- verify: cargo test --test next_help_tests
- note (2026-12-27, claude-opus-5.5): added

### T-367 · Rust: a source file that no target reaches counts for every unit without a trace
- status: done
- owner: phase-T-367-claude
- priority: P0 · difficulty: 2 · type: bug
- milestone: T-351
- why: Review of T-353: a module that a macro declares is in no unit's import graph. After the first pass the trace knows it, but a unit without history is judged by its static inputs only, so a change in such a file selects no program, example, bench or integration test and the run says nothing.
- summary: A change in a Rust file that phase cannot place runs every test unit that has no history yet.
- final: Needs the rules of cargo packages
- depends: T-353
- files: src/select/rust.rs, tests/select_rust_tests.rs
- read: src/select/engine.rs, src/select/mod.rs
- steps:
  1. rust.rs, analyze_workspace: after all targets are walked, collect every .rs file of the FileUniverse that lies in the folder of a workspace member and is in no TargetGraph (files, included files), is no target's src_path in cargo metadata (also of targets that get no unit), and belongs to no other Cargo package (a deeper folder with its own Cargo.toml). Add them to the project's global_files. engine.rs needs no change: global_files count only for units without a trace (no_history_reason, project_inputs), traced_inputs ignores them.
  2. has_required_features: a required feature written as dep/feature cannot be judged from the package's own feature table. Treat it as switched on, so the target gets a unit and cargo itself reports when it is off, instead of leaving the target out silently. Say so in the comment.
  3. Module comment at the top of rust.rs: one sentence about these files.
  4. Tests in select_rust_tests.rs: a file declared by a macro in a library and in a program is in global_files; a normal module, a plain example, the file of a target whose required features are off and a file of a nested package are not; a bin with required-features = ["dep/feat"] gets a unit.
- accept: In a repository without history a change in a file that only a macro names selects the units of that package, and a change in a file that phase can place selects no more than before.
- verify: cargo test --test select_rust_tests
- verified: 2026-12-27
- commit: ae1eba4fd7493fc9712690bf43ae1a2209093e97
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-367-claude): done — Unreached .rs files of member packages are global_files; dep/feature required-features count as on. Static checks clean; tests written, not run (CODE).

### T-368 · phase test-changed with nothing to run does not wait in the queue
- status: done
- owner: phase
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-345
- why: GitHub #56: with nothing changed the queue took 12 minutes and the run 10 seconds. run_with_runners takes its turn before it selects.
- summary: A check that finds nothing to test ends at once, also when other projects are busy.
- final: The selection must stay right after the wait
- depends: T-357
- files: src/cmd/test_changed.rs, tests/test_changed_tests.rs, tests/queue_run_tests.rs
- read: src/queue.rs, src/cmd/run.rs
- steps:
  1. run_with_runners: build the plan before the turn, without asking a runner (Asking::Never). When no unit is selected, no list of test files is out of date and neither --all nor --audit was given, report and leave the mark as today without taking a turn.
  2. Otherwise take the turn. After it, read state and config again as today and build the plan again; reuse the first plan only when HEAD, the file universe, config, state and the pass store file are the same, so a long selection is not done twice.
  3. Tests with a second project that holds the queue: nothing to run ends without waiting and still writes the mark for phase run test; a selected unit waits; a file changed during the wait is seen; an outdated list of test files waits.
- accept: With a busy queue a run without changes ends at once, and every run that starts a test or a runner still takes its turn.
- verify: cargo test --test test_changed_tests
- attempts: 1
- verified: 2026-12-27
- commit: 16240d51cbdcfab4f30b599512f6ff7642bab07f
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-368-claude): files added: tests/queue_run_tests.rs — a run with nothing to run no longer queues, so the --no-wait test needs --all; the orchestrator agreed
- note (2026-12-27, phase-T-368-claude): done — test-changed selects before its turn; nothing selected and all test lists current: no wait, mark still written. --all and --audit always queue. After a real wait it always selects again (files git does not list may have changed); the first plan is reused only without a wait. queue_run_tests uses --all for the --no-wait case. Tests written, not run (CODE).
- note (2026-12-27, phase): stuck — verify failed after done: a_run_with_nothing_to_run_does_not_queue_and_leaves_its_mark | test result: FAILED. 85 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 43.00s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-27, phase): done — verify passed again after give-back

### T-369 · [M52] GitHub #52, #59, #60, #61, #63, #65, #66: a change reruns only the tests it can affect
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: After one full run a small change selects only the tests that really use the changed file: one Flutter test file for a change in it, also in a call with a reused process id (#61); one pytest file and those that read it (#59); a test that ends a program at once is skipped when nothing changed (#63). Tests are run one at a time only when they really disturb each other, and the run names the file (#52, #60). Installing a program into a PATH folder selects no test (#65), and one unit that cannot be started does not end the run (#66). phase test-changed --audit reports 0 missed. Released as v1.14.0, after M53.
- summary: Much fewer tests run after a small change, and they run side by side.
- commit: ebe5392
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): done — GitHub #52, #60, #61, #63, #65 and #66 fixed and the first part of #59, released as v1.14.0. A change selects only the tests it can affect, and tests run one at a time only when they really disturb each other. Also fixed: a changed input of a Rust build script or a changed .cargo/config.toml left its tests out.

### T-370 · The tracer tells two processes with the same id apart
- status: done
- owner: phase-T-370-claude
- priority: P0 · difficulty: 4 · type: bug
- milestone: T-369
- why: GitHub #61: Windows gives a process id away again soon after its process ended. One reuse in a call of several minutes makes testers() refuse the split, so all 161 Flutter files depend on everything the call read. It happened in every full run of that project.
- summary: A run of many Flutter files is always split per file, also when Windows uses a process id twice.
- final: Tracer change that decides which test a file belongs to
- depends: T-349
- files: tracer/windows/hook.cpp, tracer/windows/launch.cpp, src/select/trace_windows.rs, tests/select_trace_windows_tests.rs
- read: src/select/dart_run.rs
- steps:
  1. hook.cpp: the P line gets the creation time of the process and of its parent when it can be read (GetProcessTimes), the C line the creation time of the child, taken from the handle it already has. launch.cpp: the J line too, when it can open the process.
  2. trace_windows.rs: a process is the pair of id and creation time. Logs of two processes with the same id are in one file one after another, each behind its own P line, so what they read is already apart: keep one log per P line instead of one per id.
  3. The parent of a process is the process with the parent's id that was created last before it. Children, starters, helpers, T, E and J lines are matched the same way.
  4. reused_pids stays only for a case that is still unclear (a line without a time that fits two processes); only the test files that this touches get the shared fallback, not the whole call.
  5. Old logs do not matter: logs are read right after the run by the same version.
  6. Tests: made-up logs with an id used by two testers, by a tester and a tool, by a tool of two testers, and a parent id used twice; a real traced program that starts many short processes.
- accept: A log in which an id is used twice is split per test file with the right files for each, and only a truly unclear process is shared.
- verify: cargo test --test select_trace_windows_tests
- verified: 2026-12-27
- commit: 2978d6007b3f98afce21b52a18633843add53483
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-370-claude): done — The hook and the launcher write a process as <pid>@<creation time>; the parser keeps one log per P line and matches C, J and H lines and parents by both. A reused ID no longer stops the split of a flutter test call; a process that stays unclear (no creation time) goes only to the test files it can belong to. Measured with 3 probes: Windows reports each process of a job once, also in a nested job; every reader sees the same creation time; 66 IDs came back among about 900 starts in 6 s. Also new: a lost process whose ID a traced one got is now named exactly, and the launcher lists every process with a reused ID. API change in trace_windows.rs: log, test file, end marker and parents are fields of TracedProcess (process_logs, tester_files, ended, child_images and job_pids are gone). The new tests are written and compile, not run: they run in TEST.

### T-371 · Cargo's file .rustc_info.json is no input of a test
- status: done
- owner: phase-T-371-claude
- priority: P0 · difficulty: 1 · type: bug
- milestone: T-369
- why: Comment in GitHub #61: cargo clippy rewrites target/.rustc_info.json, which holds only the answers of rustc -vV. The toolchain is part of the digest already, but every unit that saw the file runs again.
- summary: Running clippy before the tests no longer makes them run again.
- files: src/select/trace.rs, tests/select_trace_tests.rs
- steps:
  1. trace.rs, where the normalizer drops paths that are no inputs: drop a file named .rustc_info.json whose folder also holds CACHEDIR.TAG, as every cargo target folder does. Listing that folder leaves the name out as well.
  2. Tests: the file in a target folder is dropped, a file of the same name in a folder without CACHEDIR.TAG stays.
- accept: A changed target/.rustc_info.json selects no unit.
- verify: cargo test --test select_trace_tests
- verified: 2026-12-27
- commit: 902762254dc9357c42978d15409f4a7b05e4e582
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-371-claude): done — Normalizer drops cargo .rustc_info.json in a folder with CACHEDIR.TAG; listing leaves it out; 6 tests added in tests/select_trace_tests.rs; cargo check, clippy -D warnings and fmt clean, tests run in TEST

### T-372 · A Flutter call that cannot be split still uses the import graph
- status: done
- owner: phase-T-372-claude
- priority: P1 · difficulty: 2 · type: bug
- milestone: T-369
- why: GitHub #61, way 4: when a call cannot be split, every file gets every Dart source the call read, although the import graph is exact for them.
- summary: Even in the fallback a changed Dart file selects only the tests that import it.
- final: Same rule as T-339 at a second place
- depends: T-368
- files: src/cmd/test_changed.rs, tests/test_changed_tests.rs
- read: src/select/dart.rs, src/select/dart_run.rs
- steps:
  1. test_changed.rs, where a call that was not split gives each file everything: leave out Dart sources that only other tests of the package import, with the same function as for the shared part of a split call (T-339).
  2. The warning stays, and says that the Dart sources were still divided by imports.
  3. Tests with the fake tracer: not split, a source of one test selects only that test, a data file selects all.
- accept: After a call that was not split a changed test file selects only itself.
- verify: cargo test --test test_changed_tests
- verified: 2026-12-27
- commit: 9f960e8e1999513e87700e0bde23be3c46f61c25
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-372-claude): done — A call that cannot be split now leaves out Dart sources only other tests import; warning says so; tests updated (not run yet, TEST phase)

### T-373 · A program that is ended before it began does not make its test run always
- status: done
- owner: phase-T-373-claude
- priority: P1 · difficulty: 4 · type: bug
- milestone: T-369
- why: GitHub #63: a test starts a program and ends it after 0.001 s. The tracer DLL never ran in it, so there is a C and a J line but no P line, and the trace counts as incomplete.
- summary: Tests of time limits and cancel buttons can be skipped when nothing changed.
- final: Tracer change that must not hide an unwatched program
- depends: T-370
- files: tracer/windows/hook.cpp, tracer/windows/launch.cpp, src/select/trace_windows.rs, tests/select_trace_windows_tests.rs
- steps:
  1. hook.cpp: the C line says whether the DLL and the settings were put into the child, and names its program file.
  2. trace_windows.rs: a child with that mark and without a P line was ended before its first own instruction. It observed its program file and nothing else; the trace stays complete.
  3. Today a log that cannot be written is deleted, which also leaves a process without a P line. That must stay untraceable and must not depend on the disk: the DLL sets a named event of the launcher when it cannot open or write its log, and the launcher then ends with a reason line or its own exit code.
  4. A child without the mark, or one that Windows started another way, stays untraceable as today.
  5. Tests: a traced python process that starts a program suspended and ends it, and one with timeout=0.001 in a loop; a child whose log cannot be written; a child without the DLL (Git Bash case) stays untraceable.
- accept: A test that starts a program and ends it at once is traceable, and a program that really ran without the tracer is not.
- verify: cargo test --test select_trace_windows_tests
- verified: 2026-12-27
- commit: 209be712bba5e9843e1e222a2c7a1a77b895bb15
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-373-claude): done — The C line says 'ready' when the child has the tracer DLL and its settings, and the J line has the exit code. A ready child without a P line that the launcher saw end counts as ended before it began: only its program file is recorded, for the process that started it. Stricter than the brief: it stays untraceable when it still runs at the end, when the exit code is unknown, or when it is a Windows error 0xCxxxxxxx (a program whose own DLL is missing also leaves no P line). Other than the brief: the event has no name; each process gets an open handle with its settings, so a sandboxed process can report too. A lost log is no longer deleted; the launcher adds a reason, or ends with its own exit code 0x50485452 when launch.log cannot be written. Probe (1 of 5 used, 1 left): 702 programs ended after 1 ms, also beside 32 busy ones, and the launcher read every exit code. The settings have a new GUID, so an older phase that traces these tests does not mix with them. The new tests compile and are not run: they run in TEST.

### T-374 · pytest looks only at the test files it was asked to run
- status: done
- owner: phase-T-374-claude
- priority: P0 · difficulty: 3 · type: bug
- milestone: T-369
- why: GitHub #59: to run one file pytest looks at the attributes of every file next to it and in the main folder. The tracer cannot tell this from reading, so a change in one of 106 test files or in README.md or TODO.md selected 103 to 105 of them.
- summary: A changed test file or a changed README no longer runs all Python tests.
- final: Changes how every pytest run starts
- files: src/select/python_run.rs, src/assets/phase_pytest.py, tests/select_python_run_tests.rs
- read: src/select/python.rs, src/cmd/test_changed.rs
- steps:
  1. src/assets/phase_pytest.py: a small plugin with a pytest_ignore_collect hook (tryfirst). When files are named on the command line, it ignores every path that is none of them and no folder above one of them, before pytest asks for its attributes. conftest.py files are still loaded by pytest itself.
  2. python_run.rs: write the plugin to the report folder and load it with -p in the traced runs of one file and in the shared runs, with its folder at the front of PYTHONPATH. The plugin takes its folder out of sys.path and PYTHONPATH again when it is loaded, so tests and their programs see the environment they had. Not used for the question for the test files.
  3. pytest that cannot load it (very old, or -p not allowed) runs as before.
  4. Tests: the command, the environment a test sees, and one with a real pytest: next to the named file a second one and a README, both not in the trace; a conftest.py that is; a test that opens its neighbour still has it as input.
- accept: With a flat tests folder a change in one test file selects it and the tests that really read it, and a change in README.md or TODO.md selects no Python test that does not read it.
- verify: cargo test --test select_python_run_tests
- verified: 2026-12-27
- commit: 1ea9fb7bf79fbf4c13e55dbb654155045c0a1ba6
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-374-claude): done — Runs of named test files load a small pytest plugin that ignores the files next to them; tests not run yet (CODE)

### T-375 · A new Python test file selects only itself
- status: claimed
- owner: phase-T-375-claude
- claimed: 2026-12-27T10:54+01:00
- session: 442f767d-d4d8-4a59-b1f6-d3d9df4dcc51
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-362
- why: GitHub #59, second part: pytest and the import system list the tests folder, so a new test file changes the list for every Python unit and all of them run.
- summary: Adding a Python test file runs that file, not all of them.
- final: Leaving a name out must not skip a needed test
- depends: T-374,T-372
- files: src/select/python.rs, src/cmd/test_changed.rs, tests/select_python_new_file_tests.rs, tests/test_changed_new_file_tests.rs
- read: src/select/trace.rs, src/select/engine.rs, src/select/trace_windows.rs
- steps:
  1. python.rs: for each unit a flag that says whether its own code could look into a folder: one of the words listdir, scandir, iterdir, glob, rglob, walk, fwalk, iter_modules or walk_packages in the test file, its conftest.py chain or a repository file it imports, or an import that cannot be resolved.
  2. test_changed.rs, when the trace of a Python unit without that flag is recorded: a folder on the way from the project folder to the test file that only the pytest process itself listed gets a digest without the names of other test files (files that have a unit of their own). A folder that a started program listed (ruff, for example) keeps every name.
  3. The digest says which kind it is, so a record of the old kind is not mixed up.
  4. Tests: a new test file selects itself only; a test that globs its folder, one whose conftest.py does, and one that starts a program that lists the folder run again; a new conftest.py or a new normal module still selects all.
  5. The same for clashes: when a test creates a file or folder in a folder that only the pytest process of another unit listed, and that unit has no flag, the two do not disturb each other (detect_clashes, ClashKind::Listed). Seen on 2026-12-27: one test that makes the folder out/ in the project folder marked all 10 Python units to run one at a time. A unit with the flag, and a listing by a started program, still clash. Test both.
- accept: A new test file selects itself and only the tests that could see it, and --audit misses none.
- verify: cargo test --test 'select_python_*' --test test_changed_new_file_tests
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-375-claude): forced claim (files held by T-364)

### T-376 · A missing target folder does not select every Rust test
- status: open
- owner: —
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-362
- why: GitHub #55: after cargo clean, after a phase finish that cleans, and in every new worktree all 203 Rust units run, because their test program and the programs they start are compared as files. The README promises that every worktree profits from a pass.
- summary: After cleaning the build folder, or in a new worktree, only the tests of changed code run.
- final: Wrong inputs here would skip needed tests
- depends: T-375,T-399
- files: src/select/rust_run.rs, src/select/trace.rs, src/cmd/test_changed.rs, tests/select_rust_run_no_target_tests.rs, tests/test_changed_no_target_tests.rs
- read: src/select/engine.rs, src/select/store.rs
- steps:
  1. rust_run.rs: every program that cargo built in this run is known with its compile inputs (dep-info), manifest and lock file, not only the test programs.
  2. When the trace of a Rust unit is recorded, a path in the target folder that cargo made (reported artifacts with their .d, .pdb, .rlib, .dll and hard links, and the out folder of a build script) is no input by content. Instead the unit gets the compile inputs of each program and library of the workspace that it opened. For the out folder it gets the inputs of the build script: its sources and what its rerun-if lines name; without rerun-if lines every file of the package.
  3. Any other file in the target folder (a test's own data) stays an input as it is.
  4. A program that cargo did not report in this run keeps today's comparison.
  5. The same for units of other stacks that load a Rust library of the repository (Flutter with FFI): only when cargo metadata shows that the file is an artifact of a workspace target and its dep-info can be read, else as today.
  6. Tests: all pass, target removed, nothing is selected; the source of a started program changed, the tests that start it are selected; a build script input changed; a test that reads its own file in target; a new worktree of the same commit selects nothing.
- accept: A dry run without target/ selects what it selects with it, and a change in the source of a started program still selects its tests.
- verify: cargo test --test 'select_rust_run_*' --test test_changed_no_target_tests
- note (2026-12-27, claude-opus-5.5): added

### T-377 · [test_select] shared_files names files that tests may write at the same time
- status: done
- owner: phase-T-377-claude
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-369
- why: GitHub #52: every headless Chrome writes the same files of the graphics driver and a log. phase takes that for tests that disturb each other and runs them one at a time.
- summary: The owner can name files that do not matter when tests share them.
- final: Six files with one small key
- files: src/config.rs, src/accepted.rs, src/cmd/init.rs, tests/config_tests.rs, tests/accepted_tests.rs, tests/init_tests.rs
- steps:
  1. config.rs: shared_files, a list of patterns, default empty, next to ignore. A pattern matches a path of the repository as ignore does; one that starts with a drive letter or with %VAR% matches an absolute path without regard to case. Empty entries are refused.
  2. accepted.rs: adding an entry counts as loosening, as for ignore; removing one is neutral.
  3. cmd/init.rs: the commented line next to ignore.
  4. Tests next to those of ignore.
- accept: The key is read, checked and classified, and phase init shows it.
- verify: cargo test --test config_tests --test accepted_tests --test init_tests
- verified: 2026-12-27
- commit: 7b7e03c392a7815f81340e6600bb8f3d4b20a7fa
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-377-claude): done — shared_files added to config, accepted classification, init comment and tests; public matcher config::is_shared_file for T-378

### T-378 · Tests run one at a time only when they really disturb each other, and the run says why
- status: done
- owner: phase-T-378-claude
- priority: P0 · difficulty: 3 · type: bug
- milestone: T-369
- why: GitHub #52 and #60: uv writes .venv/.lock at every start and Chrome writes files outside the repository, so 106 Python and 9 of 10 browser units were run one at a time for good, without a word. Hours instead of minutes.
- summary: Tests run side by side again, and when some cannot, phase names the file.
- final: Clash rules protect results
- depends: T-377,T-372
- files: src/cmd/test_changed.rs, src/select/store.rs, tests/test_changed_tests.rs
- read: src/select/trace.rs, src/config.rs
- steps:
  1. detect_clashes leaves out: paths that match [test_select] ignore or shared_files; the lock file of a Python environment (.lock in a folder with pyvenv.cfg); C:/ProgramData/NVIDIA Corporation/Drs and debug.log in a ms-playwright browser folder. The last two are a named list in one place with the reason.
  2. detect_clashes returns for each unit the path and the kind of clash; the store keeps the path with the serial mark (old marks without a path stay readable).
  3. When units are marked: one line per path, 'warning: 9 units run one at a time from now on: they all write <path>', with the hint to shared_files. --dry-run and --json name the path of a unit that is marked.
  4. A mark is judged again when its path is no clash any more under these rules, so projects heal without a full run; marks without a path are tried in parallel once.
  5. Tests: each left-out kind, two units that really write one file are still marked and named, an old mark, a mark whose path is now in shared_files.
- accept: A uv project and a browser test project run side by side after the first run, two units that write the same file are still kept apart, and the run names the file.
- verify: cargo test --test test_changed_tests
- verified: 2026-12-27
- commit: d32c6790b92836c765c60d950ef4beff88116933
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-378-claude): done — Clashes leave out ignore, shared_files (repository and absolute patterns), the .lock of a Python environment and the named list HARMLESS_FILES. Serial marks keep path and kind (new field serial_causes in passes.json); one warning per path; --dry-run and --json (one_at_a_time) name it. Marks whose path is harmless now, and old marks without a path, are lifted when the unit next runs. A unit that failed beside others keeps its mark with its own cause, no path. Tests written, not run yet (TEST phase).

### T-379 · README, CHANGELOG and version 1.14.0: a change reruns only what it can affect
- status: done
- owner: phase-T-379-claude
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-369
- why: Release of the milestone.
- summary: The guides explain what counts as an input and how to share files.
- final: A release needs four files, all of them small text changes
- depends: T-373,T-394,T-399
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock
- steps:
  1. Cargo.toml and Cargo.lock: version 1.14.0.
  2. CHANGELOG.md: a section ## 1.14.0 in the style of 1.13.0, one line per task, with GitHub #52, #59, #60, #61, #63, #65, #66. First a note that every traced unit whose record has the old form runs once.
  3. README.md, Test selection: the pytest plugin, programs ended at once, reused process ids, shared_files with an example, the new message about units that run one at a time, a search through PATH counts only the names it asked for, a unit that cannot be started.
  4. CHANGELOG.md also names T-397: a Dart file that a test reads while it runs stays an input after a Flutter call that could not be split, and in every run of dart test (this second part was wrong since 1.9.0, so a test could be skipped although such a file had changed).
  5. CHANGELOG.md and README.md also name T-399: a file or folder that a local build script names with rerun-if-changed (every file of the package when it names none) is an input of the Rust tests built with it. Before, such a change selected no test. Rust units with a build script run once after the update.
- accept: The version is 1.14.0 and the README explains each new rule.
- verify: cargo test --test next_help_tests
- verified: 2026-12-27
- commit: 562f32b9deefff5bfb8deb8c6429b1e105f62d35
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-379-claude): done — Version 1.14.0, CHANGELOG section and README Test selection updated; docs only, nothing built or tested

### T-380 · [M53] GitHub #51 and #62: choosing the tests takes seconds, also with a long history
- status: done
- owner: claude-opus-5.5
- type: milestone
- goal: In a project of about 300 test units with full history and nothing changed, phase test-changed --dry-run takes less than 5 seconds (43 to 55 before), and the pass store stays small: each path is stored once, and finished tests are added without writing the whole file again. Starting phase from a script or by hand in the same shell makes no difference. Apart from that the selection is the same as before. Released as v1.13.0, after M49.
- summary: phase itself no longer costs a minute per test run.
- commit: 01ca8e8
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): done — GitHub #51 and #62 fixed, released as v1.13.0. The pass history stores each path once and finished tests are added without writing the whole file again; paths that ignore matches are not stored; every path is looked up once per run. Starting phase from a script or by hand in the same shell makes no difference any more.

### T-381 · The state of each file is looked up once per run
- status: done
- owner: phase-T-381-claude
- priority: P0 · difficulty: 3 · type: feature
- milestone: T-380
- why: GitHub #62: choosing the tests takes 50 s. For every unit the length and time of the same thousands of files outside git are read again; only the content hash is remembered.
- summary: Choosing the tests becomes many times faster.
- final: Selection code, measured before and after
- files: src/select/trace.rs, src/select/engine.rs, tests/select_trace_tests.rs, tests/select_engine_tests.rs
- read: src/cmd/test_changed.rs, src/select/store.rs
- steps:
  1. Measure first where the time goes, with phase run probe on a made-up store of 300 units that share 6000 paths; write the numbers into the task note.
  2. trace.rs, DigestContext: remember for the run what fs::metadata said about a path (file with length and time, folder, missing, unreadable) and each folder listing, next to the content hash. The context lives for one selection or one recording, during which phase starts nothing.
  3. engine.rs: collect the distinct paths of all records first and look them up on several threads (at most the number of cores minus one), then judge the units from memory. Compare a pair of path and recorded digest only once.
  4. Recording after a run makes a new context, as today.
  5. Tests: same selection as before on the existing cases, one lookup per path (counted), a changed, a missing and a new file.
- accept: With 300 units that share 6000 paths the selection takes less than 3 s and is the same as before.
- verify: cargo test --test select_trace_tests --test select_engine_tests
- verified: 2026-12-27
- commit: b5ad80afe5bebac388e4e0a2c5e8c52bd5f0d087
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-381-claude): Probe before the change (release, 300 units sharing 6000 files + 100 listed folders outside git, store 404 MB): select 33.1 s and 32.8 s; store load 0.72 s, save 1.9 s; fs::metadata of all distinct paths on 1 thread 0.14 s, digest_matches for one unit 0.145 s. So nearly all the time is 1.8 million repeated metadata lookups.
- note (2026-12-27, phase-T-381-claude): Probe after the change (same store): select 0.79 s and 0.63 s (33 s before), still 300 skipped. Store load stays at 0.72 s.
- note (2026-12-27, phase-T-381-claude): done — Each path outside git is looked up once per selection, on several threads: 300 units sharing 6000 paths select in 0.6-0.8 s instead of 33 s; tests written, not run in CODE

### T-382 · The pass store keeps each path once and grows by adding
- status: done
- owner: phase-T-382-claude
- priority: P0 · difficulty: 4 · type: feature
- milestone: T-380
- why: GitHub #51: 10 test files with browsers gave 15 MB, 2135 units would give about 1 GB. Every path is stored in full for each unit, and the whole file is read and written again every 2 seconds. Measured later in the issue: 2079 units gave 1186 MB, and saving waited up to 3 minutes. With 1.11.0 a second full run there is impossible: 3 to 4 files a minute instead of 39, because each save handles 1.24 GB for 17 s. v1.12.0 already saves less often (pause_after_save) and without indentation.
- summary: The history of a large project stays small, and saving it no longer slows the run.
- final: File format that must survive a crash and two writers
- depends: T-381
- files: src/select/store.rs, src/select/trace.rs, tests/select_store_tests.rs, tests/select_engine_tests.rs, src/cmd/test_changed.rs
- read: src/atomic.rs, src/lock.rs, src/select/engine.rs
- steps:
  1. New format with a new STORE_VERSION: one table of paths, one of digests, and units that refer to them by number; units with the same set of observations share it. Compact JSON.
  2. A file of the old version is read and written in the new form, so no project runs everything again because of the update.
  3. During a run finished units are added to a second file next to it, one line per change; load reads both. The main file is written at the end of a run and when the second file is larger than a quarter of it. A half-written last line is ignored.
  4. Two runs in two worktrees at the same time keep each other's records, as save promises today: both files are changed only under a lock of their own.
  5. Paths and digests that no unit uses are dropped when the main file is written.
  6. Tests: old file read, both files, a cut last line, two writers, and one that writes 500 units with 6000 shared paths and limits the size and the number of full rewrites.
- accept: 500 units with 6000 shared paths need less than 10 MB and at most three full rewrites in a run, and a stopped run keeps the passes it had.
- verify: cargo test --test select_store_tests
- verified: 2026-12-27
- commit: 2c7bc6026597caaa89515e7fbc2565f3c52070c4
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-382-claude): files added: tests/select_engine_tests.rs, src/cmd/test_changed.rs — Coordinator allowed both: the version checks in the engine tests, and the saves during a run call add
- note (2026-12-27, phase-T-382-claude): done — passes.json keeps each path and digest once, units refer to them by number; a run appends its changes to passes.added.jsonl and writes the main file at its end or when the second file passes a quarter of it; version 3 files are still read; tests written, not run in CODE

### T-383 · Files that ignore leaves out are not stored
- status: done
- owner: phase-T-383-claude
- priority: P1 · difficulty: 3 · type: feature
- milestone: T-380
- why: GitHub #51: 85 % of the stored paths lie in node_modules, also when [test_select] ignore names it. They are written, read and then skipped.
- summary: Ignored files no longer fill the history.
- final: A removed entry must run the tests again
- depends: T-382
- files: src/select/store.rs, src/cmd/test_changed.rs, src/select/engine.rs, tests/select_store_tests.rs, tests/test_changed_tests.rs
- steps:
  1. A record gets the list of ignore entries that left something out of it, and its observations without these paths.
  2. engine.rs: when one of these entries is no longer in ignore, the unit runs again with the reason 'ignore no longer has <entry>'. A new entry needs no run.
  3. test_changed.rs: --explain says for an ignored path that ignore leaves it out.
  4. Tests: nothing stored for an ignored folder, entry removed, entry added, --explain.
- accept: An ignored folder adds nothing to the store, and removing the entry runs the units that had left it out.
- verify: cargo test --test select_store_tests --test test_changed_tests
- verified: 2026-12-27
- commit: edf7aa9e312f1598649816651c0555c5fca4dc55
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-383-claude): done — a traced record drops observations that [test_select] ignore matches and keeps the matching entries; a removed entry selects the unit with 'ignore no longer has <entry>'; --explain names the entry; tests written, not run in CODE

### T-384 · README, CHANGELOG and version 1.13.0: fast choice of the tests
- status: done
- owner: phase-T-384-claude
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-380
- why: Release of the milestone.
- summary: The guides describe the new history files.
- final: A release needs four files, all of them small text changes
- depends: T-383,T-396
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock
- steps:
  1. Cargo.toml and Cargo.lock: version 1.13.0.
  2. CHANGELOG.md: a section ## 1.13.0 in the style of 1.12.0, with GitHub #51 and #62 and the measured times, and one line for T-396 (the shell that starts phase).
  3. README.md, Test selection: the two files of the pass store, that ignored files are not stored, and what removing an ignore entry does.
- accept: The version is 1.13.0 and the README describes the store as it is.
- verify: cargo test --test next_help_tests
- verified: 2026-12-27
- commit: 92f61742113dc0aa6b63b0c0780e1e3fd34cd792
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-384-claude): done — Version 1.13.0, CHANGELOG section for #51/#62/T-396, README pass store and ignore text; verify check deferred to TEST

### T-385 · [M54] GitHub #50, #53, #54, #55, #57, #59: test runners, task checks and new worktrees
- status: dropped
- owner: —
- type: milestone
- goal: Task checks whose tests just ran are not run again (#50). Test files for the test runner of Node run with it (#53). A runner set in the cargo config is used under the tracer as well (#54), and the skill file has one kind of line ending (#57). A new Python test file selects itself and the tests that look through folders (#59), and no Rust unit runs only because target/ is missing (#55). Released as v1.16.0, after M51.
- summary: Fewer double runs, and projects with unusual test runners work without scripts of their own.
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): dropped — Joined with T-362: v1.15.0 and v1.16.0 are one release

### T-386 · phase test-changed reports the task checks it covered
- status: claimed
- owner: phase-T-386-claude
- claimed: 2026-12-27T10:54+01:00
- session: d513d1b5-906a-43ea-9596-e5d3c55d071c
- priority: P1 · difficulty: 4 · type: feature
- milestone: T-362
- why: GitHub #50: only a script around the tests can fill PHASE_COVERED_CHECKS_PATH (DEC-071). Projects that now call phase test-changed run the tests of their task checks twice.
- summary: The tests of a finished task are not run a second time after the test run.
- final: A wrong yes would skip a task check
- files: src/select/covered.rs, src/select/mod.rs, src/cmd/test_changed.rs, tests/select_covered_tests.rs, tests/test_changed_covered_tests.rs
- read: src/cmd/run.rs, src/select/rule.rs
- steps:
  1. covered.rs: read one check command. It is understood only when every part (split at && and ;) is a plain call of cargo test with -p, --package, --test, --lib, --bin, --workspace, of vitest run, jest or pytest with files, or of flutter test with files, optional cd into a folder of the repository first. Anything else (a name filter, other options, pipes, variables, another program) is not covered.
  2. Map each part to units of the plan. --lib means every lib unit of the package, --workspace all units of the workspace with doc tests, a package without target all its units with doc tests. A part without a unit is not covered. rust_args must be the options of the call.
  3. test_changed.rs: after a run that passed, add the ID of each check whose units all ran and passed in this run, or were skipped as unchanged since their last pass (the owner decided on 2026-12-27 that a skipped unit counts, see the dossier).
  4. Several calls of phase test-changed in one test_cmd: each one adds only what it can prove alone.
  5. Tests: every form, every refused form, a failed unit, a skipped unit, a unit that does not exist.
- accept: A check that names whole test files which passed is reported, and every check with anything else in it still runs.
- verify: cargo test --test select_covered_tests --test test_changed_covered_tests
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-386-claude): forced claim (files held by T-364, T-375)

### T-387 · Test files for Node's own runner run with node --test
- status: done
- owner: phase-T-387-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-362
- why: GitHub #53: files that import node:test are started with Jest, which is not installed there, so they can never pass. js_runner is one command for the whole repository.
- summary: Tests written for Node's own test runner work without a script.
- final: A second runner inside one stack
- files: src/select/js.rs, src/select/js_run.rs, tests/select_js_node_runner_tests.rs
- steps:
  1. js.rs: a test file that imports or requires node:test, and does not import vitest or @jest/globals, gets run.kind = node. Without a js_runner setting it does not count when the project's runner is asked for its files, and a project that has only such files is not asked.
  2. js_run.rs: such a unit runs with node --test <file>, judged by the exit code, alone and traced. A set js_runner still gets every file, as today.
  3. When the found runner is not installed (command not found, or npx and pnpm say so), the run fails once with an error that names the runner, the project and js_runner, instead of one failed unit per file.
  4. Tests: discovery, a passing and a failing file with the real node (skipped without node), a mixed project, a runner that is missing.
- accept: A repository with Vitest files and node:test files runs both without js_runner, and a missing runner gives one clear error.
- verify: cargo test --test 'select_js_*'
- commit: 18362f3e7fec28cb3a9d9aade95c4d17f8a15441
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-387-claude): forced claim (files held by T-364)
- note (2026-12-27, phase-T-387-claude): done — node:test files run alone with node --test; a missing Vitest or Jest is one error that names the runner, the project and js_runner

### T-388 · Runner and variables from the cargo config are used under the tracer
- status: done
- owner: phase-T-388-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-362
- why: GitHub #54: cargo test starts test programs through target.<triple>.runner. The traced run starts them directly, so the same test runs differently with and without the tracer.
- summary: Rust tests that need a special starter get it in phase as well.
- final: Has to match cargo's own rules exactly
- depends: T-399
- files: src/select/rust_run.rs, tests/select_rust_run_cargo_config_tests.rs
- steps:
  1. Read cargo's settings as cargo does, in one place: --config in rust_args (KEY=VALUE or a file), then .cargo/config.toml and .cargo/config from the workspace folder upwards and in CARGO_HOME, the nearer file wins. T-399 already makes these files inputs of every Rust unit: use its list of files.
  2. The runner: CARGO_TARGET_<TRIPLE>_RUNNER, then target.<triple>.runner. String and list form; relative paths in the program as cargo resolves them. The triple is that of --target, else the host of rustc -vV. unit_command: the runner with its arguments before the test program.
  3. The [env] table: cargo test gives these variables to the test programs, phase does not when it starts them itself. NAME = 'x' and NAME = { value, force, relative }: a variable that is set already wins unless force = true; relative = true is relative to the folder that holds the .cargo folder. They also go to the call that lists the tests of a lib.
  4. cargo test also puts folders in front of PATH: <profile>/deps, <profile>, the library folder of the toolchain and the native folders of build scripts in the target folder (linked_paths of build-script-executed). Do the same, so a test program that loads a DLL built with it starts.
  5. A runner under a cfg(...) key cannot be judged: warn once and run these units through cargo test without the tracer.
  6. Tests: each source, order, both forms, a real run with a small runner program, a cfg key; [env] plain, forced, relative and one that is set already; a test that loads a DLL of a workspace cdylib.
- accept: A test that only passes with the runner, a variable of [env] or a DLL that cargo test finds passes traced and untraced, and a runner phase cannot judge gives a warning.
- verify: cargo test --test 'select_rust_run_*'
- commit: 43191588c11f3a8ac2053ba12b5febb56d188a04
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-388-claude): done — Traced Rust units start as under cargo test: with cargo's runner, the [env] variables and the library folders of the build in front of PATH. As in cargo, --config wins over the runner variable, build.target counts, and [env] never replaces a variable cargo sets. A runner under a cfg key, unreadable settings or several targets: one warning per project, and the units run through cargo test. Checked with cargo check and clippy only; the new tests run in TEST. Not covered: rustc-env variables of the package's own build script, which cargo test also gives to test programs.

### T-389 · The skill file is written with one kind of line ending
- status: done
- owner: phase-T-389-claude
- priority: P1 · difficulty: 1 · type: bug
- milestone: T-362
- why: GitHub #57: SKILL.md has 204 lines with CRLF and 2 with LF, because the text comes from a Windows checkout and is joined with LF.
- summary: git no longer warns about the installed skill file.
- files: .gitattributes, src/cmd/skill.rs, tests/skill_tests.rs
- steps:
  1. .gitattributes: src/assets/* text eol=lf.
  2. skill.rs: write the text with CRLF turned into LF, so a program built from an old checkout is right as well. An installed file that differs only in line endings is written again.
  3. Tests: the installed file and the text of phase help have no carriage return.
- accept: Both installed files have only LF.
- verify: cargo test --test skill_tests
- commit: ba1033d5b813979f77c20de270e8845e5131f31b
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-389-claude): done — Added .gitattributes (src/assets/* text eol=lf). skill_md() turns CRLF into LF, so a CRLF build writes LF; an installed file differing only in line endings is rewritten. skill_tests cover no CR in the skill, the installed files and phase help; cargo clippy --all-targets -D warnings passes, cargo test --test skill_tests deferred to TEST.

### T-390 · The run names Rust targets left out because of required features
- status: done
- owner: phase
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-345
- why: GitHub #58 and #64: since 1.11.0 a target whose required features are off gets no unit, as in cargo test, and phase does not say so. In #64 tests were lost and nobody noticed.
- summary: phase says which Rust tests are not run because a feature is off.
- final: One line of output, but through three layers
- depends: T-393,T-368
- files: src/select/rust.rs, src/select/mod.rs, src/cmd/test_changed.rs, tests/select_rust_tests.rs, tests/test_changed_tests.rs, src/select/dart.rs, src/select/js.rs, src/select/python.rs, tests/select_dart_run_tests.rs, tests/select_engine_tests.rs, tests/select_js_run_tests.rs, tests/select_python_run_tests.rs, tests/select_rust_run_tests.rs
- steps:
  1. Project gets a list of left-out targets with their missing features; rust.rs fills it for targets with test = true.
  2. test_changed.rs: one line 'Left out, because a required feature is off: <target> (<feature>), ...' with --all, --audit and --dry-run, and the key left_out_targets in --json always.
  3. Tests: one bin and one integration test next to normal units, and none when the feature is on.
- accept: A target without its feature is named with the feature, and its package still runs.
- verify: cargo test --test select_rust_tests --test test_changed_tests
- attempts: 1
- verified: 2026-12-27
- commit: 4817b5a0b2db71afb18342fd27ee87bfad12c24a
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-390-claude): files added: src/select/dart.rs, src/select/js.rs, src/select/python.rs, tests/select_dart_run_tests.rs, tests/select_engine_tests.rs, tests/select_js_run_tests.rs, tests/select_python_run_tests.rs, tests/select_rust_run_tests.rs — Coordinator approved: Project struct literals need the new field
- note (2026-12-27, phase-T-390-claude): done — Project.left_out_targets filled by Rust for test=true targets; line with --all/--audit/--dry-run, left_out_targets key always in --json. Tests written, not run (CODE); clippy clean.
- note (2026-12-27, phase): stuck — verify failed after done: a_run_with_nothing_to_run_does_not_queue_and_leaves_its_mark | test result: FAILED. 85 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 40.80s | error: test failed, to rerun pass `--test test_changed_tests`
- note (2026-12-27, phase): done — verify passed again after give-back

### T-391 · README, CHANGELOG and version 1.16.0: runners and task checks
- status: dropped
- owner: —
- priority: P1 · difficulty: 2 · type: docs
- milestone: T-385
- why: Release of the milestone.
- summary: The guides explain covered checks and the runners.
- final: A release needs five files, all of them small text changes
- depends: T-387,T-388,T-389,T-375,T-376,T-386
- files: README.md, CHANGELOG.md, Cargo.toml, Cargo.lock, src/assets/orchestrator.md
- steps:
  1. Cargo.toml and Cargo.lock: version 1.16.0.
  2. CHANGELOG.md: a section ## 1.16.0 in the style of 1.15.0, one line per task, with GitHub #50, #53, #55, #59, #54 and #57.
  3. README.md: what a new Python test file selects, build outputs of cargo are judged by their sources, covered checks without a script, node:test files, the runner and the [env] table of the cargo config. orchestrator.md: the sentence about test_cmd and covered checks.
- accept: The version is 1.16.0 and the README explains each point.
- verify: cargo test --test next_help_tests
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): dropped — Joined with T-366: v1.15.0 and v1.16.0 are one release

### T-392 · npm's own log folder is no input of a test
- status: done
- owner: phase-T-392-claude
- priority: P0 · difficulty: 1 · type: bug
- milestone: T-345
- why: Found in the live check of 1.11.0: each start of npx writes a file into npm-cache/_logs and lists that folder, so every Vitest and Jest file that runs through npx is selected again as soon as any npm command ran on the PC (changed: abs:...npm-cache/_logs).
- summary: JS tests are skipped again when nothing changed, also after other npm commands.
- depends: T-346
- files: src/select/trace.rs, tests/select_trace_tests.rs
- steps:
  1. trace.rs, where the normalizer drops paths that are no inputs: drop a folder named _logs whose parent folder also holds _cacache (npm's cache, wherever npm_config_cache puts it), and every file in it, for reads, writes, listings and missing paths.
  2. Tests: the folder and a file in it are dropped, also with another place of the cache; a folder _logs without _cacache next to it stays; the other folders of the cache stay.
- accept: After a passing run through npx a second --dry-run selects nothing, also when npx ran for another project in between.
- verify: cargo test --test select_trace_tests
- verified: 2026-12-27
- commit: 67cd94df67578a0a8016f15ccbe87d63033036d6
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-392-claude): done — Trace drops npm's _logs folder and its files when _cacache lies next to it, wherever the cache is; three tests in tests/select_trace_tests.rs; check, clippy and fmt clean

### T-393 · Tests of a crate that turns on its own features for its tests get their unit back
- status: done
- owner: phase-T-393-claude
- priority: P0 · difficulty: 3 · type: bug
- milestone: T-345
- why: GitHub #64, a regression of 1.11.0: a [[test]] with required-features gets no unit when the feature is turned on by a dev-dependency on the package itself. cargo test -p builds and runs it. enabled_features sees only default features and rust_args.
- summary: No Rust test is lost because of how a crate turns its features on.
- final: Must match cargo exactly, else tests are lost or fail
- files: src/select/rust.rs, tests/select_rust_tests.rs, tests/test_changed_tests.rs
- steps:
  1. Measured with cargo check --tests: for -p a cargo counts every feature that any package in reach of a turns on, not only a dev-dependency on itself: also one through a helper crate that depends on a, and one through the helper of that helper. Resolver 1 counts dependencies of other platforms too, resolver 2 only those of this PC. Do not rebuild these rules. cargo tree -p <package> --depth 0 --prefix none --format {f} --locked --offline, with the feature options of rust_args, prints exactly this set in about 0.1 s, for both resolvers.
  2. rust.rs: ask cargo tree only for a package that has a target with test = true whose required-features are not all on by enabled_features, once per package and in the folder of its workspace. The union with enabled_features decides. The {f} text is a list with commas; an empty line means no feature.
  3. When cargo tree fails (no lock file, packages not downloaded), today's rule decides as before. Selection must not fail because of it.
  4. All callers get the same answer: units, bins that tests start, phase start and the check for new test files (discover_for_rule).
  5. Tests with real cargo and path dependencies only: a dev-dependency on itself with a feature that turns on another one; a helper crate; a dependency only for another platform with resolver 2 (stays without a unit); a feature that nobody turns on (stays without a unit); no Cargo.lock.
- accept: Every test target that cargo test -p <package> builds has a unit, and none that it leaves out.
- verify: cargo test --test select_rust_tests
- verified: 2026-12-27
- commit: 45fa626cb78db9ed8c2855ec7a2e098cc05d2ee2
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-393-claude): done — cargo tree decides the features of a package whose gated test targets would be left out; with --edges no-build,no-proc-macro, because plain cargo tree also prints the host copy's features

### T-394 · A search for a program through PATH depends only on the names it asked for
- status: done
- owner: phase-T-394-claude
- priority: P1 · difficulty: 4 · type: bug
- milestone: T-369
- why: GitHub #65: cmd looks for pnpm.* in every PATH folder. The tracer records the whole folder as listed, so installing any program there (phase.old.exe next to phase.exe) selected all 817 JS test files, 40 minutes.
- summary: Installing or updating a program no longer makes all JavaScript tests run again.
- final: A wrong pattern rule would skip needed tests
- depends: T-373
- files: tracer/windows/hook.cpp, src/select/trace.rs, src/select/trace_windows.rs, tests/select_trace_tests.rs, tests/select_trace_windows_tests.rs, src/select/engine.rs, src/select/store.rs, src/cmd/test_changed.rs
- steps:
  1. hook.cpp, handle_directory_query: a name with wildcards is written with the folder. NT keeps the pattern of the first query for the life of the handle, so later queries on it need nothing; a restart of the scan with another pattern is a new entry. Win32 changes * and ? into < > and a quote sign: write what NT got.
  2. trace.rs: a new observation, folder plus pattern. Its digest is the one of the names that match the pattern now, compared as NT does (FsRtlIsNameInExpression: also < > and the quote sign, letters without case, and the 8.3 name when the volume has them). Pattern * stays a plain listing. In a repository folder the rules for ignored names stay as they are.
  3. A pattern that cannot be judged counts as the whole folder, as today.
  4. Old records without patterns stay valid and are compared as today. The reason and --explain name the pattern: 'changed: abs:C:/tools (pnpm.*)'.
  5. When the same unit lists a folder whole and by pattern, the whole listing wins.
  6. Tests: a traced cmd that starts a program found through the second of two PATH folders; an unrelated file added to the first one selects nothing; a program with the same name added there selects the unit; dir *.txt in a folder of the repository; each special sign.
- accept: Adding phase.old.exe to a PATH folder selects no test, and adding pnpm.cmd to an earlier PATH folder selects those that start pnpm.
- verify: cargo test --test select_trace_tests --test select_trace_windows_tests
- verified: 2026-12-27
- commit: 87a7545c5029f52a4c64cee3693b3b10273ddd1c
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-394-claude): files added: src/select/engine.rs, src/select/store.rs, src/cmd/test_changed.rs — The new observation is a new kind of Observation, and these three files match on every kind: the reason (engine.rs), the stored form (store.rs), --explain and the clash check (test_changed.rs).
- note (2026-12-27, phase-T-394-claude): done — A search with a pattern is a new observation (folder plus pattern as NT got it): its digest holds only the names that match now, 8.3 names included, so phase.old.exe in a PATH folder selects nothing and pnpm.cmd in an earlier one selects the units that start pnpm. Three files more than the brief (engine.rs, store.rs, test_changed.rs), because they match on every kind of observation; added with todo set. In the store a search is a listed row <folder>|<pattern>: an older phase cannot read that folder and runs the unit. Folders on the network count whole. The clash check still takes a search for a listing of the whole folder. Reasons print the folder as before, with backslashes: abs:C:\tools (pnpm.*). Probe 5 of 5 (none left): NT joins no letters that phase keeps apart, and a first version of the < rule was wrong (<< finds everything), now fixed; the script stopped before the part on restarted scans, so the hook logs both patterns there. The corrected rule and the new tests compile but have not run: they run in TEST, where a_search_finds_every_name_that_nt_finds compares it with NT. The first run after the update still selects by the old records of whole folders.

### T-395 · A unit that cannot be started fails alone, and an early end says what has no result
- status: done
- owner: phase-T-395-claude
- priority: P1 · difficulty: 3 · type: bug
- milestone: T-369
- why: GitHub #66: one unit with a command that was too long ended a full run after 73 minutes, without a summary. 45 units had no result, 10 of them waited for their second try.
- summary: One broken test no longer costs the result of a long run.
- final: Error paths of parallel runs
- depends: T-378,T-397
- files: src/cmd/test_changed.rs, src/runner.rs, tests/test_changed_tests.rs
- steps:
  1. runner.rs: the error of a command that Windows cannot start is told apart from other errors by its own code or type, not by its text.
  2. test_changed.rs, in the batch, in runs alone, in the second try alone, in shared calls and in runs without the tracer: such an error makes the unit fail, with a short reason (error number and text, the command cut to 200 characters), and the run goes on. A shared call that cannot be started is tried again one unit at a time, as when it cannot be split.
  3. The launcher prints 'CreateProcessW failed' and ends with 1 when the command inside cannot be started: that is a failed unit already; its text stays in the output.
  4. Any other error still ends the run (disk full, tracer missing), but passes are saved and the last lines say how many selected units have no result and name the failed ones so far; --json has the same as units_without_result.
  5. Tests with the test tracer: one unit that cannot be started between others that pass and one that fails and is tried again; a shared call; another error in the middle of a run.
- accept: With one unit that cannot be started all others get a result and the summary names it.
- verify: cargo test --test test_changed_tests
- verified: 2026-12-27
- commit: 758fc08f79b6f56a33339fff0995437e63a0acda
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-395-claude): done — runner::start_failure tells a command that cannot be started (StartError, or Windows error 206 from cargo) from other errors. Such a unit fails at once with a warning (error, command cut to 200 characters); a shared call or an untraced project run is tried again one unit at a time. A missing working folder keeps code command_failed (runner_tests.rs) and still ends the run. An early end is now a printed report with exit 1 (before: the error's own exit code) with units_without_result, failed_once and error in data; other reports have units_without_result []. Untraced runs: results of a stack runner's call are lost when it ends with another error halfway. Tests written, not run yet (TEST phase).

### T-396 · The shell that starts phase does not make every test run again
- status: done
- owner: phase-T-396-claude
- priority: P1 · difficulty: 2 · type: feature
- milestone: T-380
- why: Found in the live test of 1.12.0: a run from a script in Git Bash after one typed in Git Bash selects all 90 units with environment changed: SHELL (C:/Program Files/Git/bin/bash.exe and C:/Program Files/Git/usr/bin/bash.exe). From PowerShell EXEPATH, HOME, MSYSTEM, PLINK_PROTOCOL, TERM, GIT_ASKPASS, GCM_INTERACTIVE and GIT_TERMINAL_PROMPT differ as well.
- summary: Starting phase from another shell no longer runs all tests again.
- final: Small list, but a wrong entry would hide a real change
- depends: T-381
- files: src/select/trace.rs, tests/select_trace_tests.rs, tests/test_changed_tests.rs, README.md
- steps:
  1. SESSION_ENV_RULES gets SHELL, EXEPATH, MSYSTEM, PLINK_PROTOCOL, TERM, COLORTERM, GIT_ASKPASS, SSH_ASKPASS, GCM_INTERACTIVE, GIT_TERMINAL_PROMPT, the prefix POWERSHELL_ and !EXITCODE. Tests start without them, as without the others, so nothing can be missed (DEC-044).
  2. HOME: Git Bash sets it to the user folder. Tests start without it, and the digest leaves it out, only when it is the same folder as USERPROFILE. Any other HOME stays an input.
  3. PATH stays an input: Git Bash puts its own folders in front, and that decides which programs a test finds. The reason 'environment changed: PATH' stays.
  4. README, Test selection: the new names, and that a project should start phase from one kind of shell because of PATH.
  5. Tests: the same digest with and without each name; HOME equal and not equal to USERPROFILE, also with other slashes and letters; a started test does not see the names; a changed PATH still selects.
- accept: A dry run from a script in Git Bash selects nothing after a full run typed in Git Bash, and the only variable that differs between PowerShell and Git Bash is PATH.
- verify: cargo test --test select_trace_tests --test test_changed_tests
- verified: 2026-12-27
- commit: 06e24d5db4c1f35538ba9c8611fd435cb39d071b
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-396-claude): forced claim (files held by T-382)
- note (2026-12-27, phase-T-396-claude): done — Shell variables left out of the environment digest and of test runs, HOME only when it equals USERPROFILE; PATH still counts; tests written, not run in CODE

### T-397 · A Flutter call that cannot be split keeps the Dart files its tests read while they run
- status: done
- owner: phase-T-397-claude
- priority: P0 · difficulty: 3 · type: bug
- milestone: T-369
- why: Found in the review of T-372: SplitTrace::not_split has no files, so own is empty in trace_files, and every Dart source that a test does not import is dropped. A test that reads sources as text (such as a check over all of lib/) loses them and is skipped although one changed. That breaks DEC-081.
- summary: No Flutter test is skipped wrongly after a call that could not be split.
- final: Too little here skips needed tests
- depends: T-370,T-371,T-378
- files: src/select/trace.rs, src/select/trace_windows.rs, src/cmd/test_changed.rs, tests/test_changed_tests.rs, tests/select_trace_windows_tests.rs
- steps:
  1. trace.rs: SplitTrace gets what all test programs of the call observed together, as an Option: Some for a call whose tester processes are known, None when not. A split call does not need it.
  2. trace_windows.rs, for a call that is not split: the logs of every process that is a flutter_tester.exe or has a T line, and of all processes below one. When it is unclear whether a process belongs to a tester (a reused id, two parents), its log counts: too much is safe, too little is not.
  3. test_changed.rs, trace_files, when the call was not split: a Dart source that any test program observed stays for every unit of the call, as touched does for one unit of a split call. With None no Dart source is left out at all. When trace_files itself refuses the split (a process ran a file that is no unit), use the logs of the testers in the same way.
  4. The warning keeps its text when sources were divided, and has the old one when none were.
  5. Tests with the fake tracer: not split, one test reads lib/b.dart while it runs without importing it, and a change of lib/b.dart selects it (and the others); None leaves nothing out; the case of T-372 still selects only the importing test. One test of the Windows log reader: a call with two testers for one file, and one with a reused id.
- accept: After a call that was not split, a Dart file that any test read while it ran selects every test of the call when it changes, and a Dart file that was only compiled selects the tests that import it.
- verify: cargo test --test test_changed_tests --test select_trace_windows_tests
- verified: 2026-12-27
- commit: 5acaad1303a703eceee28f04c0768bd3875a52f9
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-397-claude): forced claim (files held by T-373)
- note (2026-12-27, phase-T-397-claude): done — A call that is not split now carries what its test programs observed together (SplitTrace.unusable is a NotSplit: reason plus testers, an Option). A Dart source any of them read stays for every unit of the call; with unknown testers no Dart source is left out and the warning has its old text. Windows: a process counts for the testers when any possible parent leads to one or its parent is unknown. Three commits of tests' worth: 2 with the fake tracer, 2 of the log reader; clippy and fmt clean, tests not run yet (TEST).

### T-398 · Vitest's cache manifest and results file are no input of a test
- status: done
- owner: phase-T-398-claude
- priority: P1 · difficulty: 1 · type: bug
- milestone: T-362
- why: Found on 2026-12-27 with Vitest 5.1.2 and phase 1.13.0: Vitest 5 keeps node_modules/.vitest-cache/_manifest-<name>-<8 hex>.json, a list of module URL and cache key, and writes it when a key changed. Vitest only reads it to write it again. So a change in src/a.js selected tests that do not use it: 'changed: node_modules/.vitest-cache/_manifest-v5-30733348.json'.
- summary: With Vitest 5 a changed file no longer selects tests that do not use it.
- files: src/select/trace.rs, tests/select_trace_tests.rs
- steps:
  1. trace.rs: do the same as for CARGO_RUSTC_INFO (T-371, commit 9027622): a path of any kind whose file name starts with _manifest- and ends with .json, directly in a folder named .vitest-cache, is dropped, also when it is read, looked up or written, and also from the names of that folder when it is listed.
  2. The same for results.json in <any>/.vite/vitest/ or one folder below it (.vite/vitest/<hash>/results.json): Vitest keeps the run times and failures of its last run there, only to order the files. A run that could not write it beside another one has only read it and was selected again (seen on 2026-12-27).
  3. Every other file in these folders stays an input as today: the cached modules have names made of their content.
  4. Update the comments that list what is dropped (the module header, Place::Dropped and the digest rule of a listed folder).
  5. Tests next to those of T-371: both files are dropped for each kind, a cached module beside the manifest stays, a _manifest-x.json and a results.json in another folder stay, a listed .vitest-cache has the same digest with and without the manifest.
- accept: A trace that names the manifest or the results file gives no observation of it, and every other file of the folders is kept.
- verify: cargo test --test select_trace_tests
- commit: 7eb2b3848a383a6c5be16157050e843238bff666
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-398-claude): forced claim (files held by T-363)
- note (2026-12-27, phase-T-398-claude): done — Vitest's _manifest-*.json in .vitest-cache and results.json in .vite/vitest (or one folder below) are dropped and left out of listings; tests added, verify deferred to TEST

### T-399 · A file that a build script reads selects the Rust tests built with it
- status: done
- owner: phase-T-399-claude
- priority: P0 · difficulty: 4 · type: bug
- milestone: T-369
- why: Found on 2026-12-27 with phase 1.13.0: a package whose build.rs reads gen.txt (cargo:rerun-if-changed=gen.txt) and whose lib includes the generated file. After a change of gen.txt phase test-changed says 'Nothing to run: all 2 test units are unchanged', --audit reports both as MISSED. The dep-info names only build.rs itself and the generated file, and that one is still the old one when the tests are chosen. This breaks DEC-081. phase itself (tracer/windows/*.cpp), Zephium and MusicDownloader have such build scripts.
- summary: A changed file that is compiled in through a build script no longer leaves its Rust tests out.
- final: Decides which tests are needed; a wrong rule leaves tests out
- files: src/select/rust_run.rs, src/cmd/test_changed.rs, src/select/store.rs, tests/select_rust_run_tests.rs, tests/test_changed_tests.rs, tests/select_store_tests.rs
- read: src/select/rust.rs, src/select/engine.rs, src/select/trace.rs
- steps:
  1. rust_run.rs, RustBuild::build: read the build-script-executed messages too (package_id, out_dir; cargo sends them for a fresh build as well). The output of the script is <out_dir>/../run/stdout (cargo 1.100) or <out_dir>/../output (older); take cargo's own rules for its lines, cargo: and cargo::, rerun-if-changed and rerun-if-env-changed, relative paths from the package folder. An output that cannot be found or read makes the units of the package untraceable with a reason, as a missing dep-info does.
  2. Local packages (path): each rerun-if-changed path is an input of every unit built with the package, as the shared inputs are. A file is read, a folder means every file and folder below it (a new file counts), a missing path is an absent one. A script that prints no rerun-if line at all depends on every file git lists in its package folder and on its folders, which is cargo's rule. Paths in the target folder, in the folder of the script itself or in the git folder are no inputs of this kind.
  3. Packages from a registry or git: only named paths inside the repository count.
  4. A variable named by rerun-if-env-changed is part of the environment digest already; one that EnvRule leaves out stays left out. Say so in a comment.
  5. Put these paths into UnitInputs (files, and new fields for folders and absent paths) and into the observations of the unit, so --explain and the reason name them ('changed: gen.txt') and [test_select] ignore applies to them.
  6. Records of older versions do not have these inputs: a Rust unit whose package, or a local package it is built with, has a build script and whose record was made without this rule runs once. The record says that it was made with it. Units without any build script keep their pass.
  7. Doc units and units that run without the tracer stay as they are.
  8. Tests, with real cargo builds as the others in select_rust_run_tests: a named file, a named folder with a new and a removed file, a script without lines, a missing named path that appears, both forms of the output file, a dependency (path) with the script, an unreadable output, a script that names its own output. In test_changed_tests: gen.txt changed selects the lib unit and the integration test and nothing in another package; an old record runs once and then not again.
- accept: After a full run, a change of a file that a local build script names selects every Rust unit built with that package, phase test-changed --audit misses none, and a second run without a change selects nothing.
- verify: cargo test --test select_rust_run_tests --test test_changed_tests
- verified: 2026-12-27
- commit: 57d0ed17b8419df82020987f87df59d4187db496
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-399-claude): forced claim (files held by T-394)
- note (2026-12-27, phase-T-399-claude): files added: tests/select_store_tests.rs — It builds a TracedPass field by field, and the record gets one new field (made with the build inputs).
- note (2026-12-27, phase-T-399-claude): done — What build scripts read (rerun-if-changed, or the whole package without such lines) and cargo's settings files (.cargo/config.toml and config up to the root, CARGO_HOME, --config, include) are inputs of the Rust units; every Rust record of an older phase runs once. Checked with cargo check and clippy only; the new tests run in TEST.

### T-400 · [M55] The tests of phase are small, fast and fit the test picker
- status: open
- owner: —
- type: milestone
- goal: No test file has more than 500 lines. A change of one source file runs only the test programs that it changes. A full run takes less than 3 minutes on the owner's PC. Every removed test is on a list with its reason. Done without a phase cycle, which the owner allowed for this once on 2026-12-27. M51 goes on after it.
- note (2026-12-27, claude-opus-5.5): added

### T-401 · Every test file over 500 lines is split by topic
- status: done
- owner: claude-opus-5.5
- priority: P0 · difficulty: 3 · type: chore
- milestone: T-400
- why: 25 of 69 files have over 1,000 lines; workers block each other there and a small change runs a whole file.
- summary: Many small test files instead of a few huge ones.
- files: tests/
- steps:
  1. A script splits by topic and moves each test unchanged; shared helpers go to tests/support, one file per area.
  2. The list of test names before and after is the same.
- accept: No file in tests has more than 500 lines and every one of the 2203 test names is still there.
- verify: cargo check --all-targets
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): done — Split into small files; helper processes moved next to the code that starts them. Full run 278 of 278 passed.

### T-402 · The ten slowest test files run in seconds
- status: open
- owner: —
- priority: P0 · difficulty: 4 · type: chore
- milestone: T-400
- why: They hold 22 percent of the tests and take 62 percent of the test time.
- summary: The slow tests become fast.
- files: tests/
- steps:
  1. Measure each test; replace started programs by calls of the code, real waiting by a given clock, and git calls by a copied repository.
  2. Merge tests that differ only in their data into one table test and delete redundant ones; note each with its reason in the task.
- accept: The sum of these files is at most a third of what it was, and each removed test has a reason.
- verify: cargo check --all-targets
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): Full run with build 3 min 37 s (about 8 min before), 278 of 278 passed. git starts per run 24245 -> about 9000. 43 tests removed. Not reached: a third per slow file; e2e_lifecycle_delivery_full still 83 s in a full run. The test-picker tests were not searched for duplicates.
- note (2026-12-27, claude-opus-5.5): Removed tests and why: tests/prereq_tests.rs: todo_1_8_0_passes_the_version_check, todo_without_running_version_is_refused, both_uninitialized_list_both_fixes_in_order, both_missing_from_path_give_both_install_hints, exit_zero_with_ok_false_is_not_ready: the same answer is checked by the unit tests of src/prereq.rs; each one compiled two programs  src/cmd/hooks.rs: install_twice_changes_nothing_the_second_time, install_keeps_existing_hooks_and_other_keys, user_level_group_install_keeps_other_groups_and_is_idempotent: the same check runs through the command in hooks_install_status_tests  tests/skill_tests.rs: skill_text_describes_the_machine_queue, skill_text_mentions_phase_history, skill_text_describes_plain_runs_and_probes, skill_text_states_the_single_test_selection_rule: the skill holds both playbooks word for word (first test there), and next_help_tests checks their text  tests/todo_cli_verify_wave_tests.rs: verify_wave_only_parses_failing_envelope_on_exit_one, retry_given_back_only_parses_passed_and_failed_envelope: the same parser as without --only; the arguments of --only have a test of their own  tests/accepted_select_loosens_tests.rs: test_select_separate_addition_refuses_start_until_owner_accepts, test_select_ignore_addition_refuses_start_until_owner_accepts, test_select_stricter_and_neutral_changes_are_accepted_at_start, probe_limit_raise_refuses_start_and_lower_is_accepted_automatically: phase start handles every key with the same code (loosening_change_refuses_start...); the kind of each key has a classify test  tests/accepted_start_automatically_tests.rs: turning_retry_failed_alone_on_needs_the_owner_and_off_does_not, clean_cmd_and_installed_check_changes_refuse_start_until_owner_accepts, max_build_cache_gb_raise_refuses_start_and_lower_is_accepted_automatically, test_scope_all_refuses_start_and_changed_is_accepted_automatically, max_test_minutes_changes_are_accepted_automatically: as above  tests/config_stage_change_tests.rs: a_test_stages_change_refuses_phase_start_until_the_owner_accepts, unchanged_test_stages_are_no_change: as above; unchanged stages are in the one test for unchanged configs  tests/accepted_classify_loosening_tests.rs: classify_max_build_cache_gb_unchanged_reports_nothing, classify_deferred_checks_unchanged_reports_nothing, classify_test_scope_unchanged_reports_nothing: one test compares a config with every key set with itself  tests/accepted_select_loosens_tests.rs: classify_test_select_unchanged_reports_nothing: as above  tests/accepted_start_automatically_tests.rs: classify_max_test_minutes_unchanged_reports_nothing: as above  tests/config_live_ignore_tests.rs: accessors_report_the_defaults, default_config_is_the_same_as_an_empty_file_plus_live_check: minimal_config_gets_every_default checks the same values  tests/git_paths_stamp_tests.rs: main_and_linked_worktree_share_one_common_dir, head_sha_is_the_full_sha_and_follows_commits, current_branch_follows_checkouts_and_detached_head, clean_ignore_is_exact_not_a_substring: git_files_tests compares the same answers with git; the exact match of clean_ignore has a unit test in src/git.rs  tests/guard_cmd_denies_allows_tests.rs: build_denies_a_release_build_after_a_failed_test_run, live_test_still_allows_todo_md_with_the_default_allowlist: the rule is checked in guard_rules_paths_live_tests, the way through the command by the test next to it  tests/guard_parse_shell_tools_tests.rs: claude_bash_is_shell_command, claude_powershell_is_shell_command: hook_compat_* parses recorded payloads of the same tools  tests/queue_compute_lane_tests.rs: probe_waits_in_compute_lane_behind_a_test: targets_choose_their_lane says that a probe is in the compute lane; probe_compute_queue_exe_tests waits in it with the real program  tests/load_tests.rs: non_windows_calls_return_none: never runs: phase is for Windows only (DEC-046)  tests/runner_command_keep_tests.rs: multi_line_command_runs_every_line_on_unix: never runs: phase is for Windows only (DEC-046)

### T-403 · A Rust test whose built program is the same is skipped
- status: open
- owner: —
- priority: P0 · difficulty: 4 · type: feature
- milestone: T-362
- why: DEC-090. A change in test_changed.rs left 11 of 12 test programs byte for byte the same, but all of them ran.
- summary: A source change runs only the Rust tests whose program it changes.
- final: Judging a program as the same wrongly would skip a needed test
- depends: T-376
- files: src/select/rust_run.rs, src/cmd/test_changed.rs, src/select/store.rs, tests/select_rust_run_same_program_tests.rs, tests/test_changed_same_program_tests.rs
- steps:
  1. Build the selected programs, compare each without its time stamp and debug entry with the one of the last pass, and skip the unit when that and everything it observed while it ran are unchanged.
  2. --audit checks these units like every skipped one.
- accept: A change that leaves a test program the same runs none of its tests, and --audit misses none.
- verify: cargo test --test 'select_rust_run_*' --test test_changed_same_program_tests
- note (2026-12-27, claude-opus-5.5): added

### T-404 · The live checks with real projects are part of the repository
- status: open
- owner: —
- priority: P1 · difficulty: 3 · type: chore
- milestone: T-400
- why: They found six bugs before 1.14.0 but exist only in a temporary folder.
- summary: The live test uses small real projects for each language.
- files: live/, phase.toml
- steps:
  1. One small script per topic and a runner that starts them side by side; live_check_cmd calls it (needs phase config accept by the owner).
- accept: phase run live-check runs the real projects and takes about two minutes.
- verify: python -m compileall -q live
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): live/ passes 5 of 5 with the new build, but takes 5 min 35 s instead of about two minutes.

### T-405 · A test file with more than 500 lines is refused
- status: done
- owner: claude-opus-5.5
- priority: P1 · difficulty: 1 · type: chore
- milestone: T-400
- why: So the files do not grow again.
- summary: Large test files cannot come back.
- files: tests/test_size_tests.rs, tests/
- steps:
  1. A test counts the lines of every file in tests and names those over 500.
- accept: The test fails for a file with 501 lines.
- verify: cargo check --all-targets
- commit: 507466c
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): files added: tests/ — the same commit holds the split of T-401
- note (2026-12-27, claude-opus-5.5): forced done with files changed in later commits: 67 files (tests/ 67)
- note (2026-12-27, claude-opus-5.5): done — tests/test_size_tests.rs refuses files over 500 lines. The same commit holds the split of T-401; later commits to tests/ belong to T-402.

### T-406 · A node:test file with brackets in its name really runs
- status: done
- owner: phase-T-406-claude
- priority: P0 · difficulty: 1 · type: bug
- milestone: T-362
- why: node --test reads its argument as a pattern: for [id].test.mjs Node 24 runs 0 tests and exits 0, so phase counted the file as passed. Found while T-387 was checked.
- summary: Test files named like [id].test.mjs are run and not only counted as passed.
- files: src/select/js_run.rs, tests/select_js_node_runner_tests.rs
- steps:
  1. In build_node_command of src/select/js_run.rs: when the path of the file (as it is written in the command) contains one of the characters [ ] { } ( ) ! + @ * ? leave out --test, so the command is node <file>. Node then runs the tests of the file itself and exits 1 when one fails. Say in the doc comment why.
  2. In tests/select_js_node_runner_tests.rs: check the command for tests/[id].test.mjs and app/[id]/page.test.mjs (no --test) and for a plain name (with --test).
  3. In the same file: a test that runs phase's JsRunner on a real [bad].test.mjs with one failing test and expects a failed result.
- accept: A failing test in [bad].test.mjs fails its unit, and plain names still run with node --test.
- verify: cargo test --test select_js_node_runner_tests
- commit: 7537d0801d1e94c141150853f15bf5ac2036cacb
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-406-claude): forced claim (files held by T-364)
- note (2026-12-27, phase-T-406-claude): done — Node runs a file whose path has pattern characters without --test; the three tests are in select_js_node_runner_tests.rs (verify runs in TEST)

### T-407 · Traced Rust tests get the variables of their build script
- status: done
- owner: phase-T-407-claude
- priority: P0 · difficulty: 1 · type: bug
- milestone: T-362
- why: cargo test gives a test program the cargo::rustc-env variables of its package's build script at run time; phase does not when it starts the program itself, so a test that reads one with std::env::var fails only in phase. Found while T-388 was done.
- summary: Rust tests that read a variable set by their build script also pass in phase.
- files: src/select/rust_run.rs, tests/select_rust_run_script_env_tests.rs, tests/select_rust_run_build_depends_tests.rs
- read: tests/select_rust_run_cargo_config_tests.rs
- steps:
  1. ScriptRun and read_script_runs in src/select/rust_run.rs: also read the field env of the build-script-executed message, a list of [name, value] pairs, into a new field env: Vec<(String, String)>. A missing field or a pair that is not two strings is skipped.
  2. Where the build output is read (next to build.library_dirs), keep these variables per package id in the PackageBuild. A test program gets only those of its own package: match ScriptRun.package_id with the package id of the test artifact, never those of a dependency.
  3. run_env: the order of cargo is library search path, then the variables of the build script, then CARGO, CARGO_MANIFEST_DIR, CARGO_MANIFEST_PATH and CARGO_PKG_*, so cargo's own variables win over a script variable with the same name. The [env] table stays last and does not replace any of them. OUT_DIR is not given to the test program: cargo leaves it out at run time.
  4. Tests in the new file tests/select_rust_run_script_env_tests.rs (at most 500 lines): read_script_runs with env, without env and with a broken pair; a real small package whose build.rs prints cargo::rustc-env=DEMO_SCRIPT=a b, with a lib test and an integration test that read it with std::env::var, passing under cargo test and through RustBuild (copy the small helpers from the config test file); a package that depends on another one with a build script does not get that one's variable.
- accept: A test that reads a rustc-env variable of its own build script at run time passes traced and untraced, and the variable of a dependency's script is not set.
- verify: cargo test --test select_rust_run_script_env_tests
- commit: d94b8ec731eda1d1ac7ed3ae15c7c09a7b3babec
- by: Reynan Henry Tandoyo
- note (2026-12-27, claude-opus-5.5): added
- note (2026-12-27, phase-T-407-claude): files added: tests/select_rust_run_build_depends_tests.rs — Coordinator approved (reply to msg_210c03e127e9): ScriptRun gets field env, so the two ScriptRun literals there need env: Vec::new()
- note (2026-12-27, phase-T-407-claude): done — Traced Rust tests get the build script variables of their own package; ScriptRun.env, run_env order, two literal fixes in the depends test file

## Ideas

### T-344 · phase test-changed: leave phase's own machine queue files (%LOCALAPPDATA%\phase\queue) out of what a test observed. They change with every phase run, so 11 of the 89 test groups of this repository run again each time although nothing changed. The safe way has to be checked: a test that really reads the queue must not be skipped wrongly.
- status: dropped
- owner: —
- type: idea
- note (2026-12-26, claude-opus-5.5): added
- note (2026-12-27, claude-opus-5.5): dropped — Planned as a task of the new milestone about faster runs.
