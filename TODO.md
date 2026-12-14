<!-- todo-format: 3 -->
<!-- todo-tool: 1.3.0 -->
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
- status: open
- owner: —
- priority: P1 · type: milestone · area: cli
- goal: Compilable Rust Edition 2024 crate with zero-panic clippy lints, typed 0/1/2/3 errors, JSON output envelope, and complete clap CLI tree
- summary: Set up the Rust project, error and exit-code layer, JSON output formatter, and complete command-line parser.
- note (2026-12-15, antigravity): added

### T-002 · Create Cargo.toml, .gitignore, and clippy.toml matching todo/dossier house style
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: chore · area: cli
- milestone: T-001
- why: Establish the exact Edition 2024 zero-panic build standards from DEC-006 before writing modules.
- summary: Initialize the Rust crate configuration with strict zero-panic clippy rules, minimal dependencies, and release optimization settings.
- files: Cargo.toml, .gitignore, clippy.toml
- steps:
  1. Create Cargo.toml with package name phase, edition 2024, rust-version 1.89, MIT license, publish = false, bin + lib targets, dependencies (clap, clap_complete, serde, serde_json, toml, chrono, regex, windows-sys on windows, libc on unix), dev-dependencies (assert_cmd, predicates, tempfile), clippy lints denying unwrap_used/expect_used/panic, and release profile (lto, codegen-units=1, strip, panic=abort).
  2. Extend the existing .gitignore (which already ignores .serena/ and /target) with editor temp files; keep Cargo.lock tracked for the binary crate.
  3. Create clippy.toml matching sibling crates todo and dossier.
- accept: Cargo.toml parses cleanly with cargo metadata and enforces unwrap_used/expect_used/panic = deny.
- verify: cargo metadata --no-deps --format-version 1
- note (2026-12-15, antigravity): added

### T-003 · Implement typed PhaseError exit codes (0/1/2/3) and minimal lib/main entrypoints
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-001
- why: Guarantee consistent exit codes (0 ok, 1 gate refused/blocked, 2 invalid args/config, 3 lock busy) per DEC-006.
- summary: Add the core error type mapping every failure to standard exit codes and wire the library and binary entrypoints.
- depends: T-002
- files: src/error.rs, src/lib.rs, src/main.rs
- steps:
  1. Create src/error.rs defining PhaseError variants (GateRefused, GuardBlocked, InvalidArgs, ConfigError, LockBusy, GitError, CommandFailed, Io) with machine-readable error codes, optional hints, and exit_code() -> i32 returning 1/2/3.
  2. Create src/lib.rs exporting error module and top-level run() entrypoint returning Result<(), PhaseError>.
  3. Create src/main.rs calling run(), formatting errors cleanly, and exiting with the mapped code without unwrap/expect/panic.
- accept: cargo check and cargo clippy --all-targets -- -D warnings pass with zero warnings and exit code mapping unit tests pass.
- verify: cargo test error
- note (2026-12-15, antigravity): added

### T-004 · Implement unified human and --json output envelope
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-001
- why: Let both people and AI harnesses consume every phase command reliably (DEC-006).
- summary: Provide a single output formatter so every command prints clear human summaries by default and a consistent JSON envelope with --json.
- depends: T-003
- files: src/output.rs, tests/output_tests.rs
- steps:
  1. Create src/output.rs with JsonEnvelope<T> ({ok, command, data, error: Option<ErrorPayload>}) and helpers print_ok/print_err honoring json: bool.
  2. Ensure UTF-8 stdout output works cleanly on Windows.
  3. Add unit and integration tests in tests/output_tests.rs verifying both success and error JSON serialization shapes.
- accept: Human and JSON output modes serialize consistently with zero panics and passing tests.
- verify: cargo test --test output_tests
- note (2026-12-15, antigravity): added

### T-005 · Define complete clap derive CLI command tree and argument tests
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-001
- why: Lock down the full user and agent CLI surface early so downstream command modules wire in cleanly.
- summary: Define all subcommands and global flags in the command-line parser so every planned workflow command has a stable interface.
- depends: T-004
- files: src/cli.rs, src/main.rs, tests/cli_parse_tests.rs
- steps:
  1. Create src/cli.rs using clap derive with global --json and --dir flags and subcommands: init, status, start (--exclude, --only), run (test|build|live-check), advance, back (--reason), set (<phase> --force --reason), off, exclude (<id> --remove), guard, hooks (install|uninstall|status --harness), skill (install|uninstall --harness), agents (install|check), log (--limit), completions (<shell>), and version.
  2. Wire Cli::parse() into src/main.rs returning structured stub errors for unimplemented commands.
  3. Add CLI parsing tests in tests/cli_parse_tests.rs verifying every subcommand and invalid-argument exit code 2.
- accept: All subcommands parse cleanly with --help and pass CLI parse tests with zero clippy warnings.
- verify: cargo test --test cli_parse_tests
- note (2026-12-15, antigravity): added

### T-006 · [M2] Repository configuration (phase.toml) & stack presets
- status: open
- owner: —
- priority: P1 · type: milestone · area: config
- goal: Declarative phase.toml discovery, validation, built-in python/rust/flutter/node presets, and phase init auto-detection
- summary: Add repository configuration parsing, built-in language presets for blocked commands, and automatic initialization.
- note (2026-12-15, antigravity): added

### T-007 · Implement built-in stack presets (python, rust, flutter, node) and edit-tool lists
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-006
- why: Avoid repeating boilerplate regexes in every repo's phase.toml (DEC-004).
- summary: Provide built-in command patterns for common tech stacks so repositories get sensible test and build guard rules with minimal config.
- depends: T-003
- files: src/presets.rs, tests/presets_tests.rs
- steps:
  1. Create src/presets.rs defining StackPreset enum (Python, Rust, Flutter, Node) with default blocked_in_code regexes (pytest, uv run pytest, cargo test, cargo clippy, cargo build, flutter test, flutter analyze, flutter build, npm test, vitest, jest, npm run build, dev check, dev build) and blocked_in_test regexes (release/app builds only).
  2. Include default edit-tool name lists for Claude Code (Edit, Write, MultiEdit, NotebookEdit) and Antigravity (edit_file, write_file) plus safe live-test edit allowlist patterns (TODO.md, DOSSIER/).
  3. Add tests in tests/presets_tests.rs confirming every preset regex compiles and matches realistic commands without false positives on git/ls/cat.
- accept: All built-in preset regexes compile cleanly and pass positive/negative match tests.
- verify: cargo test --test presets_tests
- note (2026-12-15, antigravity): added

### T-008 · Implement phase.toml schema, repo-root discovery, preset merging, and validation
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-006
- why: Give every repository a clean declarative config file (DEC-004) with clear exit-code-2 errors on bad regexes or fields.
- summary: Load, validate, and merge repository phase.toml settings with selected stack presets.
- depends: T-007
- files: src/config.rs, tests/config_tests.rs
- steps:
  1. Create src/config.rs with PhaseConfig serde struct (presets, target_branch defaulting to main, test_cmd, build_cmd, open_tasks_cmd, unmerged_cmd, live_check_cmd, blocked_in_code, blocked_in_test, block_edits_in_live_test defaulting to true, live_edit_allowlist, clean_ignore defaulting to TODO.md, TODO-archive.md and DOSSIER/ per DEC-010).
  2. Implement discover_config(start_dir) walking ancestors up to git root and returning Ok(None) cleanly when absent.
  3. Merge preset regexes with custom regexes into CompiledConfig, returning PhaseError::ConfigError (exit 2) with exact line/pattern details on invalid TOML or regex.
  4. Add tests in tests/config_tests.rs covering valid configs, preset merging, clean_ignore default and override, missing file (None), unknown fields, and bad regex errors.
- accept: Config discovery, preset merging, and validation pass all tests with exit code 2 on malformed configs.
- verify: cargo test --test config_tests
- note (2026-12-15, antigravity): added

### T-009 · Implement phase init auto-detecting project stacks and writing phase.toml
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: config
- milestone: T-006
- why: Make setting up phase in any new or existing software repository take one command.
- summary: Add the init command that inspects repository markers and generates a ready-to-edit phase.toml file.
- depends: T-008, T-005
- files: src/cmd/init.rs, src/cmd/mod.rs, tests/init_tests.rs
- steps:
  1. Create src/cmd/mod.rs and src/cmd/init.rs detecting presets from pyproject.toml (python), Cargo.toml (rust), flutter_app/pubspec.yaml or pubspec.yaml (flutter), and package.json (node).
  2. Render a clear commented phase.toml with detected presets and sensible default test_cmd/build_cmd placeholders, refusing to overwrite an existing phase.toml unless --force is passed.
  3. Wire init into CLI dispatch and add tests in tests/init_tests.rs covering multi-stack detection (e.g. Python+Rust+Flutter), --force, and existing-file refusal.
- accept: phase init generates valid, parseable phase.toml files matching detected stacks and passes integration tests.
- verify: cargo test --test init_tests
- note (2026-12-15, antigravity): added

### T-010 · [M3] Git inspection, OS file lock, atomic state & audit journal
- status: open
- owner: —
- priority: P1 · type: milestone · area: concurrency
- goal: Concurrency-safe shared state in git common dir with OS locking, atomic writes, HEAD SHA tracking, and linked-worktree support
- summary: Build the git helper layer, cross-platform file lock, atomic state persistence, and append-only audit journal shared across all worktrees.
- note (2026-12-15, antigravity): added

### T-011 · Implement git repo discovery, HEAD SHA, dirty status, and linked-worktree audit
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: concurrency
- milestone: T-010
- why: Bind test/build stamps to exact HEAD commits and support parallel subagents in linked worktrees (DEC-010, DEC-003, settles ASM-002).
- summary: Inspect git repository roots, shared common directories, current commit hashes, dirty files, and unmerged worktree branches.
- depends: T-003
- files: src/git.rs, tests/git_tests.rs
- steps:
  1. Create src/git.rs invoking git with CREATE_NO_WINDOW on Windows for repo_root, git_common_dir (--path-format=absolute where supported, fallback canonicalized), head_sha, current_branch, is_clean(ignore: &[pattern]) (git status --porcelain, skipping paths under the clean_ignore list per DEC-010), and unmerged_worktree_branches (parsing git worktree list --porcelain + merge-base --is-ancestor).
  2. Normalize Windows paths cleanly so main checkout and linked worktrees resolve the exact same <git-common-dir>/phase/ directory.
  3. Add integration tests in tests/git_tests.rs using real temp git repos and linked worktrees verifying identical common-dir resolution, dirty detection, that edits to ignored paths such as TODO.md and DOSSIER/ do not count as dirty, and unmerged worktree reporting.
- accept: All git inspection helpers work across main checkouts and linked worktrees on Windows and pass integration tests.
- verify: cargo test --test git_tests
- note (2026-12-15, antigravity): added

### T-012 · Implement cross-platform OS file lock and atomic file writes
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: concurrency
- milestone: T-010
- why: Prevent race conditions when multiple subagents or hooks access phase state concurrently (DEC-003).
- summary: Add an OS-level exclusive lock with busy retries and temp-file atomic writes so parallel agents never corrupt phase state.
- depends: T-003
- files: src/lock.rs, src/atomic.rs, tests/lock_atomic_tests.rs
- steps:
  1. Create src/lock.rs using LockFileEx (windows-sys) on Windows and flock (libc) on Unix with short jittered retries up to a bounded timeout before returning PhaseError::LockBusy (exit 3), releasing on Drop.
  2. Create src/atomic.rs writing bytes to a sibling temp file, syncing, and atomically replacing the target path (handling Windows replace semantics cleanly).
  3. Add tests in tests/lock_atomic_tests.rs verifying exclusive contention returns LockBusy and atomic writes survive overwrites cleanly.
- accept: OS locking and atomic replacement compile with zero unsafe panics and pass contention tests.
- verify: cargo test --test lock_atomic_tests
- note (2026-12-15, antigravity): added

### T-013 · Implement shared CycleState persistence and append-only audit journal in git common dir
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: concurrency
- milestone: T-010
- why: Give all linked worktrees and hooks one atomic source of truth plus an audit trail (DEC-003, DEC-008).
- summary: Store the active workflow phase, exclusions, commit stamps, and full transition history inside the shared git common directory.
- depends: T-011, T-012
- files: src/state.rs, tests/state_tests.rs
- steps:
  1. Create src/state.rs defining PhaseKind (Off, Code, Test, Build, LiveTest, Done), Stamp (sha, clean, at, command, report_path), CycleState (version, phase, cycle_id, started_at, excluded_ids, only_ids, test_stamp, build_stamp, live_stamp), and JournalEntry.
  2. Implement StateStore::open(common_dir) providing read_unlocked() (fast path for guard), mutate_locked(|state| ...) using OS lock + atomic write, and append_journal() writing JSONL to <common_dir>/phase/journal.jsonl.
  3. Add tests in tests/state_tests.rs verifying round-trip serialization, journal appending, and shared visibility between main repo and a linked git worktree.
- accept: State and journal persist atomically in git common dir and are identically visible from linked worktrees.
- verify: cargo test --test state_tests
- note (2026-12-15, antigravity): added

### T-014 · [M4] Deterministic state machine, command runner & gate transitions
- status: open
- owner: —
- priority: P1 · type: milestone · area: state-machine
- goal: Enforce CODE -> TEST -> BUILD -> LIVE_TEST -> DONE transitions with real command execution, HEAD SHA stamping, and owner escape hatches
- summary: Implement the command runner, transition gate checks, lifecycle commands, and stamped test/build/live-check runners.
- note (2026-12-15, antigravity): added

### T-015 · Implement cross-platform shell command runner with process-tree cleanup
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: state-machine
- milestone: T-014
- why: Execute phase.toml commands (test_cmd, build_cmd, open_tasks_cmd, live_check_cmd) safely without leaving orphan processes (DEC-011).
- summary: Run configured test, build, and gate commands reliably on Windows and Unix with clean output streaming and process cleanup.
- depends: T-003
- files: src/runner.rs, tests/runner_tests.rs
- steps:
  1. Create src/runner.rs executing shell commands through cmd /C on Windows (with CREATE_NO_WINDOW) and sh -c on Unix per DEC-011, supporting optional streaming to terminal or capturing stdout/stderr, and attaching Windows Job Objects (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE) so child trees die cleanly on exit.
  2. Return RunOutcome { exit_code, stdout, stderr, duration_ms } without panicking on non-UTF8 bytes (lossy decode).
  3. Add tests in tests/runner_tests.rs covering exit code 0, non-zero exit, stdout/stderr capture, and missing command handling.
- accept: Shell runner executes commands cleanly across platforms and passes all unit tests.
- verify: cargo test --test runner_tests
- note (2026-12-15, antigravity): added

### T-016 · Implement deterministic transition gate validators for all four phase boundaries
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: state-machine
- milestone: T-014
- why: Make it impossible to advance a phase when tasks are open, worktrees are unmerged, or HEAD changed after tests/builds (DEC-010).
- summary: Validate every condition required before advancing from CODE to TEST, TEST to BUILD, BUILD to LIVE_TEST, and LIVE_TEST to DONE.
- depends: T-008, T-013, T-015
- files: src/gates.rs, tests/gates_tests.rs
- steps:
  1. Create src/gates.rs with validate_advance(state, config, git) returning Ok(next_phase) or Err(GateRefused with exact unmet reasons).
  2. CODE -> TEST: verify current branch == target_branch, working tree is clean (honoring clean_ignore), unmerged_cmd (or built-in git unmerged worktrees check) reports zero unmerged branches, and open_tasks_cmd (if configured) returns no unexcluded open tasks.
  3. TEST -> BUILD: verify test_stamp exists, test_stamp.sha == current HEAD, and working tree is clean (honoring clean_ignore).
  4. BUILD -> LIVE_TEST: verify build_stamp exists, build_stamp.sha == current HEAD, and working tree is clean (honoring clean_ignore); LIVE_TEST -> DONE: verify live_stamp exists (from live_check_cmd or explicit confirmation when unconfigured).
  5. Add unit tests in tests/gates_tests.rs covering every passing gate, every refusal reason, automatic invalidation after a new commit or dirty edit, and no invalidation from edits to TODO.md or DOSSIER/.
- accept: Every gate transition passes only when all invariants hold and returns actionable GateRefused diagnostics otherwise.
- verify: cargo test --test gates_tests
- note (2026-12-15, antigravity): added

### T-017 · Implement lifecycle CLI commands (start, advance, back, set, off, exclude, status, log)
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: cli
- milestone: T-014
- why: Expose the full deterministic state machine and owner escape hatches (DEC-008) in human and JSON modes.
- summary: Wire all phase inspection, transition, exclusion, override, and audit-log commands into the CLI.
- depends: T-016, T-005
- files: src/cmd/lifecycle.rs, src/cmd/mod.rs, tests/lifecycle_tests.rs
- steps:
  1. Create src/cmd/lifecycle.rs implementing start (--exclude, --only), advance (running gates), back (--reason, invalidating test/build stamps and returning to CODE), set (<phase> --force --reason), off, exclude (<id> --remove), status (showing phase, HEAD stamp freshness, next-gate blockers), and log (--limit reading journal.jsonl).
  2. Ensure every mutating command acquires the OS lock and appends a structured JournalEntry.
  3. Wire commands in src/cmd/mod.rs and add integration tests in tests/lifecycle_tests.rs testing both human and --json output.
- accept: All lifecycle commands enforce gates, record journal entries, support owner overrides, and pass integration tests.
- verify: cargo test --test lifecycle_tests
- note (2026-12-15, antigravity): added

### T-018 · Implement phase run (test, build, live-check) with HEAD stamping and automatic build bounce-back
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: state-machine
- milestone: T-014
- why: Automate steps 3-6 stamping so green runs bind directly to current HEAD and build errors immediately return to step 2 (DEC-010).
- summary: Execute the repository's configured test, build, or live-check command, stamp the current commit on success, and automatically bounce build failures back to CODE.
- depends: T-016, T-005
- files: src/cmd/run.rs, src/cmd/mod.rs, tests/run_tests.rs
- steps:
  1. Create src/cmd/run.rs implementing run test (only allowed in TEST phase; stamps test_stamp with HEAD SHA on exit 0; leaves TEST open on failure), run build (only allowed in BUILD phase with valid test_stamp on current HEAD; stamps build_stamp on exit 0; automatically transitions phase back to CODE and clears stamps on non-zero exit), and run live-check (only allowed in LIVE_TEST; stamps live_stamp on exit 0).
  2. Refuse with exit code 1 and clear hint if run in the wrong phase or if HEAD drifted since tests passed.
  3. Add integration tests in tests/run_tests.rs verifying stamping, wrong-phase refusal, HEAD-drift refusal, and automatic BUILD -> CODE bounce-back.
- accept: phase run test/build/live-check enforce phase preconditions, stamp current HEAD, bounce build failures to CODE, and pass all tests.
- verify: cargo test --test run_tests
- note (2026-12-15, antigravity): added

### T-019 · [M5] Fast phase guard PreToolUse hook engine
- status: open
- owner: —
- priority: P1 · type: milestone · area: hooks
- goal: Sub-10ms PreToolUse hook enforcing phase rules across Claude Code and Antigravity without blocking unrelated repos
- summary: Build the fast hook parser, phase-enforcement rule engine, and stdin/stdout guard command.
- note (2026-12-15, antigravity): added

### T-020 · Implement Claude Code and Antigravity PreToolUse JSON payload parser
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: hooks
- milestone: T-019
- why: Let one guard engine enforce rules across both AI harnesses cleanly (DEC-009).
- summary: Parse PreToolUse tool-call JSON payloads from both Claude Code and Antigravity into a normalized internal action.
- depends: T-003
- files: src/guard/parse.rs, src/guard/mod.rs, tests/guard_parse_tests.rs
- steps:
  1. Create src/guard/mod.rs and src/guard/parse.rs defining HookAction (ShellCommand{tool, command}, FileEdit{tool, path}, Other{tool}).
  2. Parse Claude Code PreToolUse JSON (tool_name + tool_input.command / tool_input.file_path / tool_input.notebook_path) and Antigravity PreToolUse JSON (tool_name + tool_input.CommandLine / tool_input.Path / tool_input.TargetFile) plus graceful fallback on empty or unknown JSON.
  3. Add unit tests in tests/guard_parse_tests.rs covering Bash, PowerShell, run_command, Edit, Write, MultiEdit, NotebookEdit, edit_file, write_file, and unknown tools.
- accept: Parser normalizes both Claude Code and Antigravity PreToolUse payloads cleanly without panicking on malformed input.
- verify: cargo test --test guard_parse_tests
- note (2026-12-15, antigravity): added

### T-021 · Implement per-phase guard decision engine for commands and source edits
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: hooks
- milestone: T-019
- why: Block premature tests/builds and mid-live-test code edits before they run (DEC-009).
- summary: Evaluate whether a requested shell command or file edit is allowed in the active workflow phase.
- depends: T-020, T-008, T-013
- files: src/guard/rules.rs, tests/guard_rules_tests.rs
- steps:
  1. Create src/guard/rules.rs evaluating Decision (Allow | Block{reason, hint}) from (HookAction, PhaseKind, CompiledConfig, CycleState, head_sha, is_clean).
  2. Implement rules: Off/Done or missing config -> Allow; Code -> block ShellCommand matching blocked_in_code; Test -> allow tests & edits, block ShellCommand matching blocked_in_test; Build -> block builds if test_stamp missing or sha != head_sha or dirty; LiveTest -> block FileEdit when block_edits_in_live_test is true unless path matches live_edit_allowlist (TODO.md, DOSSIER/, temp logs).
  3. Always allow 'phase ...' commands themselves so agents can inspect status or advance phases.
  4. Add exhaustive matrix tests in tests/guard_rules_tests.rs covering every phase x action combination.
- accept: Guard rules match every phase invariant and pass exhaustive matrix tests.
- verify: cargo test --test guard_rules_tests
- note (2026-12-15, antigravity): added

### T-022 · Wire phase guard command reading stdin JSON and emitting harness refusal responses
- status: open
- owner: —
- priority: P1 · difficulty: 1 · type: feature · area: hooks
- milestone: T-019
- why: Provide the drop-in PreToolUse command invoked by Claude Code and Antigravity hooks, blocking in the harness-native way and never trapping sessions on its own errors (DEC-009).
- summary: Connect stdin parsing and rule evaluation to the phase guard CLI command with fast startup and clear refusal messages.
- depends: T-021, T-005
- files: src/cmd/guard.rs, src/cmd/mod.rs, tests/guard_cmd_tests.rs
- steps:
  1. Create src/cmd/guard.rs reading stdin, resolving config and unlocked state, running evaluate(), and on Block emitting the harness-native refusal per DEC-009: for Claude Code exit 0 with hookSpecificOutput permissionDecision deny JSON and the reason (never exit 1, which Claude Code treats as non-blocking); for Antigravity its documented blocking response. Allow is exit 0 with no output.
  2. Fail open (exit 0 plus a one-line stderr warning) when there is no phase.toml, the phase is Off or Done, or on any internal error: invalid phase.toml, unreadable or corrupt state, git errors, or malformed stdin. The guard must never return DEC-006 exit codes 1, 2 or 3.
  3. Add integration tests in tests/guard_cmd_tests.rs piping JSON into the compiled phase binary across all phases, asserting deny JSON on blocks, exit 0 on allows, and exit 0 fail-open for a broken phase.toml, corrupt state file, and malformed stdin.
- accept: phase guard blocks forbidden actions per phase with harness-native deny output, fails open on every internal error and outside active cycles, and passes integration tests.
- verify: cargo test --test guard_cmd_tests
- note (2026-12-15, antigravity): added

### T-023 · [M6] Harness installers (hooks, skill, agents) & shell completions
- status: open
- owner: —
- priority: P2 · type: milestone · area: hooks
- goal: One-command onboarding for Claude Code and Antigravity hooks, skills, AGENTS.md rules block, and shell completions
- summary: Add safe installers for Claude Code and Antigravity hooks, shared workflow skills, managed AGENTS.md rules, and shell completions.
- note (2026-12-15, antigravity): added

### T-024 · Implement phase hooks install/uninstall/status for Claude Code and Antigravity
- status: open
- owner: —
- priority: P2 · difficulty: 1 · type: feature · area: hooks
- milestone: T-023
- why: Make wiring deterministic hooks into any repo a single safe command alongside todo and dossier (DEC-007).
- summary: Safely install, inspect, and remove phase guard and status hooks in Claude Code and Antigravity config files without disturbing existing hooks.
- depends: T-005, T-012
- files: src/cmd/hooks.rs, src/cmd/mod.rs, tests/hooks_tests.rs
- steps:
  1. Create src/cmd/hooks.rs supporting install, uninstall, and status with --harness claude|antigravity|all.
  2. For Claude Code (.claude/settings.json): merge _managed_by='phase' entries into PreToolUse (Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit -> phase guard) and SessionStart (phase status) preserving all existing todo/dossier/user hooks.
  3. For Antigravity (.agents/hooks.json): merge _managed_by='phase' PreToolUse and SessionStart entries cleanly using atomic writes.
  4. Add tests in tests/hooks_tests.rs verifying idempotent install, preservation of pre-existing todo/dossier hooks, and clean uninstall.
- accept: phase hooks install/uninstall is idempotent, preserves existing todo and dossier hooks, and passes all tests.
- verify: cargo test --test hooks_tests
- note (2026-12-15, antigravity): added

### T-025 · Implement phase skill install/uninstall with embedded delivery-workflow SKILL.md
- status: open
- owner: —
- priority: P2 · difficulty: 1 · type: feature · area: hooks
- milestone: T-023
- why: Give every agent the exact command playbook and subagent brief template so they work smoothly with phase gates (DEC-007).
- summary: Embed a concise workflow playbook skill and install it into Claude Code and Antigravity skill directories.
- depends: T-005
- files: src/cmd/skill.rs, src/assets/SKILL.md, tests/skill_tests.rs
- steps:
  1. Author src/assets/SKILL.md documenting the 5-state cycle, exact phase commands per step, subagent CODE-ONLY brief template, and owner escape hatches.
  2. Create src/cmd/skill.rs installing/uninstalling via include_str! to .claude/skills/phase/SKILL.md and .agents/skills/phase/SKILL.md (--harness claude|antigravity|all).
  3. Add tests in tests/skill_tests.rs verifying install, overwrite/update, and uninstall.
- accept: phase skill install/uninstall writes and removes valid SKILL.md files for both harnesses cleanly.
- verify: cargo test --test skill_tests
- note (2026-12-15, antigravity): added

### T-026 · Implement phase agents install/check for AGENTS.md and shell completions
- status: open
- owner: —
- priority: P2 · difficulty: 1 · type: feature · area: cli
- milestone: T-023
- why: Match todo and dossier ergonomics so every agent sees phase instructions in AGENTS.md and terminal users get tab completion.
- summary: Add a managed rules block installer for AGENTS.md and tab-completion script generation for PowerShell, Bash, Zsh, and Fish.
- depends: T-005
- files: src/cmd/agents.rs, src/cmd/completions.rs, tests/agents_completions_tests.rs
- steps:
  1. Create src/cmd/agents.rs implementing install and check for a managed <!-- phase:begin -->...<!-- phase:end --> block in AGENTS.md (replacing in place if present, appending if absent, without touching todo/dossier blocks).
  2. Create src/cmd/completions.rs generating completion scripts for powershell, bash, zsh, fish, and elvish via clap_complete.
  3. Add tests in tests/agents_completions_tests.rs covering fresh AGENTS.md, updating an existing block, check drift exit code 1, and completions output.
- accept: phase agents install/check and phase completions work cleanly and pass all tests.
- verify: cargo test --test agents_completions_tests
- note (2026-12-15, antigravity): added

### T-027 · [M7] End-to-end verification, docs & MusicDownloader integration
- status: open
- owner: —
- priority: P2 · type: milestone · area: testing
- goal: Full temp-repo lifecycle e2e suite, complete user/agent docs, release binary on PATH, and verified MusicDownloader onboarding
- summary: Prove the whole delivery cycle end to end, document the tool, build the release binary, and verify it live on MusicDownloader.
- note (2026-12-15, antigravity): added

### T-028 · Write full end-to-end delivery lifecycle and linked-worktree integration test suite
- status: open
- owner: —
- priority: P2 · difficulty: 1 · type: feature · area: testing
- milestone: T-027
- why: Prove every command, gate, HEAD stamp, build bounce-back, and guard block works together as a real compiled binary.
- summary: Exercise the entire CODE -> TEST -> BUILD -> LIVE_TEST -> DONE flow end to end against a temporary git repository and linked worktree.
- depends: T-009, T-017, T-018, T-022, T-024
- files: tests/e2e_lifecycle.rs
- steps:
  1. Create tests/e2e_lifecycle.rs spinning up a temp git repo with a linked worktree and a fake test/build/live-check script.
  2. Drive the compiled phase binary through: init -> start -> guard blocks test & build in CODE -> linked worktree commit unmerged blocks advance -> merge worktree -> advance to TEST -> run test fails -> fix & commit -> run test passes -> guard blocks build on dirty/new commit -> re-run test -> advance to BUILD -> run build fails bounces automatically to CODE -> fix, re-test, build passes -> advance to LIVE_TEST -> guard blocks source edits while allowing TODO.md -> run live-check passes -> advance to DONE.
  3. Assert journal.jsonl contains the complete ordered audit trail and zero leftover lock files.
- accept: Full compiled-binary e2e lifecycle test passes cleanly on Windows.
- verify: cargo test --test e2e_lifecycle
- note (2026-12-15, antigravity): added

### T-029 · Expand README.md and write AGENTS.md and CLAUDE.md for phase repository
- status: open
- owner: —
- priority: P2 · difficulty: 1 · type: chore · area: cli
- milestone: T-027
- why: Make phase self-documenting for both people and AI agents, matching sibling repos todo and dossier.
- summary: Document how to configure, run, and integrate phase across repositories and set up repository rules for future contributors.
- depends: T-024, T-025, T-026
- files: README.md, AGENTS.md, CLAUDE.md
- steps:
  1. Expand the existing stub README.md covering purpose, comparison with todo and dossier, quick start (init, hooks install, skill install, start/run/advance), phase.toml schema + presets, and exit codes (including the phase guard exception from DEC-009).
  2. Write AGENTS.md with repo build/test commands, zero-panic clippy rules, and embedded todo + dossier + phase agent blocks.
  3. Write CLAUDE.md referencing @AGENTS.md and session-start commands.
- accept: README.md, AGENTS.md, and CLAUDE.md accurately reflect all implemented commands and pass phase agents check.
- verify: cargo test && cargo clippy --all-targets -- -D warnings
- note (2026-12-15, antigravity): added

### T-030 · Build release phase.exe, verify live Antigravity/Claude hooks, and write MusicDownloader example config
- status: open
- owner: —
- priority: P2 · difficulty: 1 · type: chore · area: hooks
- milestone: T-027
- why: Settle ASM-001 with live hook verification and make adopting phase in MusicDownloader a one-step drop-in.
- summary: Produce the optimized release binary, verify real hook enforcement in Antigravity and Claude Code, and prepare the MusicDownloader configuration template.
- depends: T-028, T-029
- files: docs/musicdownloader-example.toml, tests/hook_compat_tests.rs
- steps:
  1. Author docs/musicdownloader-example.toml showing exact phase.toml wiring to uv run music-dl dev check, dev build-all, dev merge-worktrees --audit, dev live-report, and todo list --status open --json.
  2. Add tests/hook_compat_tests.rs validating docs/musicdownloader-example.toml parses cleanly with PhaseConfig and verifying live Antigravity and Claude PreToolUse payload compatibility.
  3. Build cargo build --release and verify phase.exe --version, cargo fmt --check, cargo clippy --all-targets -- -D warnings, and full cargo test pass.
- accept: Release binary builds cleanly, MusicDownloader example config validates, live hook compatibility is verified, and all checks pass.
- verify: cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
- note (2026-12-15, antigravity): added
