//! Implementation of `phase test-changed` (T-185, M23).
//!
//! The command a project puts in `test_cmd`. It builds the [`FileUniverse`] of
//! the checkout, discovers the projects of every registered stack
//! ([`select::registry`]), selects the units to run, runs them (streaming the
//! output), records every result in the pass store and prints a
//! `PHASE-STEP <id> skipped 0` line for each skipped unit, so `phase run
//! test` sees every unit.
//!
//! Traced selection (M25, T-204, DEC-044): when `[test_select] tracer` is not
//! `off` and the system's tracer passes its check, a unit is skipped only when
//! nothing its last traced pass observed has changed
//! ([`select::engine::select_traced`]); a unit whose last pass was not traced
//! always runs. Every selected unit runs alone through [`Tracer::run`]
//! ([`StackRunner::unit_command`]), up to `[test_select] jobs` at a time, each
//! with its own log folder under `<phase_dir>/test-select/trace/`; its trace
//! is normalized and digested and recorded with its pass. A stack that cannot
//! run one unit alone yet runs its units untraced, and they always run.
//!
//! Shared calls (T-329, DEC-078): the selected test files of a Flutter package
//! run in one `flutter test` call ([`StackRunner::shared_commands`]) through
//! [`Tracer::run_split`], and each file still gets its own result, trace and
//! pass record. A file observed what its own processes observed and what the
//! shared ones (the Flutter tool and the compiler) did, except the Dart sources
//! that only other test files of the package import. When the trace cannot be
//! split, every file gets everything the call observed. The Dart sources are
//! still divided by imports then, except those that a test program read while it
//! ran (T-397); when the tracer does not know the test programs, none is left
//! out. A file that fails runs again alone; a file marked serial never joins a
//! call.
//!
//! Shared Vitest calls (T-364, DEC-084): the Vitest files of a project share a
//! call too, split by worker process ([`Tracer::run_split_by_worker`]) and by
//! what Vitest itself says about its files ([`StackRunner::split_shared`]). A
//! source that Vitest loaded for some test files belongs to exactly those,
//! everything else that the call observed belongs to every file of it. A file
//! about which the call does not say this (browser mode, threads, no isolation)
//! gets no record from it and runs in a call of its own afterwards; one line per
//! reason says how many do. While a shared Vitest call runs, no other call of its
//! project does, since each one already uses every core.
//!
//! One at a time (T-378): two units of the parallel batch that used one path,
//! which at least one of them wrote, are marked serial with that path, and a
//! warning names it. What `[test_select] ignore` or `shared_files` matches, the
//! lock file of a Python environment, the cache of uv, the cache and
//! results of Vitest and [`HARMLESS_FILES`] are no clash. A mark
//! whose path is no clash any more is lifted when its unit runs next, and so is
//! a mark of an older phase, which has no path ([`Plan::serial_cause`]).
//! Separate Vitest calls of a project all write the files of Vitest itself, which
//! says nothing about their tests. So a Vitest file whose clash was found in a call
//! of its own is offered to the shared call again ([`Plan::is_offered`]), and it
//! loses the mark when its own processes use no path of the mark there (GitHub #71).
//!
//! Folders that pytest lists (T-375, DEC-085, refined by GitHub #78 / DEC-098):
//! pytest and the import system list the folders above a test file at every
//! start, which says nothing about the test. The raw logs of the tracer tell
//! what the pytest process listed and what the programs around it did
//! ([`split_off_pytest`]), and the pytest plugin notes which folders other code
//! inside pytest actually listed ([`python_run::read_listings`]). Where only
//! pytest listed a folder, its digest leaves out the names of other test files
//! ([`WITHOUT_TESTS`]), and a file that another unit writes there is no clash;
//! the word rule ([`PytestListings::could_look_into_folders`]) decides only as
//! a fallback when the plugin gave no listings or the pytest process read a
//! repository `.pyd` or `.dll` outside `site-packages`
//! ([`is_repo_compiled_code`]). Records without the `WITHOUT_TESTS` form come
//! from an older phase and are selected once more by the next new file. So a
//! new test file selects only itself and the tests that really list the folder.
//!
//! Fails only under the tracer (T-348): a unit that failed under the tracer and
//! passed without it always runs. Later runs start it once, untraced, beside
//! the other units. It is tried under the tracer again with `--all` and
//! `--audit`, by another version of phase, and when its own test file or test
//! executable changed ([`skips_tracer`]).
//!
//! Rust (T-205): the selected targets of each project are built once,
//! untraced ([`RustBuild::build`]); each unit then runs its test executable
//! directly under the tracer. A compiled test binary reads no source files,
//! so the files its dep-info lists (with its executable and the manifests,
//! [`RustBuild::unit_inputs`]) are added to its trace as read, and so are what
//! the build scripts read and cargo's settings files (T-399). A record without
//! these is of an older phase, and its unit runs once. What cargo made in the
//! target folder counts by these inputs and not by content ([`CargoOutputs`],
//! T-376), so no unit runs only because the folder is missing. A failed build
//! fails every selected unit of its package. Doc tests run untraced; a doc unit
//! that ran none is recorded with the files of its workspace as its inputs, and
//! any other one always runs ([`doc_inputs`], T-357). Every
//! unit test of a library belongs to one unit: the unit of its module, else
//! the rest unit `rust:<pkg>:lib` (T-352). The report names the tests of the
//! rest unit that lie in a module, and with `--all` and `--audit` the module
//! units that no test belongs to.
//!
//! Same program (T-403, DEC-090): nearly every source is in every Rust test program,
//! but a change leaves most programs as they were. After the builds and before a test
//! starts, a unit that was selected because something changed is skipped when its
//! program, how it starts and everything it observed while it ran at its last pass
//! are the same ([`TracedRuns::same_programs`]). Its record then gets the inputs of
//! the new build, so the next selection skips it without a build. `--dry-run` builds
//! nothing, so it still names these units as selected. `--audit` runs them, and one
//! that fails is `MISSED`; `--all` runs them too.
//!
//! First run (DEC-054): a unit without a pass record that did not fail runs
//! only when one of its static inputs changed since the base (the cycle's
//! start commit, else the merge-base with the target branch); otherwise it is
//! skipped without a record ([`no_history_base`]).
//!
//! Test files only the runner knows (T-354, DEC-081): before it looks for units,
//! a run asks the project's own runner which files it runs as tests
//! ([`StackRunner::list_test_files`]), always with `--all` and `--audit`, else
//! when the file names, the configs, the lock files or the toolchain changed
//! since the last answer. The pass store keeps the answer, and the graph gives
//! every file in it a unit. `--dry-run` and `--explain` start no runner: they use
//! the last answer and say when it is out of date. A runner that cannot list is a
//! warning, and `--all` and `--audit` then say that it is not proven that every
//! test file was found. Such a failure is not kept, so the next run asks again.
//!
//! Without a tracer (`tracer = "off"`, or the check fails) every unit runs,
//! untraced as before, with the warning `warning: no tracer (<reason>):
//! every unit runs`; there is no static-only guess.
//!
//! - `--dry-run` prints the selection and runs nothing. When a changed file
//!   selects every unit of a Dart project and reaches at least one of them
//!   only through `flutter_test_config.dart`, it prints a hint naming the
//!   config file and its import.
//! - `--explain <path>...` prints every unit that has the path among its
//!   inputs and why: for a unit with a traced pass what it observed (`read
//!   it`, `listed its folder`, or `listed its folder (*.txt)` for a search that
//!   finds the path, `looked for it while it was missing`, `compiled it`, `wrote
//!   it`) and `static import` from the graph, else the static input, together
//!   with the shortest import path when the stack computes one. It then lists
//!   the units that always run (`untraceable: <reason>`, `no traced pass yet`).
//!   For a path that `[test_select] ignore` matches it names the entry that
//!   leaves it out. It runs nothing either.
//! - `--all` selects every unit.
//! - `--audit` (T-208) computes the selection, then runs every unit traced and
//!   records the results as a normal run. Each unit that failed although the
//!   selection would have skipped it is printed as `MISSED <unit>`; each
//!   failing selected unit is printed as `failed <unit>  (it was selected)`.
//!   Any failing unit makes the exit code 1. With no missed unit the audit
//!   also prints `audit: no failing unit was outside the selection (<n>
//!   selected, <m> skipped)`.
//!

//! Queue (T-368): a run selects before it takes its turn in the machine-wide
//! queue. With no unit selected and every list of test files up to date it starts
//! nothing, so it reports without waiting; `--all` and `--audit` always queue.
//! After a wait everything is read and selected again.
//!
//! Mark (DEC-079): a run that starts tests appends what it picked to the file
//! in [`SELECTION_PATH_VAR`], when `phase run test` set it, see
//! [`select::mark`]. An audit also writes [`LastAudit`]. A file that cannot be
//! written is a warning, never a failure.
//!
//! Expected time (T-508): a run estimates its end from the recorded times of the
//! selected units ([`select::estimate`]), prints it and reports it to the queue,
//! once at the start and again when the tests start. The report compares it with
//! the time the run took. `--dry-run --json` has it as `expected_seconds`, and a
//! run that waits for its turn shows it in the queue (T-511).
//!
//! Slow tests (T-509): a test command that runs far longer than usual is named in
//! a warning and reported to the queue ([`UnitWatch`]). It is never stopped.
//!
//! Task checks (T-386, DEC-087): every run adds the ID of every pending task
//! check that it covered to the file `phase run test` named, see
//! [`select::covered`], so these tests do not run a second time, and says why
//! each other check runs again.
//!
//! Exceptions (DEC-079): the units of a stack with an accepted
//! `[[test_select.exception]]` are left out, because the project runs them
//! itself; one line of the report says so.
//!
//! Phase rule: running tests is refused in `CODE`; `--dry-run` and
//! `--explain` are allowed in every phase. With no cycle running (`OFF` or
//! `DONE`) everything is allowed.
//!
//! The exit code is 1 when any unit failed and 0 otherwise. The report of a
//! failed run is still printed (see [`Report::with_failure`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde_json::{Value, json};

use crate::accepted;
use crate::atomic::write_atomic_str;
use crate::cli::TestChangedArgs;
use crate::cmd::retry_alone::{RETRY_ALONE_VAR, RUN_STARTED_AT_VAR};
use crate::cmd::run::{RunLength, TEST_ALL_VAR, TurnOptions, take_turn_for};
use crate::cmd::version::VERSION;
use crate::cmd::{Ctx, Report};
use crate::config::{self, CompiledConfig, PhaseConfig, TestSelectException, TracerMode};
use crate::error::PhaseError;
use crate::git::Repo;
use crate::queue::{self, Progress, SlowTest, Target};
use crate::runner::{self, Echo, RunOptions, RunOutcome, StartFailure};
use crate::select::covered::{CheckFiles, Proof, passed_units};
use crate::select::dart_run::{shared_only_pubspec, without_tool_inputs};
use crate::select::engine::{
    NoHistoryBase, PathFolders, TraceContext, changed_paths, select_since, select_traced_since,
    traced_inputs,
};
use crate::select::estimate::{self, Estimate, estimate};
use crate::select::js::NODE_KIND;
use crate::select::js_run::{JsRunner, JsRunnerKind};
use crate::select::mark::{LastAudit, Mark, SELECTION_PATH_VAR};
use crate::select::python::{
    PytestListings, WITHOUT_TESTS, folders_to_test, is_repo_compiled_code,
};
use crate::select::python_run;
use crate::select::rule;
use crate::select::rust_run::{
    CargoOutputs, DOC_SEARCH_PATTERNS, JudgedOutputs, RunFindings, RustBuild, RustRunner,
    UnitInputs, doc_inputs, format_step_line,
};
pub use crate::select::store::TRACER_ONLY_FAILURE_REASON;
use crate::select::store::{
    CLASH_RULE, ClashKind, OtherClash, PassRecord, PassStore, RunTimes, STORE_DIR, SerialCause,
    TestList, TracedPass, TracedPassInput, timestamp_now,
};
use crate::select::trace::{
    self, DigestContext, EnvSnapshot, Normalizer, Observation, SplitTrace, TraceLog, TraceRoots,
    Tracer,
};
use crate::select::watch::{Limits, Running, Watch};
use crate::select::{
    self, Choice, Deps, FileUniverse, ListRequest, PassedUnit, Project, Reason, Selection,
    SharedCommand, Stack, StackEntry, TestFiles, TestUnit, UnitCommand, UnitResult, default_ignore,
    digest, in_dir, is_ignored, is_left_out,
};
use crate::state::{CycleState, PhaseKind, StateStore};

/// The command name in the JSON envelope.
const COMMAND: &str = "test-changed";

/// A placeholder `live_check_cmd` for the built-in config used when a
/// repository has no `phase.toml` (the field is required, the command is not
/// used).
const NO_CONFIG_LIVE_CHECK: &str = "true";

/// The folder under `<phase_dir>/test-select/` that holds the log folder of
/// every traced unit run.
pub const TRACE_DIR: &str = "trace";

/// Why a unit runs although the tracer works: its last pass was not traced,
/// so nothing it observed is known (DEC-044).
pub const NOT_TRACED_REASON: &str = "its last pass was not traced";

/// Why a Rust unit runs although nothing in its record changed: an older phase
/// made the record, without what the build scripts read and cargo's settings
/// files (T-399). The new record has them.
pub const NO_BUILD_INPUTS_REASON: &str =
    "its last pass was recorded without the inputs of build scripts and cargo's settings";

/// Note printed when every unit is selected because older pass records lack a
/// stored environment variable map and carry a different digest (T-340).
pub const OLD_ENV_DIGEST_NOTE: &str = "Note: pass records from before the update have another environment digest, so every unit runs once.";

/// The most names one line of the report about lib units holds; `--json` has
/// all of them.
const MAX_NAMES: usize = 10;

/// The most uncovered task checks listed in the human report; `--json` has all
/// of them.
const MAX_NOT_COVERED_SHOWN: usize = 5;

/// The shortest time between two additions to the pass store while traced units
/// finish ([`PassStore::add`]). Its main file is always written at the end.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);
/// The time until the next addition is at least this many times as long as the
/// last one took. Most take a few milliseconds, but now and then one writes the
/// main file again, and this keeps that at about 5 percent of a run at most
/// (GitHub #51). A run that is stopped loses the passes since the last addition.
const SAVE_PAUSE_FACTOR: u32 = 20;

/// The folder in that of a unit run that holds the raw logs of the tracer.
const LOG_DIR: &str = "log";

/// How many characters of a command that could not be started are shown.
const MAX_COMMAND_SHOWN: usize = 200;

/// Makes the tracer that traces the unit runs. It is called once for the
/// check and once in every thread that runs units, so a tracer need not be
/// shared between threads. [`run`] uses [`trace::tracer`].
pub type TracerFactory = dyn Fn() -> Box<dyn Tracer> + Sync;

/// Runs one unit command without the tracer (used by the retry ladder when a
/// unit fails alone under the tracer). [`run`] uses [`runner::run_shell`].
pub type UntracedRunner = dyn Fn(&str, &RunOptions) -> Result<RunOutcome, PhaseError> + Sync;

/// Runs `phase test-changed` with the tracer of this system.
pub fn run(args: &TestChangedArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    run_with_tracer(args, ctx, &trace::tracer)
}

/// Runs `phase test-changed` with the tracers that `tracers` makes and the
/// real shell runner for untraced retries.
pub fn run_with_tracer(
    args: &TestChangedArgs,
    ctx: &Ctx,
    tracers: &TracerFactory,
) -> Result<Report, PhaseError> {
    run_with_runners(args, ctx, tracers, &runner::run_shell)
}

/// Runs `phase test-changed` with custom traced and untraced runners.
pub fn run_with_runners(
    args: &TestChangedArgs,
    ctx: &Ctx,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
) -> Result<Report, PhaseError> {
    run_with_limits(args, ctx, tracers, untraced, Limits::default())
}

/// [`run_with_runners`] with other limits for a slow test.
pub fn run_with_limits(
    args: &TestChangedArgs,
    ctx: &Ctx,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
    limits: Limits,
) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let store = StateStore::from_repo(&repo);
    let explaining = !args.explain.is_empty();
    let runs_tests = !args.dry_run && !explaining;
    let load = || {
        let state = store.read_unlocked()?;
        if runs_tests && state.phase == PhaseKind::Code {
            return Err(code_refusal());
        }
        let config = load_config(&repo, state.phase)?;
        Ok((state, config))
    };
    let build = |state: &CycleState, config: &CompiledConfig, all: bool, asking: Asking| {
        let no_history = if all {
            None
        } else {
            no_history_base(&repo, state, config)
        };
        let left_out = accepted_exceptions(&repo, state, config);
        let tracing = Tracing::decide(config, tracers);
        Plan::build(&repo, config, all, asking, tracing, no_history, left_out)
    };
    // A refused run never waits.
    let (state, config) = load()?;
    let all = requests_all(args, std::env::var_os(TEST_ALL_VAR).as_deref());
    if !runs_tests {
        let _ignore_env = trace::with_ignore_env(config.test_select_ignore_env());
        let plan = build(&state, &config, all, Asking::Never)?;
        return Ok(if explaining {
            explain_report(&plan, &args.explain)
        } else {
            dry_run_report(&plan, all, config.test_jobs())
        });
    }

    let take_turn = |length: RunLength| {
        let options = TurnOptions {
            target: Target::TestChanged,
            no_wait: args.no_wait,
            alone: false,
            priority: args.priority,
            length,
        };
        take_turn_for(ctx, &repo, &store, &options)
    };
    // Only a run that starts something queues (DEC-083, T-368). After the turn
    // everything is read again, because it may have changed during the wait.
    // `turn` holds the seat until the report is done.
    let (mut plan, jobs, turn, _ignore_env) = if all || args.audit {
        let turn = take_turn(RunLength::OfSelection { all: true })?;
        let (state, config) = load()?;
        let ignore_env = trace::with_ignore_env(config.test_select_ignore_env());
        let plan = build(&state, &config, all, Asking::Always)?;
        (plan, config.test_jobs(), Some(turn), ignore_env)
    } else {
        let head = repo.head_sha().ok();
        let ignore_env = trace::with_ignore_env(config.test_select_ignore_env());
        let first = build(&state, &config, all, Asking::Never)?;
        if first.has_nothing_to_run() {
            (first, config.test_jobs(), None, ignore_env)
        } else {
            drop(ignore_env);
            let expected = estimate_plan(&first, &first.store, config.test_jobs());
            let turn = take_turn(RunLength::Seconds(
                expected.map(|expected| expected.seconds),
            ))?;
            let (new_state, new_config) = load()?;
            let ignore_env = trace::with_ignore_env(new_config.test_select_ignore_env());
            // A unit can also depend on files that git does not list. Nothing
            // here compares those, so a run that waited always selects again.
            let is_same = turn.waited_ms == 0
                && first.lists_are_current()
                && repo.head_sha().ok() == head
                && new_state == state
                && new_config.raw == config.raw
                && first.has_same_files(&repo)?;
            let plan = if is_same {
                first
            } else {
                build(&new_state, &new_config, all, Asking::WhenChanged)?
            };
            (plan, new_config.test_jobs(), Some(turn), ignore_env)
        }
    };

    plan.slow_limits = limits;
    let mut report = if args.audit {
        run_audit(&repo, ctx, plan, tracers, untraced, jobs)?
    } else {
        run_selected(&repo, ctx, plan, all, tracers, untraced, jobs)?
    };
    report.data["waited_ms"] = json!(turn.as_ref().map_or(0, |turn| turn.waited_ms));
    Ok(report)
}

/// True when `phase test-changed` should select every unit: either `--all` was
/// passed on the command line or `phase run test --all` set [`TEST_ALL_VAR`]
/// to a non-empty value other than `"0"` (ignored under `--audit`, which
/// compares its own selection against all units).
fn requests_all(args: &TestChangedArgs, env: Option<&OsStr>) -> bool {
    args.all || (!args.audit && env.is_some_and(|value| !value.is_empty() && value != "0"))
}

/// Whether the unit runs are traced.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Tracing {
    /// The tracer works: every unit that can run alone runs traced.
    On,
    /// No tracer, for this reason: every unit runs untraced.
    Off(String),
}

impl Tracing {
    /// `Off` when `[test_select] tracer = "off"` or the tracer's check fails.
    fn decide(config: &CompiledConfig, tracers: &TracerFactory) -> Self {
        if config.tracer_mode() == TracerMode::Off {
            return Tracing::Off("tracer = off".to_string());
        }
        match tracers().check() {
            Ok(()) => Tracing::On,
            Err(reason) => Tracing::Off(reason),
        }
    }

    fn traced(&self) -> bool {
        matches!(self, Tracing::On)
    }

    /// The no-tracer warning, `None` when the tracer works.
    fn warning(&self) -> Option<String> {
        match self {
            Tracing::On => None,
            Tracing::Off(reason) => Some(format!("warning: no tracer ({reason}): every unit runs")),
        }
    }
}

/// The refusal of a test run in `CODE`.
fn code_refusal() -> PhaseError {
    PhaseError::gate_refused("`phase test-changed` runs tests, which are not allowed in phase CODE")
        .with_hint(
            "tests run in phase TEST: finish the code, then `phase advance`; `--dry-run` and `--explain` work in every phase",
        )
        .with_fix("phase advance")
}

/// The configuration to use: the frozen accepted copy while a cycle runs, else
/// the working `phase.toml`, else a built-in default (a repository without
/// `phase.toml` can still use `phase test-changed`).
fn load_config(repo: &Repo, phase: PhaseKind) -> Result<CompiledConfig, PhaseError> {
    if !matches!(phase, PhaseKind::Off | PhaseKind::Done)
        && let Some(config) = accepted::load_accepted(repo)?
    {
        return Ok(config);
    }
    if let Some(config) = config::load_discovered(repo.root())? {
        return Ok(config);
    }
    CompiledConfig::compile(PhaseConfig {
        live_check_cmd: NO_CONFIG_LIVE_CHECK.to_string(),
        ..PhaseConfig::default()
    })
}

/// The exceptions of `config` that the owner accepted and that hold now
/// (DEC-079): the project runs the tests of these stacks itself. Outside a cycle
/// `config` is the working `phase.toml`, where anyone can write one, so the
/// accepted copy decides.
fn accepted_exceptions(
    repo: &Repo,
    state: &CycleState,
    config: &CompiledConfig,
) -> Vec<TestSelectException> {
    let Ok(Some(accepted)) = accepted::load_accepted(repo) else {
        return Vec::new();
    };
    rule::held_exceptions(&accepted, state.active_test_rule())
        .into_iter()
        .filter(|exception| config.test_select_exception(exception.stack).is_some())
        .cloned()
        .collect()
}

/// The base that judges the units without pass history (DEC-054): the start
/// commit of the running cycle, else the merge-base of HEAD and the accepted
/// target branch, else none (then every such unit runs as `new`). The change
/// set is what changed between the base and the working tree: the committed
/// changes plus the dirty paths, repository-relative with `/`.
///
/// Outside a cycle a merge-base equal to HEAD (the target branch itself is
/// checked out) is no base: nothing separates the checkout from it, so no
/// change set tells a unit from its neighbour. A base that cannot be worked
/// out is no base either.
fn no_history_base(
    repo: &Repo,
    state: &CycleState,
    config: &CompiledConfig,
) -> Option<NoHistoryBase> {
    let head = repo.head_sha().ok()?;
    let running = !matches!(state.phase, PhaseKind::Off | PhaseKind::Done);
    let start = state
        .start_sha
        .as_deref()
        .map(str::trim)
        .filter(|sha| running && !sha.is_empty());
    let sha = match start {
        Some(sha) => sha.to_string(),
        None => {
            let base = merge_base(repo, &head, config.target_branch())?;
            if base == head {
                return None;
            }
            base
        }
    };
    let mut paths: BTreeSet<String> = repo.changed_paths(&sha).ok()?.into_iter().collect();
    paths.extend(repo.dirty_paths().ok()?);
    Some(NoHistoryBase::new(sha, paths))
}

/// The merge-base of `head` and branch `target` (`git merge-base`), `None`
/// when git fails (no such branch, unrelated histories).
fn merge_base(repo: &Repo, head: &str, target: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo.root())
        .args(["merge-base", head, target])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!sha.is_empty()).then_some(sha)
}

/// When the runners of the projects are asked for their test files (DEC-081).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asking {
    /// `--dry-run`, `--explain` and the selection before the turn in the queue:
    /// the last answer has to do.
    Never,
    /// When something the last answer depends on changed since.
    WhenChanged,
    /// `--all` and `--audit`.
    Always,
}

/// What is known about the test files of one project from its own runner.
struct ListedTests {
    stack: Stack,
    dir: String,
    /// The last answer, also when it is out of date.
    answer: Option<TestList>,
    /// True when the answer fits the project as it is now.
    is_current: bool,
    /// True when this run asked the runner.
    asked: bool,
    /// Why the runner could not answer this run.
    error: Option<String>,
}

impl ListedTests {
    /// The project in words: `js project web`.
    fn project(&self) -> String {
        if self.dir.is_empty() {
            format!("the {} project in the repository root", self.stack)
        } else {
            format!("{} project {}", self.stack, self.dir)
        }
    }

    /// The warning about a runner that could not answer.
    fn warning(&self) -> Option<String> {
        let error = self.error.as_ref()?;
        Some(format!(
            "warning: the runner of {} cannot list its test files, so a test file whose name phase does not know may be left out: {error}",
            self.project()
        ))
    }

    /// The other lines of the report: an answer that is missing or out of date
    /// when no runner was asked, and the listed files that get no unit.
    fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.asked && !self.is_current {
            let state = match &self.answer {
                Some(answer) => format!(
                    "The list of test files of {} is out of date (from {})",
                    self.project(),
                    answer.at
                ),
                None => format!(
                    "The runner of {} was not asked for its test files yet",
                    self.project()
                ),
            };
            notes.push(format!("{state}; the next run asks it."));
        }
        let Some(answer) = self.answer.as_ref().filter(|_| self.is_current) else {
            return notes;
        };
        for (files, why) in [
            (&answer.not_in_git, "git does not list them"),
            (&answer.ignored, "[test_select] ignore matches them"),
        ] {
            if files.is_empty() {
                continue;
            }
            let files: Vec<String> = files.iter().cloned().collect();
            notes.push(format!(
                "Test files of {} without a unit, because {why}: {}",
                self.project(),
                short_list(&files)
            ));
        }
        notes
    }

    fn json(&self) -> Value {
        let answer = self.answer.as_ref();
        json!({
            "stack": self.stack,
            "project": self.dir,
            "asked": self.asked,
            "current": self.is_current,
            "at": answer.map(|answer| &answer.at),
            "files": answer.map(|answer| answer.files.len()),
            "not_in_git": answer.map(|answer| &answer.not_in_git),
            "ignored": answer.map(|answer| &answer.ignored),
            "error": self.error,
        })
    }
}

/// Finds out what the runners of the projects say about their test files, and
/// asks them as `asking` says. New answers are saved in the pass store, where
/// [`select::StackGraph::discover`] reads them.
///
/// A project in a folder that `[test_select] ignore` matches is not asked, and a
/// listed file that it matches gets no unit (DEC-053). Files that never select a
/// unit do not count as a change either.
fn list_tests(
    root: &Path,
    config: &CompiledConfig,
    universe: &FileUniverse,
    ignore: &[String],
    entries: &[&StackEntry],
    asking: Asking,
    store: &mut PassStore,
) -> Result<Vec<ListedTests>, PhaseError> {
    let visible = universe
        .iter()
        .filter(|(path, _)| !is_ignored(path, ignore));
    let visible = FileUniverse::from_entries(visible);
    let user_ignore = config.test_select_ignore();
    let mut listed = Vec::new();
    for entry in entries {
        for mut request in entry.graph.list_requests(&visible, root)? {
            if !request.document_patterns.is_empty() {
                let documents = universe.under(&request.dir).filter(|(path, _)| {
                    is_ignored(path, &request.document_patterns) && !is_ignored(path, user_ignore)
                });
                for (path, blob) in documents {
                    request.inputs.insert(path.to_string(), blob.to_string());
                }
            }
            let digest = list_digest(&request, user_ignore);
            let last = store.test_list(entry.stack, &request.dir).cloned();
            let mut tests = ListedTests {
                stack: entry.stack,
                is_current: last.as_ref().is_some_and(|last| last.digest == digest),
                answer: last,
                asked: false,
                error: None,
                dir: request.dir,
            };
            let asks = match asking {
                Asking::Never => false,
                Asking::WhenChanged => !tests.is_current,
                Asking::Always => true,
            };
            if asks {
                let files = entry
                    .runner
                    .list_test_files(root, &tests.dir)
                    .unwrap_or_else(|error| TestFiles::Failed(listing_error(&error)));
                match files {
                    TestFiles::Listed(files) => {
                        let answer = sort_listed(files, digest, universe, user_ignore);
                        store.record_test_list(tests.stack, &tests.dir, answer.clone());
                        tests.answer = Some(answer);
                        tests.is_current = true;
                    }
                    TestFiles::Failed(reason) => tests.error = Some(reason),
                    TestFiles::NotSupported => continue,
                }
                tests.asked = true;
            }
            listed.push(tests);
        }
    }
    if store.is_dirty() {
        store.save()?;
    }
    Ok(listed)
}

/// The digest that decides whether a runner is asked again. The ignore list
/// counts, because the answer is kept without the files it matches.
fn list_digest(request: &ListRequest, user_ignore: &[String]) -> String {
    let toolchain = format!("{}\nignore {user_ignore:?}", request.toolchain);
    digest(&request.inputs, &toolchain)
}

/// The answer to keep from the `files` a runner listed.
fn sort_listed(
    files: BTreeSet<String>,
    digest: String,
    universe: &FileUniverse,
    user_ignore: &[String],
) -> TestList {
    let mut list = TestList {
        digest,
        at: timestamp_now(),
        ..TestList::default()
    };
    for file in files {
        let known = name_in_git(universe, &file);
        if is_ignored(known.as_deref().unwrap_or(&file), user_ignore) {
            list.ignored.insert(known.unwrap_or(file));
        } else if let Some(known) = known {
            list.files.insert(known);
        } else {
            list.not_in_git.insert(file);
        }
    }
    list
}

/// Leaves only the files that really have no unit in [`TestList::ignored`]: a
/// test file that phase knows by its name has one also in an ignored folder that
/// is no project of its own.
fn keep_files_without_unit(listed: &mut [ListedTests], projects: &[Project]) {
    let with_unit: BTreeSet<String> = projects
        .iter()
        .flat_map(|project| &project.units)
        .filter_map(select::engine::unit_test_file)
        .collect();
    for answer in listed.iter_mut().filter_map(|tests| tests.answer.as_mut()) {
        answer.ignored.retain(|file| !with_unit.contains(file));
    }
}

/// `path` as the file universe writes it: on Windows the file system may write
/// it in another case than git.
fn name_in_git(universe: &FileUniverse, path: &str) -> Option<String> {
    if universe.contains(path) {
        return Some(path.to_string());
    }
    if !cfg!(windows) {
        return None;
    }
    let lower = path.to_lowercase();
    universe
        .iter()
        .map(|(known, _)| known)
        .find(|known| known.to_lowercase() == lower)
        .map(str::to_string)
}

/// Everything the selection needs and produced.
struct Plan {
    root: PathBuf,
    universe: FileUniverse,
    entries: Vec<select::StackEntry>,
    /// The discovered projects, in registry order.
    projects: Vec<Project>,
    /// For every project the index of its stack in `entries`.
    owners: Vec<usize>,
    ignore: Vec<String>,
    /// The owner's `[test_select] ignore` entries, without the built-in list.
    user_ignore: Vec<String>,
    /// The `[test_select] shared_files` entries.
    shared_files: Vec<String>,
    /// The owner's `[test_select] global` entries.
    user_global: Vec<String>,
    /// The `[test_select] rust_args` of every cargo call.
    rust_args: Vec<String>,
    /// The `[test_select] python_runner`.
    python_runner: Option<String>,
    /// The `[test_select] js_runner`.
    js_runner: Option<String>,
    /// The exceptions whose stacks are not searched and not run.
    left_out: Vec<TestSelectException>,
    /// Whether the Vitest files of a project share a call.
    shares_vitest: bool,
    /// What the projects' own runners say about their test files.
    listed: Vec<ListedTests>,
    store: PassStore,
    selection: Selection,
    tracing: Tracing,
    /// The environment snapshot of this run, recorded with every traced pass.
    env: EnvSnapshot,
    /// The folders of `PATH` that were read to compare it, for every selection
    /// of this run.
    path_folders: PathFolders,
    /// The base that judged the units without pass history, if any (DEC-054).
    no_history: Option<NoHistoryBase>,
    /// `--all` or `--audit`: every unit is tried under the tracer.
    whole: bool,
    /// When a running test counts as slow.
    slow_limits: Limits,
}

impl Plan {
    fn build(
        repo: &Repo,
        config: &CompiledConfig,
        all: bool,
        asking: Asking,
        tracing: Tracing,
        no_history: Option<NoHistoryBase>,
        left_out: Vec<TestSelectException>,
    ) -> Result<Self, PhaseError> {
        let root = repo.root();
        let universe = FileUniverse::from_git(root)?;
        let entries = select::registry(config);
        let is_searched = |entry: &StackEntry| {
            !left_out
                .iter()
                .any(|exception| exception.stack == entry.stack)
        };

        let mut ignore = default_ignore(config.clean_ignore());
        ignore.extend(config.test_select_ignore().iter().cloned());

        let mut store = PassStore::load(&repo.phase_dir())?;
        let searched: Vec<&StackEntry> =
            entries.iter().filter(|entry| is_searched(entry)).collect();
        let mut listed = list_tests(
            root, config, &universe, &ignore, &searched, asking, &mut store,
        )?;

        let mut projects = Vec::new();
        let mut owners = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            if !is_searched(entry) {
                continue;
            }
            for project in entry.graph.discover(&universe, root)? {
                projects.push(project);
                owners.push(index);
            }
        }
        drop_ignored_projects(&mut projects, &mut owners, config.test_select_ignore());
        add_global_files(&mut projects, &universe, config.test_select_global());
        keep_files_without_unit(&mut listed, &projects);

        let env = trace::current_env_snapshot();
        let path_folders = PathFolders::default();
        let mut selection = match &tracing {
            Tracing::On => {
                let judged = if all {
                    Cow::Borrowed(&store)
                } else {
                    with_whole_listings(&store, root, &universe, &projects)?
                };
                let mut selection = select_traced_since(
                    &projects,
                    &universe,
                    &ignore,
                    config.test_select_separate(),
                    &judged,
                    all,
                    TraceContext::with_env(root, &env).with_path_folders(&path_folders),
                    config.test_select_ignore(),
                    config.test_select_global(),
                    no_history.as_ref(),
                )?;
                run_untraced_passes(&mut selection, &store);
                run_passes_without_build_inputs(&mut selection, &store);
                selection
            }
            Tracing::Off(reason) => {
                let mut selection = select_since(
                    &projects,
                    &universe,
                    &ignore,
                    config.test_select_separate(),
                    &store,
                    all,
                    no_history.as_ref(),
                );
                let reason = Reason::Untraceable(format!("no tracer ({reason})"));
                if !all {
                    // A traced pass is never compared without a tracer: the
                    // missing tracer is why its unit runs.
                    for choice in &mut selection.selected {
                        if store.get(&choice.id).is_some_and(|r| r.trace.is_some()) {
                            choice.reason = reason.clone();
                        }
                    }
                }
                select_skipped(&mut selection, |_| true, &reason);
                selection
            }
        };
        skip_passed_in_run(&mut selection, &store);
        Ok(Self {
            root: root.to_path_buf(),
            universe,
            entries,
            projects,
            owners,
            ignore,
            user_ignore: config.test_select_ignore().to_vec(),
            shared_files: config.test_select_shared_files().to_vec(),
            user_global: config.test_select_global().to_vec(),
            rust_args: config.rust_args().to_vec(),
            python_runner: config.raw.test_select.python_runner.clone(),
            js_runner: config.raw.test_select.js_runner.clone(),
            shares_vitest: config.vitest_batch(),
            left_out,
            listed,
            store,
            selection,
            tracing,
            env,
            path_folders,
            no_history,
            whole: asking == Asking::Always,
            slow_limits: Limits::default(),
        })
    }

    /// True when no unit is selected and no runner has to be asked for its test
    /// files, so a run starts nothing.
    fn has_nothing_to_run(&self) -> bool {
        self.selection.selected.is_empty() && self.lists_are_current()
    }

    /// True when every known list of test files fits the project as it is now.
    fn lists_are_current(&self) -> bool {
        self.listed.iter().all(|tests| tests.is_current)
    }

    /// True when the files git lists and the pass store are still those this
    /// plan was built from.
    fn has_same_files(&self, repo: &Repo) -> Result<bool, PhaseError> {
        Ok(FileUniverse::from_git(repo.root())? == self.universe
            && PassStore::load(&repo.phase_dir())? == self.store)
    }

    /// True when units may write `path` (of an observation) at the same time.
    fn is_harmless(&self, path: &str) -> bool {
        let file = path.strip_prefix(trace::ABS_PREFIX).unwrap_or(path);
        select::engine::ignoring_entry(path, &self.user_ignore).is_some()
            || config::is_shared_file(file, &self.shared_files)
            || HARMLESS_FILES
                .iter()
                .any(|(pattern, _)| is_ignored(&file.to_lowercase(), &[pattern.to_lowercase()]))
            || is_python_env_lock(&self.root, file)
            || is_cargo_own(&self.root, file)
            || is_uv_cache(file)
            || trace::is_run_state(file)
            || trace::is_vitest_own(file)
            || is_vite_cache(file)
    }

    /// True when `path` (of an observation) is a folder on disk now.
    fn is_folder(&self, path: &str) -> bool {
        match path.strip_prefix(trace::ABS_PREFIX) {
            Some(absolute) => Path::new(absolute).is_dir(),
            None => self.root.join(path).is_dir(),
        }
    }

    /// Why unit `id` runs one at a time according to `store`. `None` when it
    /// may run beside others: it is not marked, its mark has no cause (an older
    /// phase set it, so it is tried in parallel once), or no path of its mark
    /// is a clash any more. A path is none when it is harmless now, or a rule
    /// before [`FOLDER_CLASH_RULE`] found it on a folder that no unit listed. Without a
    /// tracer the marks have no effect.
    fn serial_cause<'s>(&self, store: &'s PassStore, id: &str) -> Option<OneAtATime<'s>> {
        if !self.tracing.traced() {
            return None;
        }
        match store.serial_cause(id)? {
            SerialCause::Clash {
                path,
                kind,
                rule,
                more,
                ..
            } => std::iter::once((path, *kind))
                .chain(more.iter().map(|other| (&other.path, other.kind)))
                .find(|&(path, kind)| {
                    let is_old_folder_mark = *rule < FOLDER_CLASH_RULE
                        && kind != ClashKind::Listed
                        && self.is_folder(path);
                    !self.is_harmless(path) && !is_old_folder_mark
                })
                .map(|(path, kind)| OneAtATime::Clash { path, kind }),
            SerialCause::FailedBesideOthers => Some(OneAtATime::FailedBesideOthers),
        }
    }

    /// True when the marked `unit` of `project` is offered to a shared Vitest
    /// call all the same: its clash was found in a call of its own, or by a rule
    /// that did not note this. When no shared call takes it, it runs one at a time.
    fn is_offered(&self, store: &PassStore, project: &Project, unit: &TestUnit) -> bool {
        let may_be_of_own_call = matches!(
            store.serial_cause(&unit.id),
            Some(SerialCause::Clash { rule, own_call, .. }) if *own_call || *rule < CLASH_RULE
        );
        if !may_be_of_own_call || !self.shares_vitest || project.stack != Stack::Js {
            return false;
        }
        let configured = self.js_runner.as_deref().unwrap_or_default().trim();
        if configured.is_empty() && unit.run.kind == NODE_KIND {
            return false;
        }
        let runner = JsRunner::new(self.js_runner.clone());
        let resolved = runner.resolve_runner(&self.root, &self.root.join(&project.dir));
        resolved.kind == JsRunnerKind::Vitest
    }

    /// Why the unit of `choice` is shown as one that runs one at a time: like
    /// [`Plan::serial_cause`], but `None` for a unit that [`Plan::is_offered`].
    fn shown_cause<'s>(&self, store: &'s PassStore, choice: &Choice) -> Option<OneAtATime<'s>> {
        let cause = self.serial_cause(store, &choice.id)?;
        let is_offered = self
            .projects
            .iter()
            .filter(|project| project.stack == choice.stack && project.dir == choice.project_dir)
            .flat_map(|project| project.units.iter().map(move |unit| (project, unit)))
            .find(|(_, unit)| unit.id == choice.id)
            .is_some_and(|(project, unit)| self.is_offered(store, project, unit));
        (!is_offered).then_some(cause)
    }

    fn unit_count(&self) -> usize {
        self.selection.selected.len() + self.selection.skipped.len()
    }

    /// The warnings known before a unit runs: no tracer, every runner that
    /// cannot list its test files, and workspace features that are not known.
    fn warnings(&self) -> Vec<String> {
        let listing = self.listed.iter().filter_map(ListedTests::warning);
        self.tracing
            .warning()
            .into_iter()
            .chain(listing)
            .chain(self.features_warnings())
            .collect()
    }

    /// One warning for each project whose workspace features cargo does not tell.
    fn features_warnings(&self) -> impl Iterator<Item = String> + '_ {
        self.projects
            .iter()
            .filter_map(|project| project.workspace_features_unknown.as_ref())
            .map(|reason| {
                format!(
                    "warning: cargo does not tell which features the workspace turns on \
                     ({reason}): a Rust test behind one of them may be left out; name them in \
                     [test_select] rust_args"
                )
            })
    }

    /// Adds the features that the workspace turns on: the `workspace_features`
    /// key of `data`, and with `line` one line of `human`.
    fn report_workspace_features(&self, line: bool, data: &mut Value, human: &mut String) {
        let features: Vec<_> = self
            .projects
            .iter()
            .flat_map(|project| &project.workspace_features)
            .collect();
        data["workspace_features"] = features
            .iter()
            .map(|(package, features)| json!({ "package": package, "features": features }))
            .collect();
        if !line || features.is_empty() {
            return;
        }
        let named: Vec<String> = features
            .iter()
            .map(|(package, features)| format!("{package} ({})", features.join(", ")))
            .collect();
        human.push_str(&format!(
            "\nBuilt with features that the workspace turns on: {}",
            named.join(", ")
        ));
    }

    /// Adds what the runners said about their test files to a report: the notes
    /// of every project to `human` and the `test_files` key to `data`. With
    /// `whole` (`--all` and `--audit`) also the projects for which it is not
    /// proven that every test file was found (`not_proven`).
    fn report_listed(&self, whole: bool, data: &mut Value, human: &mut String) {
        data["test_files"] = self.listed.iter().map(ListedTests::json).collect();
        for note in self.listed.iter().flat_map(ListedTests::notes) {
            human.push('\n');
            human.push_str(&note);
        }
        if !whole {
            return;
        }
        let not_proven: Vec<String> = self
            .listed
            .iter()
            .filter(|tests| tests.error.is_some())
            .map(ListedTests::project)
            .collect();
        if !not_proven.is_empty() {
            human.push_str(&format!(
                "\nIt is not proven that every test file was found: the runner cannot list those of {}",
                short_list(&not_proven)
            ));
        }
        data["not_proven"] = json!(not_proven);
    }

    /// Adds the targets left out because a required feature is off: the
    /// `left_out_targets` key of `data`, and with `line` one line of `human`.
    fn report_left_out_targets(&self, line: bool, data: &mut Value, human: &mut String) {
        let targets: Vec<_> = self
            .projects
            .iter()
            .flat_map(|project| &project.left_out_targets)
            .collect();
        data["left_out_targets"] = json!(targets);
        if !line || targets.is_empty() {
            return;
        }
        let named: Vec<String> = targets
            .iter()
            .map(|left| format!("{} ({})", left.target, left.features.join(", ")))
            .collect();
        human.push_str(&format!(
            "\nLeft out, because a required feature is off: {}",
            named.join(", ")
        ));
    }

    /// Adds the stacks left out to a report: one line of `human` and the
    /// `left_out` key of `data`. Does nothing when there are none.
    fn report_left_out(&self, data: &mut Value, human: &mut String) {
        if let Some(line) = rule::left_out_line(&self.left_out) {
            human.push('\n');
            human.push_str(&line);
            data["left_out"] = json!(self.left_out);
        }
    }
}

/// Selects every skipped unit whose last pass was not traced: with a working
/// tracer only a traced pass may skip a unit (DEC-044).
///
/// A unit without a pass record that was skipped because none of its inputs
/// changed since the base (DEC-054) stays skipped: it never passed, but it
/// is not to run either.
fn run_untraced_passes(selection: &mut Selection, store: &PassStore) {
    select_skipped(
        selection,
        |choice| {
            !matches!(
                choice.reason,
                Reason::NoHistoryUnchanged { .. } | Reason::PassedEarlierInRun
            ) && store
                .get(&choice.id)
                .is_none_or(|record| record.trace.is_none())
        },
        &Reason::Untraceable(NOT_TRACED_REASON.to_string()),
    );
}

/// Selects every skipped Rust unit whose record does not hold the inputs of its
/// build ([`TracedPass::build_inputs`]): nothing tells whether one changed.
fn run_passes_without_build_inputs(selection: &mut Selection, store: &PassStore) {
    select_skipped(
        selection,
        |choice| {
            choice.stack == Stack::Rust
                && !matches!(choice.reason, Reason::PassedEarlierInRun)
                && store
                    .get(&choice.id)
                    .and_then(|record| record.trace.as_ref())
                    .is_some_and(|trace| !trace.build_inputs)
        },
        &Reason::Untraceable(NO_BUILD_INPUTS_REASON.to_string()),
    );
}

/// In a repeat of failed steps (`PHASE_RETRY_ALONE=1` with a readable
/// `PHASE_RUN_STARTED_AT`, T-490), moves any selected `Untraceable` unit that
/// is not in `PHASE_RERUN_STEPS` and has a pass in `store` not older than
/// `PHASE_RUN_STARTED_AT` to `selection.skipped` with
/// [`Reason::PassedEarlierInRun`].
fn skip_passed_in_run(selection: &mut Selection, store: &PassStore) {
    if std::env::var(RETRY_ALONE_VAR).ok().as_deref() != Some("1") {
        return;
    }
    let Some(started_at) = std::env::var(RUN_STARTED_AT_VAR)
        .ok()
        .and_then(|value| DateTime::parse_from_rfc3339(value.trim()).ok())
    else {
        return;
    };
    let rerun_steps: BTreeSet<String> = std::env::var("PHASE_RERUN_STEPS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|step| !step.is_empty())
        .map(str::to_owned)
        .collect();
    let moved = selection.selected.extract_if(.., |choice| {
        matches!(choice.reason, Reason::Untraceable(_))
            && !rerun_steps.contains(&choice.id)
            && store
                .get(&choice.id)
                .and_then(|record| DateTime::parse_from_rfc3339(record.at.trim()).ok())
                .is_some_and(|passed_at| passed_at >= started_at)
    });
    selection.skipped.extend(moved.map(|choice| Choice {
        reason: Reason::PassedEarlierInRun,
        ..choice
    }));
    selection.skipped.sort_by(|a, b| a.id.cmp(&b.id));
}

/// `store` for the selection, which compares whole listings: a digest without
/// the names of other test files ([`WITHOUT_TESTS`]) that still holds is replaced
/// by the digest of the whole folder now. One that does not hold stays, so it
/// counts as changed.
fn with_whole_listings<'s>(
    store: &'s PassStore,
    root: &Path,
    universe: &FileUniverse,
    projects: &[Project],
) -> Result<Cow<'s, PassStore>, PhaseError> {
    let mut units: Vec<(&TestUnit, &PassRecord, Vec<Observation>)> = Vec::new();
    let python = projects.iter().filter(|it| it.stack == Stack::Python);
    for unit in python.flat_map(|project| &project.units) {
        let Some(record) = store.get(&unit.id) else {
            continue;
        };
        let Some(traced) = &record.trace else {
            continue;
        };
        let folders: Vec<Observation> = folders_to_test(unit)
            .into_iter()
            .map(Observation::Listed)
            .filter(|listed| {
                let digest = traced.observations.get(listed);
                digest.is_some_and(|digest| digest.starts_with(WITHOUT_TESTS))
            })
            .collect();
        if !folders.is_empty() {
            units.push((unit, record, folders));
        }
    }
    if units.is_empty() {
        return Ok(Cow::Borrowed(store));
    }

    let folders: BTreeSet<&Observation> = units.iter().flat_map(|(_, _, it)| it).collect();
    let whole = trace::digest_all(folders, &DigestContext::new(root, universe))?;
    let listings = PytestListings::new(root, universe, projects);
    let names = listings.names_in(&whole)?;
    let mut judged = store.clone();
    for (unit, record, folders) in units {
        let mut record = record.clone();
        let Some(traced) = &mut record.trace else {
            continue;
        };
        let named = listings.named_tests(unit, read_paths(traced.observations.keys()));
        let mut observations = BTreeMap::clone(&traced.observations);
        for listed in folders {
            let now = names.get(listed.path()).map(|names| names.digest(&named));
            if now.is_some()
                && observations.get(&listed) == now.as_ref()
                && let Some(whole) = whole.get(&listed)
            {
                observations.insert(listed, whole.clone());
            }
        }
        traced.observations = observations.into();
        judged.record_pass(&unit.id, record);
    }
    Ok(Cow::Owned(judged))
}

/// The paths that were read among `observations`.
fn read_paths<'o>(
    observations: impl IntoIterator<Item = &'o Observation>,
) -> impl Iterator<Item = &'o str> {
    observations.into_iter().filter_map(|it| match it {
        Observation::Read(path) => Some(path.as_str()),
        _ => None,
    })
}

/// Moves every skipped unit whose id `pick` accepts to the selected ones,
/// with `reason`; the selected units stay sorted by id.
fn select_skipped(selection: &mut Selection, pick: impl Fn(&Choice) -> bool, reason: &Reason) {
    let (moved, kept): (Vec<Choice>, Vec<Choice>) = std::mem::take(&mut selection.skipped)
        .into_iter()
        .partition(pick);
    selection.skipped = kept;
    if moved.is_empty() {
        return;
    }
    selection
        .selected
        .extend(moved.into_iter().map(|choice| Choice {
            reason: reason.clone(),
            ..choice
        }));
    selection.selected.sort_by(|a, b| a.id.cmp(&b.id));
}

/// Drops every project whose folder matches the owner's `[test_select]
/// ignore` entries, with its `owners` entry, so no unit of an ignored folder
/// is discovered (DEC-053).
fn drop_ignored_projects(projects: &mut Vec<Project>, owners: &mut Vec<usize>, ignore: &[String]) {
    if ignore.is_empty() {
        return;
    }
    let mut kept = Vec::with_capacity(projects.len());
    let mut kept_owners = Vec::with_capacity(owners.len());
    for (project, owner) in projects.drain(..).zip(owners.drain(..)) {
        if is_left_out(&project, ignore) {
            continue;
        }
        kept.push(project);
        kept_owners.push(owner);
    }
    *projects = kept;
    *owners = kept_owners;
}

/// Makes every file that matches a `[test_select] global` pattern an input of
/// every unit of every project.
fn add_global_files(projects: &mut [Project], universe: &FileUniverse, global: &[String]) {
    if global.is_empty() {
        return;
    }
    let matching: Vec<String> = universe
        .iter()
        .map(|(path, _)| path)
        .filter(|path| is_ignored(path, global))
        .map(str::to_string)
        .collect();
    for project in projects {
        project.global_files.extend(matching.iter().cloned());
    }
}

// ---------------------------------------------------------------- dry run

/// One `--dry-run` hint pointing at a `flutter_test_config.dart` import that
/// caused a changed file to select every unit of a Dart project.
struct DryRunHint {
    project: String,
    file: String,
    config: String,
    import: String,
    import_path: Vec<String>,
    message: String,
}

fn dry_run_report(plan: &Plan, all: bool, jobs: usize) -> Report {
    let hints = dry_run_hints(plan);
    let old_env_note = old_env_digest_line(plan);
    let mut human = selection_text(plan, &plan.selection);
    if let Some(line) = no_history_line(plan) {
        human.push('\n');
        human.push_str(&line);
    }
    if let Some(line) = old_env_note {
        human.push('\n');
        human.push_str(line);
    }
    for hint in &hints {
        human.push('\n');
        human.push_str(&hint.message);
    }
    if let Some(warning) = plan.tracing.warning() {
        human = format!("{warning}\n{human}");
    }
    let mut data = json!({
        "dry_run": true,
        "all": all,
        "no_history": no_history_json(plan),
        "traced": plan.tracing.traced(),
        "warning": plan.tracing.warning(),
        "units": plan.unit_count(),
        "selected": choices_json(plan, &plan.store, &plan.selection.selected),
        "skipped": choices_json(plan, &plan.store, &plan.selection.skipped),
        "hints": hints.iter().map(|hint| json!({
            "project": hint.project,
            "file": hint.file,
            "config": hint.config,
            "import": hint.import,
            "import_path": hint.import_path,
            "message": hint.message,
        })).collect::<Vec<_>>(),
        "results": [],
        "expected_seconds": estimate_plan(plan, &plan.store, jobs).map(|expected| expected.seconds),
    });
    if let Some(line) = old_env_note {
        data["note"] = json!(line);
    }
    add_path_change(plan, &mut data);
    plan.report_listed(false, &mut data, &mut human);
    plan.report_left_out_targets(true, &mut data, &mut human);
    plan.report_workspace_features(true, &mut data, &mut human);
    for warning in plan.features_warnings() {
        human.push('\n');
        human.push_str(&warning);
    }
    plan.report_left_out(&mut data, &mut human);
    Report::new(COMMAND, data, human).with_next(vec!["phase test-changed".to_string()])
}

/// Hints for Dart projects where a changed file selects every unit and reaches
/// at least one of them only through `flutter_test_config.dart`.
fn dry_run_hints(plan: &Plan) -> Vec<DryRunHint> {
    let mut hints = Vec::new();
    for project in &plan.projects {
        if project.stack != Stack::Dart || project.units.is_empty() {
            continue;
        }
        let Some(common_changed) = project_common_changed_deps(plan, project) else {
            continue;
        };
        for file in common_changed {
            let Some(path) = select::dart::flutter_config_only_path(
                &plan.universe,
                &plan.root,
                &project.dir,
                &project.units,
                &file,
            ) else {
                continue;
            };
            let (Some(config), Some(import)) = (path.first(), path.get(1)) else {
                continue;
            };
            let message = format_config_hint(project, &file, &path);
            hints.push(DryRunHint {
                project: project.dir.clone(),
                file,
                config: config.clone(),
                import: import.clone(),
                import_path: path,
                message,
            });
            break;
        }
    }
    hints
}

/// Changed files in `Deps::Files` that selected every unit of `project`, or
/// `None` when any unit was skipped or not selected by a changed file.
fn project_common_changed_deps(plan: &Plan, project: &Project) -> Option<BTreeSet<String>> {
    let mut common: Option<BTreeSet<String>> = None;
    for unit in &project.units {
        let choice = plan.selection.get(&unit.id)?;
        if !choice.reason.selects() {
            return None;
        }
        let changed = unit_changed_deps(plan, unit, choice)?;
        if changed.is_empty() {
            return None;
        }
        common = Some(match common {
            None => changed,
            Some(prev) => prev.intersection(&changed).cloned().collect(),
        });
        if common.as_ref().is_some_and(BTreeSet::is_empty) {
            return None;
        }
    }
    common
}

/// Files in `unit`'s static import graph (`Deps::Files`) that changed and
/// selected `unit`, or `None` when `unit` was not selected by a changed file.
fn unit_changed_deps(plan: &Plan, unit: &TestUnit, choice: &Choice) -> Option<BTreeSet<String>> {
    let Deps::Files(deps) = &unit.deps else {
        return None;
    };
    match &choice.reason {
        Reason::Changed { paths, .. } => {
            let mut changed = BTreeSet::new();
            for path in paths {
                if deps.contains(path) {
                    changed.insert(path.clone());
                }
            }
            if let Some(record) = plan.store.get(&unit.id) {
                if record.digest != choice.digest {
                    for path in select::engine::changed_paths(&record.inputs, &choice.inputs) {
                        if deps.contains(&path) {
                            changed.insert(path);
                        }
                    }
                }
                if let Some(traced) = traced_pass_of(plan, &unit.id) {
                    let digest_ctx = DigestContext::new(&plan.root, &plan.universe);
                    for (obs, recorded) in &traced.observations {
                        let Observation::Read(path) = obs else {
                            continue;
                        };
                        if deps.contains(path)
                            && !is_ignored(path, &plan.user_ignore)
                            && !trace::digest_matches(recorded, path, &digest_ctx)
                        {
                            changed.insert(path.clone());
                        }
                    }
                }
            }
            Some(changed)
        }
        Reason::New { since: Some(_) } => {
            let base = plan.no_history.as_ref()?;
            let changed = deps
                .iter()
                .filter(|path| base.paths.contains(path.as_str()))
                .cloned()
                .collect();
            Some(changed)
        }
        Reason::All
        | Reason::New { since: None }
        | Reason::NoHistoryUnchanged { .. }
        | Reason::Failed
        | Reason::Untraceable(_)
        | Reason::ToolchainChanged
        | Reason::EnvChanged { .. }
        | Reason::PathFindsAnother { .. }
        | Reason::IgnoreRemoved { .. }
        | Reason::Unchanged { .. }
        | Reason::PassedEarlierInRun => None,
    }
}

fn format_config_hint(project: &Project, file: &str, path: &[String]) -> String {
    let count = project.units.len();
    let units = if count == 1 {
        "the test unit".to_string()
    } else {
        format!("all {count} test units")
    };
    let scope = if project.dir.is_empty() {
        String::new()
    } else {
        format!(" of {}", project.dir)
    };
    format!(
        "hint: {file} selects {units}{scope} via {}",
        path.join(" -> ")
    )
}

/// How many units without pass history were selected because an input changed
/// since the base, and how many were skipped because none did (DEC-054).
fn no_history_counts(selection: &Selection) -> (usize, usize) {
    let selected = selection
        .selected
        .iter()
        .filter(|choice| matches!(choice.reason, Reason::New { since: Some(_) }))
        .count();
    let skipped = selection
        .skipped
        .iter()
        .filter(|choice| matches!(choice.reason, Reason::NoHistoryUnchanged { .. }))
        .count();
    (selected, skipped)
}

/// The `N without history: X selected (changed since <short>), Y skipped
/// (unchanged)` line, `None` when no unit was judged by a base.
fn no_history_line(plan: &Plan) -> Option<String> {
    let base = plan.no_history.as_ref()?;
    let (selected, skipped) = no_history_counts(&plan.selection);
    let total = selected + skipped;
    (total > 0).then(|| {
        format!(
            "{total} without history: {selected} selected (changed since {}), {skipped} skipped (unchanged)",
            base.short()
        )
    })
}

/// True when `choice` was selected because its recorded environment digest
/// differs from the current one and the pass store has no stored variable map
/// for that recorded digest (a pass record written before T-340).
fn is_old_env_digest(plan: &Plan, choice: &Choice) -> bool {
    matches!(&choice.reason, Reason::EnvChanged { vars, .. } if vars.is_empty())
        && plan
            .store
            .get(&choice.id)
            .and_then(|record| record.trace.as_ref())
            .is_some_and(|traced| plan.store.env(&traced.env).is_none())
}

/// One-line explanation when every unit is selected because pre-update pass
/// records lack a stored environment variable map and carry another digest
/// (T-340). Units that always run (such as a crate's doc tests) do not suppress it.
fn old_env_digest_line(plan: &Plan) -> Option<&'static str> {
    if !plan.tracing.traced()
        || plan.selection.selected.is_empty()
        || plan
            .selection
            .skipped
            .iter()
            .any(|choice| !matches!(choice.reason, Reason::PassedEarlierInRun))
    {
        return None;
    }
    let mut any_old_env = false;
    for choice in &plan.selection.selected {
        if is_old_env_digest(plan, choice) {
            any_old_env = true;
        } else if !matches!(choice.reason, Reason::Untraceable(_)) {
            return None;
        }
    }
    any_old_env.then_some(OLD_ENV_DIGEST_NOTE)
}

/// The `no_history` object of the JSON data: the base commit (`null` without
/// one) and the counts of selected and skipped units without history.
fn no_history_json(plan: &Plan) -> Value {
    let (selected, skipped) = no_history_counts(&plan.selection);
    json!({
        "base": plan.no_history.as_ref().map(|base| base.sha.clone()),
        "selected": selected,
        "skipped": skipped,
    })
}

/// The first [`CLASH_RULE`] for which opening an existing folder with write rights
/// is no write (GitHub #68).
const FOLDER_CLASH_RULE: u8 = 1;

/// Why a unit runs one at a time now, see [`Plan::serial_cause`].
enum OneAtATime<'s> {
    /// The first path of its mark that still counts.
    Clash {
        path: &'s str,
        kind: ClashKind,
    },
    FailedBesideOthers,
}

/// The selected units with their reasons and the count of skipped ones. A unit
/// that runs one at a time is shown with the path that is to blame.
fn selection_text(plan: &Plan, selection: &Selection) -> String {
    let total = plan.unit_count();
    let mut text = String::new();
    if total == 0 {
        text.push_str("No test units found.");
        return text;
    }
    text.push_str(&format!(
        "Selected {} of {total} test units, skipped {} unchanged.",
        selection.selected.len(),
        selection.skipped.len()
    ));
    let common = common_reason(selection);
    if let Some(reason) = common {
        text.push_str(&format!(
            "\nAll {} units: {reason}",
            selection.selected.len()
        ));
    }
    let shown = match common {
        Some(_) => COMMON_UNITS_SHOWN,
        None => selection.selected.len(),
    };
    for choice in selection.selected.iter().take(shown) {
        text.push_str(&format!("\n  run {}", choice.id));
        if common.is_none() {
            text.push_str(&format!("  ({})", choice.reason));
        }
        match plan.shown_cause(&plan.store, choice) {
            Some(OneAtATime::Clash { path, .. }) => {
                text.push_str(&format!("  [one at a time: {}]", shown_path(path)));
            }
            Some(OneAtATime::FailedBesideOthers) => {
                text.push_str("  [one at a time: it failed beside other units]");
            }
            None => {}
        }
    }
    let more = selection.selected.len().saturating_sub(shown);
    if more > 0 {
        text.push_str(&format!("\n  and {more} more"));
    }
    if let Some(change) = path_change(plan, selection) {
        for (label, folders) in [
            ("PATH folders added", &change.added),
            ("PATH folders removed", &change.removed),
        ] {
            if folders.is_empty() {
                continue;
            }
            let listed: Vec<&str> = folders
                .iter()
                .take(PATH_FOLDERS_SHOWN)
                .map(String::as_str)
                .collect();
            text.push_str(&format!("\n{label}: {}", listed.join(", ")));
            let more = folders.len() - listed.len();
            if more > 0 {
                text.push_str(&format!(", and {more} more"));
            }
        }
    }
    text
}

/// A reason shared by more than this many selected units is said once.
const COMMON_REASON_ABOVE: usize = 3;

/// How many units are listed under a shared reason.
const COMMON_UNITS_SHOWN: usize = 10;

/// How many added or removed `PATH` folders one line names.
const PATH_FOLDERS_SHOWN: usize = 5;

/// True when the reason says that the environment or the toolchain changed.
fn is_environment_reason(reason: &Reason) -> bool {
    matches!(
        reason,
        Reason::EnvChanged { .. } | Reason::PathFindsAnother { .. } | Reason::ToolchainChanged
    )
}

/// The reason of all selected units, when there are enough of them and it is
/// about the environment or the toolchain.
fn common_reason(selection: &Selection) -> Option<&Reason> {
    if selection.selected.len() <= COMMON_REASON_ABOVE {
        return None;
    }
    let first = &selection.selected.first()?.reason;
    (is_environment_reason(first)
        && selection
            .selected
            .iter()
            .all(|choice| choice.reason == *first))
    .then_some(first)
}

/// The folders that `PATH` gained and lost since the last passes of the units
/// that are selected for a changed environment.
struct PathFolderChange {
    added: Vec<String>,
    removed: Vec<String>,
}

/// `None` when `PATH` did not change, a text of it is unknown, or only the order
/// of its folders changed.
fn path_change(plan: &Plan, selection: &Selection) -> Option<PathFolderChange> {
    let now = plan.env.path.as_deref()?;
    let recorded: BTreeSet<&str> = selection
        .selected
        .iter()
        .filter(|choice| is_environment_reason(&choice.reason))
        .filter_map(|choice| {
            let traced = plan.store.get(&choice.id)?.trace.as_ref()?;
            plan.store.env_path(&traced.env)
        })
        .filter(|old| *old != now)
        .collect();
    let now = folders_of(now);
    let mut change = PathFolderChange {
        added: Vec::new(),
        removed: Vec::new(),
    };
    let mut seen_added = BTreeSet::new();
    let mut seen_removed = BTreeSet::new();
    for old in recorded {
        let old = folders_of(old);
        for (key, folder) in &now {
            if !old.iter().any(|(other, _)| other == key) && seen_added.insert(key.clone()) {
                change.added.push(folder.clone());
            }
        }
        for (key, folder) in &old {
            if !now.iter().any(|(other, _)| other == key) && seen_removed.insert(key.clone()) {
                change.removed.push(folder.clone());
            }
        }
    }
    (!change.added.is_empty() || !change.removed.is_empty()).then_some(change)
}

/// The folders of a `PATH` text as (key to compare, text to show).
fn folders_of(path: &str) -> Vec<(String, String)> {
    std::env::split_paths(path)
        .filter(|folder| !folder.as_os_str().is_empty())
        .map(|folder| {
            let shown = folder.to_string_lossy().into_owned();
            let key = if cfg!(windows) {
                shown
                    .replace('\\', "/")
                    .trim_end_matches('/')
                    .to_lowercase()
            } else {
                shown.trim_end_matches('/').to_string()
            };
            (key, shown)
        })
        .collect()
}

/// Adds `path_change` to `data` when `PATH` gained or lost folders.
fn add_path_change(plan: &Plan, data: &mut Value) {
    if let Some(change) = path_change(plan, &plan.selection) {
        data["path_change"] = json!({ "added": change.added, "removed": change.removed });
    }
}

/// `choices` as JSON. `one_at_a_time` is null for a unit that may run beside
/// others according to `store`.
fn choices_json(plan: &Plan, store: &PassStore, choices: &[Choice]) -> Value {
    Value::Array(
        choices
            .iter()
            .map(|choice| {
                json!({
                    "id": choice.id,
                    "stack": choice.stack,
                    "project": choice.project_dir,
                    "reason": choice.reason.to_string(),
                    "one_at_a_time": plan.shown_cause(store, choice).map(|cause| match cause {
                        OneAtATime::Clash { path, kind } => {
                            json!({ "path": shown_path(path), "kind": kind })
                        }
                        OneAtATime::FailedBesideOthers => {
                            json!({ "path": null, "kind": "failed_beside_others" })
                        }
                    }),
                })
            })
            .collect(),
    )
}

// ---------------------------------------------------------------- explain

fn explain_report(plan: &Plan, paths: &[String]) -> Report {
    let mut human = Vec::new();
    let mut entries = Vec::new();
    for raw in paths {
        let path = normalize_path(raw);
        let hits = explaining_units(plan, &path);
        human.push(path.clone());
        let entry = select::engine::ignoring_entry(&path, &plan.user_ignore);
        if let Some(entry) = entry {
            human.push(format!(
                "  [test_select] ignore leaves it out: `{entry}` matches it"
            ));
        } else if hits.is_empty() {
            human.push(format!("  {}", no_unit_note(plan, &path)));
        }
        for hit in &hits {
            human.push(format!("  {}: {} ({})", hit.id, hit.why, hit.decision));
        }
        entries.push(json!({
            "path": path,
            "in_repository": plan.universe.contains(&path),
            "ignored": is_ignored(&path, &plan.ignore),
            "ignored_by": entry,
            "units": hits.iter().map(|hit| {
                let mut unit = json!({
                    "id": hit.id,
                    "why": hit.why,
                    "how": hit.how,
                    "selected": hit.selected,
                    "reason": hit.reason,
                });
                if let Some(import_path) = &hit.import_path {
                    unit["import_path"] = json!(import_path);
                }
                unit
            }).collect::<Vec<_>>(),
        }));
    }
    let always = always_running_units(plan);
    if !always.is_empty() {
        human.push("Units that always run:".to_string());
        for (id, why) in &always {
            human.push(format!("  {id}: {why}"));
        }
    }
    let mut data = json!({
        "explain": entries,
        "always_run": always
            .iter()
            .map(|(id, why)| json!({ "id": id, "why": why }))
            .collect::<Vec<_>>(),
    });
    let mut human = human.join("\n");
    plan.report_listed(false, &mut data, &mut human);
    plan.report_left_out_targets(false, &mut data, &mut human);
    plan.report_workspace_features(false, &mut data, &mut human);
    plan.report_left_out(&mut data, &mut human);
    Report::new(COMMAND, data, human).with_next(vec!["phase test-changed --dry-run".to_string()])
}

/// One unit that has the explained path among its inputs.
struct Hit {
    id: String,
    /// What the unit did with the path, in words.
    why: String,
    /// The same as one word per fact: `read`, `compiled`, `listed`,
    /// `listed-folder`, `absent`, `written`, `static-import`, `input`.
    how: Vec<&'static str>,
    /// The shortest import path from the unit to the explained path, when the
    /// stack computes one and the unit's import graph holds the path.
    import_path: Option<Vec<String>>,
    selected: bool,
    reason: String,
    decision: String,
}

fn explaining_units(plan: &Plan, path: &str) -> Vec<Hit> {
    let mut hits = Vec::new();
    let listings = PytestListings::new(&plan.root, &plan.universe, &plan.projects);
    for (index, project) in plan.projects.iter().enumerate() {
        let graph = owner(plan, index).map(|entry| entry.graph.as_ref());
        for unit in &project.units {
            let Some(choice) = plan.selection.get(&unit.id) else {
                continue;
            };
            let facts = match traced_pass_of(plan, &unit.id) {
                Some(traced) => {
                    let is_left_out = || {
                        let read = read_paths(traced.observations.keys());
                        listings.leaves_out(path, &listings.named_tests(unit, read))
                    };
                    observed_facts(&plan.root, unit, traced, path, is_left_out)
                }
                None if choice.inputs.contains_key(path) => {
                    vec![(input_kind(project, unit, path).to_string(), "input")]
                }
                None => Vec::new(),
            };
            if facts.is_empty() {
                continue;
            }
            let in_import_graph = matches!(&unit.deps, Deps::Files(files) if files.contains(path));
            let import_path = if in_import_graph {
                graph
                    .and_then(|g| g.import_path(&plan.universe, &plan.root, unit, path))
                    .filter(|chain| !chain.is_empty())
            } else {
                None
            };
            let mut why = facts
                .iter()
                .map(|(words, _)| words.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if let Some(chain) = &import_path {
                why.push_str(&format!(", via {}", chain.join(" -> ")));
            }
            let selected = choice.reason.selects();
            let reason = choice.reason.to_string();
            let decision = if selected {
                format!("selected: {reason}")
            } else {
                format!("skipped: {reason}")
            };
            hits.push(Hit {
                id: unit.id.clone(),
                why,
                how: facts.iter().map(|(_, how)| *how).collect(),
                import_path,
                selected,
                reason,
                decision,
            });
        }
    }
    hits.sort_by(|a, b| a.id.cmp(&b.id));
    hits
}

/// The traced pass that decides the unit: only with a working tracer, and
/// only when the pass can be trusted to skip a run.
fn traced_pass_of<'a>(plan: &'a Plan, id: &str) -> Option<&'a TracedPass> {
    if !plan.tracing.traced() {
        return None;
    }
    plan.store
        .get(id)?
        .trace
        .as_ref()
        .filter(|traced| traced.untraceable.is_none())
}

/// What the unit's last traced pass did with `path` in the checkout at `root`
/// (words and one-word kind), in a fixed order: the observations, then the
/// static import. An absolute `path` names a file outside the repository
/// (GitHub #86). A search of a folder counts only for the paths it finds, and
/// the words name its pattern. A listing [`WITHOUT_TESTS`] does not count when
/// `is_left_out` says that it leaves out the name of `path`.
fn observed_facts(
    root: &Path,
    unit: &TestUnit,
    traced: &TracedPass,
    path: &str,
    is_left_out: impl Fn() -> bool,
) -> Vec<(String, &'static str)> {
    let static_import = matches!(&unit.deps, Deps::Files(files) if files.contains(path));
    let rust = unit.stack == crate::select::Stack::Rust;
    // An outside file stands in the records behind `abs:`, with the separators
    // of the system.
    let outside = Path::new(path)
        .is_absolute()
        .then(|| {
            format!(
                "{}{}",
                trace::ABS_PREFIX,
                Path::new(path).components().as_path().display()
            )
        })
        .map(|path| {
            if cfg!(windows) {
                path.replace('/', "\\")
            } else {
                path
            }
        });
    let path = outside.as_deref().unwrap_or(path);
    let same = |a: &str, b: &str| {
        a == b || (cfg!(windows) && outside.is_some() && a.eq_ignore_ascii_case(b))
    };
    let on_disk = root.join(path.strip_prefix(trace::ABS_PREFIX).unwrap_or(path));
    let separator = if outside.is_some() {
        std::path::MAIN_SEPARATOR
    } else {
        '/'
    };
    let folder = path.rsplit_once(separator).map_or("", |(folder, _)| folder);
    let mut facts = Vec::new();
    let mut seen = BTreeSet::new();
    for (observation, digest) in &traced.observations {
        let fact = match observation {
            // The compiler read a source of a Rust test binary: its
            // dep-info lists it, the program never opens it.
            Observation::Read(p) if same(p, path) && rust && static_import => {
                ("compiled it", "compiled")
            }
            Observation::Read(p) if same(p, path) => ("read it", "read"),
            Observation::Listed(p) if same(p, path) => ("listed it", "listed"),
            Observation::Listed(p) if same(p, folder) && !path.is_empty() => {
                if digest.starts_with(WITHOUT_TESTS) && is_left_out() {
                    continue;
                }
                ("listed its folder", "listed-folder")
            }
            Observation::Searched { folder: p, .. } if same(p, path) => ("listed it", "listed"),
            Observation::Searched { folder: p, pattern }
                if same(p, folder) && trace::search_finds(pattern, &on_disk) =>
            {
                ("listed its folder", "listed-folder")
            }
            Observation::Absent(p) if same(p, path) => {
                ("looked for it while it was missing", "absent")
            }
            Observation::Written(p) if same(p, path) => ("wrote it", "written"),
            _ => continue,
        };
        let (words, how) = fact;
        if seen.insert(how) {
            let words = match observation {
                Observation::Searched { pattern, .. } => {
                    format!("{words} ({})", trace::shown_pattern(pattern))
                }
                _ => words.to_string(),
            };
            facts.push((words, how));
        }
    }
    if static_import {
        facts.push(("static import".to_string(), "static-import"));
    }
    facts
}

/// The units that run every time, with why: no tracer, a last pass that was
/// not traced (or none), or a trace that cannot be trusted.
fn always_running_units(plan: &Plan) -> Vec<(String, String)> {
    let mut units = Vec::new();
    for project in &plan.projects {
        for unit in &project.units {
            if plan.selection.get(&unit.id).is_none() {
                continue;
            }
            let why = match &plan.tracing {
                Tracing::Off(reason) => Some(format!("untraceable: no tracer ({reason})")),
                Tracing::On => match plan.store.get(&unit.id).map(|record| record.trace.as_ref()) {
                    Some(Some(traced)) => traced
                        .untraceable
                        .as_ref()
                        .map(|reason| format!("untraceable: {reason}")),
                    Some(None) | None => Some("no traced pass yet".to_string()),
                },
            };
            if let Some(why) = why {
                units.push((unit.id.clone(), why));
            }
        }
    }
    units.sort();
    units
}

/// How `path` became an input of `unit` (a unit without a trusted traced pass).
fn input_kind(project: &Project, unit: &TestUnit, path: &str) -> &'static str {
    match &unit.deps {
        Deps::Files(files) if files.contains(path) => "a dependency of the unit",
        _ if project.global_files.contains(path) => "a global file of the project",
        Deps::Global if in_dir(path, &project.dir) => {
            "in the project of a unit that depends on the whole project"
        }
        _ => "a file the unit may read at run time (shared by the project's units)",
    }
}

fn no_unit_note(plan: &Plan, path: &str) -> String {
    if Path::new(path).is_absolute() {
        "no test unit has it as an input".to_string()
    } else if !plan.universe.contains(path) {
        "not a file of the repository, so no unit has it as an input".to_string()
    } else if is_ignored(path, &plan.ignore) {
        "matches the ignore list, so no unit has it as an input".to_string()
    } else {
        "no test unit has it as an input".to_string()
    }
}

/// A path as the file universe writes it: `/` separators, no `./` prefix.
fn normalize_path(raw: &str) -> String {
    let mut path = raw.trim().replace('\\', "/");
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.to_string();
    }
    path
}

// ---------------------------------------------------------------- run

fn run_selected(
    repo: &Repo,
    ctx: &Ctx,
    mut plan: Plan,
    all: bool,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
    jobs: usize,
) -> Result<Report, PhaseError> {
    let selection = &plan.selection;

    for warning in plan.warnings() {
        warn_line(ctx, &warning);
    }
    echo_line(ctx, &selection_text(&plan, selection));
    for choice in &selection.skipped {
        echo_line(ctx, &step_line(&choice.id, "skipped", 0.0));
    }

    let outcome = execute(repo, ctx, &plan, tracers, untraced, jobs);
    skip_same_programs(&mut plan.selection, &outcome.same_programs);
    if let Some(error) = &outcome.ended_by {
        let mut report = early_end_report(&plan, all, false, &outcome, error);
        report_times(&outcome, &mut report);
        return Ok(report);
    }
    leave_mark(ctx, &plan, all, false);
    let mut report = run_report(&plan, all, &outcome);
    report_times(&outcome, &mut report);
    report_covered_checks(repo, ctx, &plan, &outcome, &mut report);
    Ok(report)
}

/// Moves the units of `same`, whose program is the same as at their last pass
/// ([`TracedRuns::same_programs`]), from the selected units to the skipped ones.
fn skip_same_programs(selection: &mut Selection, same: &BTreeMap<String, String>) {
    for (id, sha) in same {
        let reason = Reason::Unchanged { sha: sha.clone() };
        let selected = &mut selection.selected;
        let moved = selected.extract_if(.., |choice| choice.id == *id);
        selection.skipped.extend(moved.map(|choice| Choice {
            reason: reason.clone(),
            ..choice
        }));
    }
    selection.skipped.sort_by(|a, b| a.id.cmp(&b.id));
}

/// Runs the selected units of `plan` (traced when the tracer works), records
/// every result in the pass store and returns what the run gave back. An error
/// that ended the run early is in [`Executed::ended_by`].
fn execute(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
    jobs: usize,
) -> Executed {
    let mut recorder = Recorder::new(repo, ctx, plan);
    recorder.estimate_run(ctx, plan, jobs);
    let outcome = if plan.tracing.traced() {
        run_traced(repo, ctx, plan, tracers, untraced, jobs, &mut recorder)
    } else {
        run_untraced(repo, ctx, plan, &mut recorder)
    };
    let seconds = recorder.timing.start.elapsed().as_secs_f64();
    if outcome.is_ok() {
        recorder.record_run_times();
    }
    // An early end keeps the passes recorded so far, in the main file as after
    // every other run; the original error is the one that ended the run.
    let saved = recorder.store.save();
    if let (Err(_), Err(error)) = (&outcome, &saved) {
        recorder.warnings.push(format!(
            "warning: the passes of this run could not be saved: {error}"
        ));
    }
    recorder.warnings.extend(recorder.watch.take_warnings());
    Executed {
        results: recorder.results,
        failed_once: recorder.failed_once,
        same_programs: recorder.same_programs,
        warnings: recorder.warnings,
        clashes: recorder.clashes,
        findings: recorder.findings,
        store: recorder.store,
        expected_seconds: recorder.timing.expected_seconds,
        seconds,
        ended_by: outcome.and(saved).err(),
    }
}

/// What a run of the selected units gave back.
struct Executed {
    results: Vec<UnitResult>,
    /// The units that failed beside others and had to run again alone.
    failed_once: BTreeSet<String>,
    /// See [`TracedRuns::same_programs`].
    same_programs: BTreeMap<String, String>,
    /// The warnings of the run itself: clashes and the retry ladder.
    warnings: Vec<String>,
    /// See [`Recorder::clashes`].
    clashes: BTreeMap<String, BTreeSet<String>>,
    /// What the run learned about its Rust lib and doc units.
    findings: RunFindings,
    /// The pass store after the run.
    store: PassStore,
    /// See [`Timing::expected_seconds`].
    expected_seconds: Option<f64>,
    /// How long the run took, with its preparation.
    seconds: f64,
    /// The error that ended the run before every unit had a result.
    ended_by: Option<PhaseError>,
}

/// Adds the expected and the real time of the run to the JSON data of `report`
/// and, when it ran to its end, to the human text.
fn report_times(outcome: &Executed, report: &mut Report) {
    report.data["expected_seconds"] = json!(outcome.expected_seconds);
    report.data["seconds"] = json!(outcome.seconds);
    if outcome.ended_by.is_none()
        && let Some(expected) = outcome.expected_seconds
        && let Some(line) = estimate::end_line(expected, outcome.seconds)
    {
        report.human.push_str(&format!("\n{line}"));
    }
}

/// The [`Watch`] over the test commands of one run, and what this run reported
/// to the queue. It starts a thread, so a run makes it only after its turn in the
/// queue, which changes the environment of this process.
struct UnitWatch {
    watch: Watch,
    /// An in-process caller (`quiet`) has no seat of its own, so it reports
    /// nothing.
    quiet: bool,
    /// Unit id -> its usual seconds, for the selected units with a known time.
    usual: BTreeMap<String, f64>,
    /// The expected end that the queue knows, sent again with every slow test.
    expected_end: Arc<Mutex<Option<String>>>,
    /// The printed warnings, for the report.
    warnings: Arc<Mutex<Vec<String>>>,
}

impl UnitWatch {
    fn start(ctx: &Ctx, plan: &Plan) -> Self {
        let usual = selected_by_project(plan)
            .into_iter()
            .flat_map(|(_, units)| units)
            .filter_map(|unit| Some((unit.id.clone(), plan.store.usual_seconds(&unit.id)?)))
            .collect();
        let quiet = ctx.quiet;
        let expected_end = Arc::new(Mutex::new(None));
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let (end, lines) = (Arc::clone(&expected_end), Arc::clone(&warnings));
        let warn = move |line: &str| {
            warn_unless(quiet, line);
            lines
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(line.to_string());
        };
        let report = move |slow: &[SlowTest]| {
            let end = end.lock().unwrap_or_else(PoisonError::into_inner).clone();
            report_progress(quiet, end, slow);
        };
        Self {
            watch: Watch::start(plan.slow_limits, warn, report),
            quiet,
            usual,
            expected_end,
            warnings,
        }
    }

    /// Watches one command that runs `units` until the guard is dropped. Units
    /// without a known time count as the mean of the others; when less than half
    /// are known, the time of the command is not.
    fn running(&self, units: &[&TestUnit]) -> Running {
        let name = match units {
            [] => String::new(),
            [only] => only.id.clone(),
            [first, rest @ ..] => format!("{} and {} more", first.id, rest.len()),
        };
        let known: Vec<f64> = units
            .iter()
            .filter_map(|unit| self.usual.get(&unit.id).copied())
            .collect();
        let usual = (!known.is_empty() && known.len() * 2 >= units.len())
            .then(|| known.iter().sum::<f64>() * units.len() as f64 / known.len() as f64);
        self.watch.running(name, usual)
    }

    /// Tells the queue that this run ends in about `seconds`. No test runs yet,
    /// so none is slow.
    fn report_expected_end(&self, seconds: f64) {
        let end = Duration::try_from_secs_f64(seconds)
            .ok()
            .and_then(|left| TimeDelta::from_std(left).ok())
            .and_then(|left| Utc::now().checked_add_signed(left));
        if let Some(end) = end {
            let end = Some(end.to_rfc3339_opts(SecondsFormat::Secs, true));
            self.expected_end
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone_from(&end);
            report_progress(self.quiet, end, &[]);
        }
    }

    fn take_warnings(&self) -> Vec<String> {
        std::mem::take(&mut *self.warnings.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn report_progress(quiet: bool, expected_end: Option<String>, slow: &[SlowTest]) {
    if !quiet {
        queue::report_progress(&Progress {
            expected_end,
            slow: slow.to_vec(),
        });
    }
}

// ---------------------------------------------------------------- audit

/// `--audit`: the selection is computed first, then every unit runs, traced,
/// and every result is recorded as in a normal run. A unit that fails although
/// the selection would have skipped it is reported as `MISSED <unit>`; a
/// failing selected unit is reported as `failed <unit>  (it was selected)`.
/// Any failing unit fails the audit.
fn run_audit(
    repo: &Repo,
    ctx: &Ctx,
    mut plan: Plan,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
    jobs: usize,
) -> Result<Report, PhaseError> {
    let mut chosen = plan.selection.clone();
    for warning in plan.warnings() {
        warn_line(ctx, &warning);
    }
    echo_line(ctx, &selection_text(&plan, &chosen));
    echo_line(
        ctx,
        &format!("audit: running all {} test units", plan.unit_count()),
    );
    select_skipped(&mut plan.selection, |_| true, &Reason::All);

    let outcome = execute(repo, ctx, &plan, tracers, untraced, jobs);
    skip_same_programs(&mut chosen, &outcome.same_programs);
    if let Some(error) = &outcome.ended_by {
        let mut report = early_end_report(&plan, false, true, &outcome, error);
        report_times(&outcome, &mut report);
        return Ok(report);
    }
    leave_mark(ctx, &plan, false, true);
    let missed = missed_units(&chosen, &outcome.results);
    let audit = LastAudit {
        at: timestamp_now(),
        commit: repo.head_sha().unwrap_or_default(),
        units: plan.unit_count(),
        missed: missed.iter().map(ToString::to_string).collect(),
    };
    if let Err(error) = audit.save(&repo.phase_dir()) {
        warn_line(
            ctx,
            &format!("warning: the result of the audit could not be saved: {error}"),
        );
    }
    let mut report = audit_report(&plan, &chosen, &outcome, &missed);
    report_times(&outcome, &mut report);
    report_covered_checks(repo, ctx, &plan, &outcome, &mut report);
    Ok(report)
}

/// Tells the `phase run test` around this run, if any, which of its task checks
/// this run covered (DEC-087), and adds them and the uncovered ones with their
/// reasons to `report`. A check whose units all passed is reported also when
/// other units failed.
fn report_covered_checks(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    outcome: &Executed,
    report: &mut Report,
) {
    let Some(files) = CheckFiles::from_env(&repo.phase_dir()) else {
        return;
    };
    let answers = plan.listed.iter().filter_map(|tests| tests.answer.as_ref());
    let proof = Proof {
        root: &plan.root,
        projects: &plan.projects,
        passed: passed_units(&plan.selection, &outcome.results),
        failed: outcome
            .results
            .iter()
            .filter(|result| !result.passed)
            .map(|result| result.id.as_str())
            .collect(),
        without_unit: answers
            .flat_map(|answer| answer.not_in_git.iter().chain(&answer.ignored))
            .map(String::as_str)
            .collect(),
        rust_args: &plan.rust_args,
        python_runner: plan.python_runner.as_deref(),
        js_runner: plan.js_runner.as_deref(),
    };
    match files.report(&proof) {
        Ok((covered, not_covered)) => {
            if !covered.is_empty() {
                report.human.push_str(&format!(
                    "\nTask checks covered by this run: {}",
                    covered.join(", ")
                ));
            }
            for (task, reason) in not_covered.iter().take(MAX_NOT_COVERED_SHOWN) {
                report
                    .human
                    .push_str(&format!("\n{task}: runs again, {reason}"));
            }
            if not_covered.len() > MAX_NOT_COVERED_SHOWN {
                report.human.push_str(&format!(
                    "\nand {} more",
                    not_covered.len() - MAX_NOT_COVERED_SHOWN
                ));
            }
            report.data["covered_checks"] = json!(covered);
            report.data["not_covered"] = json!(
                not_covered
                    .iter()
                    .map(|(task, reason)| json!({ "task": task, "reason": reason }))
                    .collect::<Vec<_>>()
            );
        }
        Err(error) => warn_line(
            ctx,
            &format!(
                "warning: `phase run test` will not know which task checks this run covered: {error}"
            ),
        ),
    }
}

/// Tells the `phase run test` around this run, if any, what ran (DEC-079).
fn leave_mark(ctx: &Ctx, plan: &Plan, all: bool, audit: bool) {
    let Some(path) = std::env::var_os(SELECTION_PATH_VAR).filter(|path| !path.is_empty()) else {
        return;
    };
    let stacks = plan.projects.iter().map(|project| project.stack.name());
    let mark = Mark {
        all,
        audit,
        traced: plan.tracing.traced(),
        ..Mark::new(&plan.root, stacks, &plan.selection)
    };
    let path = PathBuf::from(path);
    if let Err(error) = mark.append_to(&path) {
        warn_line(
            ctx,
            &format!(
                "warning: `phase run test` will not know what this run picked: {} cannot be written: {error}",
                path.display()
            ),
        );
    }
}

/// The units that failed although `chosen` would have skipped them, sorted.
fn missed_units<'a>(chosen: &Selection, results: &'a [UnitResult]) -> Vec<&'a str> {
    let skipped: BTreeSet<&str> = chosen.skipped_ids().into_iter().collect();
    let mut missed: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed && skipped.contains(result.id.as_str()))
        .map(|result| result.id.as_str())
        .collect();
    missed.sort_unstable();
    missed
}

fn audit_report(plan: &Plan, chosen: &Selection, outcome: &Executed, missed: &[&str]) -> Report {
    let Executed {
        results, warnings, ..
    } = outcome;
    let mut failed_selected: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed && !missed.contains(&result.id.as_str()))
        .map(|result| result.id.as_str())
        .collect();
    failed_selected.sort_unstable();
    let passed = results.iter().filter(|result| result.passed).count();

    let mut lines = plan.warnings();
    lines.extend(warnings.iter().cloned());
    for id in &failed_selected {
        lines.push(format!("failed {id}  (it was selected)"));
    }
    for id in missed {
        lines.push(format!("MISSED {id}"));
    }
    if missed.is_empty() {
        lines.push(format!(
            "audit: no failing unit was outside the selection ({} selected, {} skipped)",
            chosen.selected.len(),
            chosen.skipped.len()
        ));
    }
    let mut data = json!({
        "dry_run": false,
        "all": false,
        "audit": true,
        "traced": plan.tracing.traced(),
        "warning": plan.tracing.warning(),
        "units": plan.unit_count(),
        "selected": choices_json(plan, &outcome.store, &chosen.selected),
        "skipped": choices_json(plan, &outcome.store, &chosen.skipped),
        "same_program": outcome.same_programs.keys().collect::<Vec<_>>(),
        "clashes": clashes_json(&outcome.clashes),
        "results": results.iter().map(|result| json!({
            "id": result.id,
            "passed": result.passed,
            "seconds": result.seconds,
        })).collect::<Vec<_>>(),
        "passed": passed,
        "failed": results.len() - passed,
        "units_without_result": [],
        "missed": missed,
        "failed_selected": failed_selected,
        "ok": missed.is_empty() && failed_selected.is_empty(),
    });
    let mut human = lines.join("\n");
    report_lib_findings(&outcome.findings, true, &mut data, &mut human);
    plan.report_listed(true, &mut data, &mut human);
    plan.report_left_out_targets(true, &mut data, &mut human);
    plan.report_workspace_features(true, &mut data, &mut human);
    plan.report_left_out(&mut data, &mut human);
    let report = Report::new(COMMAND, data, human);
    if !missed.is_empty() {
        report
            .with_next(vec![
                "phase test-changed --explain <path of the failing unit's input>".to_string(),
            ])
            .with_failure(format!(
                "{} test unit(s) failed that the selection would have skipped: {}",
                missed.len(),
                missed.join(", ")
            ))
    } else if !failed_selected.is_empty() {
        report
            .with_next(vec!["phase test-changed".to_string()])
            .with_failure(format!(
                "{} selected test unit(s) failed: {}",
                failed_selected.len(),
                failed_selected.join(", ")
            ))
    } else {
        report.with_next(vec!["phase status".to_string()])
    }
}

/// The `clashes` list of the JSON of a run: every clashing path with the number
/// of its units, most units first.
fn clashes_json(clashes: &BTreeMap<String, BTreeSet<String>>) -> Value {
    let paths = clashes
        .iter()
        .map(|(path, units)| (path.as_str(), units.len()));
    most_shared(paths)
        .into_iter()
        .map(|(path, units)| json!({ "path": shown_path(path), "units": units }))
        .collect()
}

/// The selected units of every project, with the project's index, in
/// registry order; projects without a selected unit are left out.
fn selected_by_project(plan: &Plan) -> Vec<(usize, Vec<&TestUnit>)> {
    let wanted: BTreeSet<&str> = plan.selection.selected_ids().into_iter().collect();
    plan.projects
        .iter()
        .enumerate()
        .map(|(index, project)| {
            let units: Vec<&TestUnit> = project
                .units
                .iter()
                .filter(|unit| wanted.contains(unit.id.as_str()))
                .collect();
            (index, units)
        })
        .filter(|(_, units)| !units.is_empty())
        .collect()
}

/// The stack entry that owns project `index`.
fn owner(plan: &Plan, index: usize) -> Option<&StackEntry> {
    plan.owners.get(index).and_then(|i| plan.entries.get(*i))
}

/// Estimates the run of the units `parallel` and `serial` from their times in
/// `store`.
fn estimate_units<'u>(
    store: &PassStore,
    parallel: impl Iterator<Item = &'u TestUnit>,
    serial: impl Iterator<Item = &'u TestUnit>,
    jobs: usize,
) -> Option<Estimate> {
    let usual = |unit: &TestUnit| store.usual_seconds(&unit.id);
    let parallel: Vec<Option<f64>> = parallel.map(usual).collect();
    let serial: Vec<Option<f64>> = serial.map(usual).collect();
    estimate(&parallel, &serial, jobs, store.run_times())
}

/// Estimates the whole run of the selected units of `plan`, before anything is
/// built.
fn estimate_plan(plan: &Plan, store: &PassStore, jobs: usize) -> Option<Estimate> {
    let (mut parallel, mut serial) = (Vec::new(), Vec::new());
    for (index, units) in selected_by_project(plan) {
        let Some(project) = plan.projects.get(index) else {
            continue;
        };
        for unit in units {
            // Without the tracer the projects run one after the other.
            let is_serial = !plan.tracing.traced()
                || (plan.serial_cause(store, &unit.id).is_some()
                    && !plan.is_offered(store, project, unit));
            if is_serial {
                serial.push(unit);
            } else {
                parallel.push(unit);
            }
        }
    }
    estimate_units(store, parallel.into_iter(), serial.into_iter(), jobs)
}

/// The expected and the real times of a run.
struct Timing {
    start: Instant,
    /// When the preparation, mostly the build, was over. A run without the
    /// tracer builds inside the calls of its runner, so there it is `start`.
    tests_start: Instant,
    /// The time of the whole run as estimated at its start.
    expected_seconds: Option<f64>,
    /// [`Estimate::raw_seconds`] of the units that really run.
    raw_seconds: Option<f64>,
    /// True when a unit never ran because it could not be built.
    has_build_failure: bool,
}

/// Records the results of a run and keeps the pass store.
struct Recorder {
    store: PassStore,
    results: Vec<UnitResult>,
    /// See [`Executed::failed_once`].
    failed_once: BTreeSet<String>,
    /// See [`TracedRuns::same_programs`].
    same_programs: BTreeMap<String, String>,
    warnings: Vec<String>,
    /// Every clashing path of the run and the units that clashed on it.
    clashes: BTreeMap<String, BTreeSet<String>>,
    findings: RunFindings,
    /// Unit id -> the folders that only its pytest process listed, for the units
    /// to which such a listing means nothing.
    pytest_folders: BTreeMap<String, PytestFolders>,
    sha: String,
    at: String,
    last_save: Instant,
    /// How long after `last_save` the next one is due.
    save_pause: Duration,
    timing: Timing,
    watch: Arc<UnitWatch>,
}

impl Recorder {
    fn new(repo: &Repo, ctx: &Ctx, plan: &Plan) -> Self {
        let start = Instant::now();
        Self {
            store: plan.store.clone(),
            results: Vec::new(),
            failed_once: BTreeSet::new(),
            same_programs: BTreeMap::new(),
            warnings: Vec::new(),
            clashes: BTreeMap::new(),
            findings: RunFindings::default(),
            pytest_folders: BTreeMap::new(),
            sha: repo.head_sha().unwrap_or_default(),
            at: timestamp_now(),
            last_save: Instant::now(),
            save_pause: SAVE_INTERVAL,
            timing: Timing {
                start,
                tests_start: start,
                expected_seconds: None,
                raw_seconds: None,
                has_build_failure: false,
            },
            watch: Arc::new(UnitWatch::start(ctx, plan)),
        }
    }

    /// Estimates the whole run from the selection, before anything is built, and
    /// tells the user and the queue.
    fn estimate_run(&mut self, ctx: &Ctx, plan: &Plan, jobs: usize) {
        let Some(expected) = estimate_plan(plan, &self.store, jobs) else {
            return;
        };
        let tests = selected_by_project(plan)
            .iter()
            .map(|(_, units)| units.len())
            .sum();
        self.timing.expected_seconds = Some(expected.seconds);
        self.timing.raw_seconds = Some(expected.raw_seconds);
        if let Some(line) = estimate::start_line(expected.seconds, tests) {
            echo_line(ctx, &line);
        }
        self.watch.report_expected_end(expected.seconds);
    }

    /// Notes that the preparation is over and only the units of `expected` are
    /// left to run, and tells the queue the new end.
    fn tests_start(&mut self, expected: Option<Estimate>) {
        self.timing.tests_start = Instant::now();
        self.timing.raw_seconds = expected.map(|expected| expected.raw_seconds);
        if let Some(expected) = expected {
            let preparation = estimate::preparation(self.store.run_times());
            self.watch
                .report_expected_end(expected.seconds - preparation);
        }
    }

    /// Records how long the finished run took compared to its estimate, unless a
    /// unit did not run: it could not be built, or its command could not be
    /// started ([`missing_result`]).
    fn record_run_times(&mut self) {
        let all_ran = !self.timing.has_build_failure
            && self
                .results
                .iter()
                .all(|result| result.passed || result.seconds > 0.0);
        let Some(raw_seconds) = self.timing.raw_seconds.filter(|_| all_ran) else {
            return;
        };
        let Timing {
            start, tests_start, ..
        } = self.timing;
        self.store.record_run_times(RunTimes {
            raw_seconds,
            actual_seconds: tests_start.elapsed().as_secs_f64(),
            prepare_seconds: tests_start.duration_since(start).as_secs_f64(),
        });
    }

    /// Records the finished result of one unit: keeps it for the report and,
    /// when it passed, remembers how long it took (T-506).
    fn push_result(&mut self, result: UnitResult) {
        if result.passed {
            self.store.record_seconds(&result.id, result.seconds);
        }
        self.results.push(result);
    }

    /// Adds the new results to the store when the last time is long enough ago,
    /// see [`pause_after_save`].
    fn save_now_and_then(&mut self) -> Result<(), PhaseError> {
        if self.last_save.elapsed() >= self.save_pause {
            let start = Instant::now();
            self.store.add()?;
            self.save_pause = pause_after_save(start.elapsed());
            self.last_save = Instant::now();
        }
        Ok(())
    }
}

/// How long no further save happens after one that took `took`.
pub fn pause_after_save(took: Duration) -> Duration {
    took.saturating_mul(SAVE_PAUSE_FACTOR).max(SAVE_INTERVAL)
}

/// Runs the selected units of every project through the stack's runner,
/// untraced, and records each result as an untraced pass or a failure.
fn run_untraced(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    recorder: &mut Recorder,
) -> Result<(), PhaseError> {
    for (index, units) in selected_by_project(plan) {
        let (Some(project), Some(entry)) = (plan.projects.get(index), owner(plan, index)) else {
            continue;
        };
        let (results, error) = run_project(repo, ctx, plan, entry, project, &units, recorder);
        for result in results {
            if let Some(choice) = plan.selection.get(&result.id) {
                recorder
                    .store
                    .record_result(choice, result.passed, &recorder.sha, &recorder.at);
            }
            recorder.push_result(result);
        }
        if let Some(error) = error {
            return Err(error);
        }
        // After every project, so a later crash keeps the passes.
        recorder.store.add()?;
    }
    Ok(())
}

/// Runs `units` of `project` without the tracer, all in one go. When a command
/// of that run cannot be started, the units run one at a time instead, and one
/// whose own command cannot be started fails. Any other error ends the run: it
/// is returned with the results so far.
fn run_project(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    entry: &StackEntry,
    project: &Project,
    units: &[&TestUnit],
    recorder: &mut Recorder,
) -> (Vec<UnitResult>, Option<PhaseError>) {
    if units.len() > 1 {
        match run_units(repo, ctx, plan, entry, project, units, recorder) {
            Ok(results) => return (results, None),
            Err(error) => match runner::start_failure(&error) {
                Some(failure) => {
                    let command = failure.command.as_deref();
                    call_not_started(ctx, units.len(), &failure, command, recorder);
                }
                None => return (Vec::new(), Some(error)),
            },
        }
    }
    let mut results = Vec::with_capacity(units.len());
    for unit in units {
        match run_units(repo, ctx, plan, entry, project, &[*unit], recorder) {
            Ok(result) => results.extend(result),
            Err(error) => match runner::start_failure(&error) {
                Some(failure) => {
                    let command = failure.command.as_deref();
                    results.push(unit_not_started(ctx, unit, &failure, command, recorder));
                }
                None => return (results, Some(error)),
            },
        }
    }
    (results, None)
}

/// Why `command` could not be started, in short: the error of the system and
/// the first [`MAX_COMMAND_SHOWN`] characters of the command.
fn start_reason(failure: &StartFailure, command: Option<&str>) -> String {
    let Some(command) = command else {
        return failure.reason.clone();
    };
    let mut shown: String = command.chars().take(MAX_COMMAND_SHOWN).collect();
    if shown.len() < command.len() {
        shown.push_str("...");
    }
    format!("{}: `{shown}`", failure.reason)
}

/// Why a runner did not list its test files; of a command that could not be
/// started only the first characters are shown.
fn listing_error(error: &PhaseError) -> String {
    match runner::start_failure(error) {
        Some(failure) => start_reason(&failure, failure.command.as_deref()),
        None => error.to_string(),
    }
}

/// Says that the command of `unit` could not be started and returns its failed
/// result.
fn unit_not_started(
    ctx: &Ctx,
    unit: &TestUnit,
    failure: &StartFailure,
    command: Option<&str>,
    recorder: &mut Recorder,
) -> UnitResult {
    let warning = format!(
        "warning: {} failed, because its command could not be started: {}",
        unit.id,
        start_reason(failure, command)
    );
    warn_line(ctx, &warning);
    recorder.warnings.push(warning);
    missing_result(unit, ctx)
}

/// Says that a call of `count` units could not be started, so they run one at
/// a time.
fn call_not_started(
    ctx: &Ctx,
    count: usize,
    failure: &StartFailure,
    command: Option<&str>,
    recorder: &mut Recorder,
) {
    let warning = format!(
        "warning: a call of {count} test units could not be started, so they run one at a time: {}",
        start_reason(failure, command)
    );
    warn_line(ctx, &warning);
    recorder.warnings.push(warning);
}

/// Runs `units` of `project` with the runner of `entry` in one go and returns
/// one result per unit, in the order of `units`. What a Rust run learned about
/// its lib and doc units goes to `recorder`.
///
/// The call is watched, except one that also builds Rust test programs: nobody
/// knows how long a build takes, and it is no test that hangs.
fn run_units(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    entry: &StackEntry,
    project: &Project,
    units: &[&TestUnit],
    recorder: &mut Recorder,
) -> Result<Vec<UnitResult>, PhaseError> {
    let builds = entry.stack == Stack::Rust && units.iter().any(|unit| unit.run.kind != "doc");
    let _running = (!builds).then(|| recorder.watch.running(units));
    let reported = if entry.stack == Stack::Rust {
        let (results, findings) = RustRunner::new(plan.rust_args.clone()).run_with_findings(
            repo.root(),
            project,
            units,
            ctx.echo(),
        )?;
        recorder.findings.extend(findings);
        results
    } else {
        entry.runner.run(repo.root(), project, units, ctx.echo())?
    };
    Ok(units
        .iter()
        .map(|unit| {
            reported
                .iter()
                .find(|result| result.id == unit.id)
                .cloned()
                .unwrap_or_else(|| missing_result(unit, ctx))
        })
        .collect())
}

/// One unit that runs alone, under the tracer unless `untraced` is set.
struct TracedJob<'a> {
    /// The index of the unit's project in the plan.
    project: usize,
    unit: &'a TestUnit,
    command: UnitCommand,
    /// The folder of this unit run: the report and the `log` folder.
    dir: PathBuf,
    /// What the unit observed before it ran (a Rust unit's compile-time
    /// inputs); added to its trace.
    inputs: UnitInputs,
    /// The unit is known to fail only under the tracer, so it runs without it,
    /// see [`skips_tracer`].
    untraced: bool,
    /// The unit is marked to run one at a time, but see [`Plan::is_offered`].
    offered: bool,
}

/// Several units of one project that run in one traced call (DEC-078).
struct SharedCall<'a> {
    /// The index of the project in the plan.
    project: usize,
    /// The units of the call, each ready to run alone.
    jobs: Vec<TracedJob<'a>>,
    command: UnitCommand,
    /// The folder of the call, see [`TracedJob::dir`].
    dir: PathBuf,
    /// The files the command needs in `dir`, each with its text.
    files: Vec<(PathBuf, &'static str)>,
}

impl SharedCall<'_> {
    /// True when the call is split by worker process and by what its runner says
    /// ([`StackRunner::split_shared`]): a Vitest call.
    fn is_split_by_worker(&self) -> bool {
        self.jobs
            .first()
            .is_some_and(|job| job.unit.stack == Stack::Js)
    }
}

/// One traced command of the parallel batch.
#[derive(Clone, Copy)]
enum BatchJob<'a> {
    Alone(&'a TracedJob<'a>),
    Shared(&'a SharedCall<'a>),
}

impl BatchJob<'_> {
    fn command(&self) -> &UnitCommand {
        match self {
            BatchJob::Alone(job) => &job.command,
            BatchJob::Shared(call) => &call.command,
        }
    }

    fn units(&self) -> Vec<&TestUnit> {
        match self {
            BatchJob::Alone(job) => vec![job.unit],
            BatchJob::Shared(call) => call.jobs.iter().map(|job| job.unit).collect(),
        }
    }

    fn dir(&self) -> &Path {
        match self {
            BatchJob::Alone(job) => &job.dir,
            BatchJob::Shared(call) => &call.dir,
        }
    }

    /// The project of a job that cannot run beside every other job of the same
    /// project, and whether it must be the only one. Two `flutter test` or `dart
    /// test` processes race on the package's `build/` folder. A shared Vitest
    /// call starts a worker for each core; the files that have a call of their
    /// own run side by side.
    fn project_use(&self) -> Option<(usize, bool)> {
        let (project, unit, is_shared) = match self {
            BatchJob::Alone(job) => (job.project, job.unit, false),
            BatchJob::Shared(call) => (call.project, call.jobs.first()?.unit, true),
        };
        match unit.stack {
            Stack::Dart => Some((project, true)),
            Stack::Js => Some((project, is_shared)),
            Stack::Rust | Stack::Python => None,
        }
    }
}

/// A unit of the batch that has to run again, alone.
struct Retry<'a> {
    job: &'a TracedJob<'a>,
    /// True when the unit itself failed beside other units, so a pass alone
    /// shows that it clashed. False when its whole call failed.
    failed_itself: bool,
}

/// A unit of a shared call that has no result from it, with the reason: it has
/// to run in a call of its own, as if it had not been in the shared one.
type Unshared<'a> = (&'a TracedJob<'a>, String);

/// What a job of the batch leaves to do.
#[derive(Default)]
struct Again<'a> {
    retries: Vec<Retry<'a>>,
    unshared: Vec<Unshared<'a>>,
}

impl<'a> From<Vec<Retry<'a>>> for Again<'a> {
    fn from(retries: Vec<Retry<'a>>) -> Self {
        Self {
            retries,
            unshared: Vec::new(),
        }
    }
}

/// What one traced run of a unit gave back.
type JobOutcome = Result<(RunOutcome, SplitTrace), PhaseError>;

/// What one job of the batch gave back.
type BatchOutcome = Result<(RunOutcome, SplitTrace), PhaseError>;

/// Runs every selected unit under the tracer, up to `jobs` commands at a time,
/// and records each traced pass or failure. A unit runs alone unless its
/// stack's runner lets it share a call ([`StackRunner::shared_commands`]).
/// Units marked serial in the pass store run after the parallel batch, alone
/// and one at a time. A unit that is known to fail only under the tracer
/// ([`skips_tracer`]) runs like the others, but alone and without the tracer.
/// The units that cannot run alone run untraced afterwards and always run,
/// except a Rust doc unit without doc tests ([`doc_observations`]).
fn run_traced(
    repo: &Repo,
    ctx: &Ctx,
    plan: &Plan,
    tracers: &TracerFactory,
    untraced_runner: &UntracedRunner,
    jobs: usize,
    recorder: &mut Recorder,
) -> Result<(), PhaseError> {
    let root = repo.root();
    let trace_root = repo.phase_dir().join(STORE_DIR).join(TRACE_DIR);
    let pid = std::process::id();
    let mut runs_so_far = 0;
    // The process id keeps the folders of runs in other worktrees, which
    // share the phase folder, apart.
    let mut next_dir = || {
        runs_so_far += 1;
        trace_root.join(format!("{pid}-{runs_so_far}"))
    };

    let echo = ctx.echo();
    let normalizer = Normalizer::new(&TraceRoots::for_repo(repo), &plan.universe);
    let mut shared: Vec<SharedCall<'_>> = Vec::new();
    let mut alone: Vec<TracedJob<'_>> = Vec::new();
    let mut serial: Vec<TracedJob<'_>> = Vec::new();
    let mut untraced: Vec<(usize, Vec<&TestUnit>)> = Vec::new();
    let mut build_failures: Vec<UnitResult> = Vec::new();
    // Per JS project that can share a call: the units that a mark keeps out of it.
    let mut kept_out: Vec<BTreeMap<Option<String>, usize>> = Vec::new();
    let mut outputs = CargoOutputs::new(root, &plan.projects, &plan.universe, &plan.rust_args);
    for (index, units) in selected_by_project(plan) {
        let (Some(project), Some(entry)) = (plan.projects.get(index), owner(plan, index)) else {
            continue;
        };
        // Rust units run their test executables, built once per project.
        let rust_build = if project.stack == Stack::Rust {
            let build =
                RustBuild::build(root, project, &units, &plan.universe, &plan.rust_args, echo)?;
            recorder.findings.extend(build.lib_findings(&units));
            outputs.add(&normalizer, project, &build);
            Some(build)
        } else {
            None
        };
        let serial_before = serial.len();
        let mut plain = Vec::new();
        let mut parallel: Vec<TracedJob<'_>> = Vec::new();
        for unit in units {
            let dir = next_dir();
            let (command, inputs) = match &rust_build {
                Some(build) => {
                    if let Some(seconds) = build.failed(unit) {
                        build_failures.push(UnitResult {
                            id: unit.id.clone(),
                            passed: false,
                            seconds,
                        });
                        continue;
                    }
                    (build.unit_command(unit), build.unit_inputs(unit))
                }
                None => (
                    entry.runner.unit_command(root, project, unit, &dir)?,
                    UnitInputs::default(),
                ),
            };
            let Some(command) = command else {
                plain.push(unit);
                continue;
            };
            let mut job = TracedJob {
                project: index,
                unit,
                command,
                dir,
                inputs,
                untraced: false,
                offered: false,
            };
            job.untraced = skips_tracer(plan, &normalizer, &job);
            if plan.serial_cause(&recorder.store, &unit.id).is_some() {
                job.offered = !job.untraced && plan.is_offered(&recorder.store, project, unit);
                if job.offered {
                    parallel.push(job);
                } else {
                    serial.push(job);
                }
            } else {
                recorder.store.clear_serial(&unit.id);
                parallel.push(job);
            }
        }
        if !plain.is_empty() {
            untraced.push((index, plain));
        }
        let units: Vec<&TestUnit> = parallel
            .iter()
            .filter(|job| !job.untraced)
            .map(|job| job.unit)
            .collect();
        // Marks can keep so many files out that no shared call is left, so ask
        // for the call that all of them would share.
        let without_marks: Vec<&TestUnit> = serial[serial_before..]
            .iter()
            .filter(|job| !job.untraced)
            .map(|job| job.unit)
            .chain(units.iter().copied())
            .collect();
        let can_share = project.stack == Stack::Js
            && entry
                .runner
                .shared_commands(root, project, &without_marks)
                .is_ok_and(|calls| !calls.is_empty());
        for SharedCommand { units, mut command } in
            entry.runner.shared_commands(root, project, &units)?
        {
            let (jobs, rest) = parallel
                .into_iter()
                .partition(|job| units.iter().any(|unit| unit.id == job.unit.id));
            parallel = rest;
            let dir = next_dir();
            let files = entry.runner.shared_files(&mut command, &dir);
            shared.push(SharedCall {
                project: index,
                jobs,
                command,
                dir,
                files,
            });
        }
        // An offered unit that no shared call took keeps its mark.
        let (offered, rest): (Vec<_>, Vec<_>) = parallel.into_iter().partition(|job| job.offered);
        serial.extend(offered);
        alone.extend(rest);
        if can_share {
            kept_out.push(kept_out_by_mark(
                plan,
                &recorder.store,
                &serial[serial_before..],
            ));
        }
    }
    for kept in &kept_out {
        if let Some(line) = kept_out_line(kept) {
            warn_line(ctx, &line);
            recorder.warnings.push(line);
        }
    }
    for result in build_failures {
        recorder.timing.has_build_failure = true;
        echo_line(ctx, &format_step_line(&result));
        recorder.store.record_fail(&result.id);
        recorder.push_result(result);
    }

    let runs = TracedRuns {
        repo,
        ctx,
        plan,
        normalizer,
        listings: PytestListings::new(root, &plan.universe, &plan.projects),
        outputs,
        untraced: untraced_runner,
        watch: Arc::clone(&recorder.watch),
    };
    recorder.same_programs = runs.same_programs(alone.iter().chain(&serial))?;
    if !plan.whole {
        let same = &recorder.same_programs;
        let is_same = |job: &mut TracedJob<'_>| same.contains_key(&job.unit.id);
        let mut skipped: Vec<TracedJob<'_>> = alone.extract_if(.., is_same).collect();
        skipped.extend(serial.extract_if(.., is_same));
        runs.skip(&skipped, recorder);
    }
    let in_calls = shared.iter().flat_map(|call| &call.jobs);
    let expected = estimate_units(
        &recorder.store,
        in_calls.chain(&alone).map(|job| job.unit),
        serial
            .iter()
            .map(|job| job.unit)
            .chain(untraced.iter().flat_map(|(_, units)| units.iter().copied())),
        jobs,
    );
    recorder.tests_start(expected);
    let mut one_by_one: Vec<&TracedJob<'_>> = Vec::new();
    let workers = jobs.clamp(1, (shared.len() + alone.len()).max(1));
    let mut batch: Vec<BatchJob<'_>> = shared.iter().map(BatchJob::Shared).collect();
    if workers > 1 {
        batch.extend(alone.iter().map(BatchJob::Alone));
    } else {
        one_by_one.extend(&alone);
    }
    let unshared = runs.run_batch(&batch, workers, tracers, recorder)?;
    runs.warn_unshared(&unshared, recorder);
    // The call said nothing about these, so a mark still counts.
    let (marked, unshared): (Vec<_>, Vec<_>) = unshared
        .into_iter()
        .map(|(job, _)| job)
        .partition(|job| job.offered);
    let workers = jobs.clamp(1, unshared.len().max(1));
    if workers > 1 {
        let batch: Vec<BatchJob<'_>> = unshared.into_iter().map(BatchJob::Alone).collect();
        runs.run_batch(&batch, workers, tracers, recorder)?;
    } else {
        one_by_one.extend(unshared);
    }
    one_by_one.extend(marked);

    // Serial units run after the batch, one at a time. So do the units that
    // run alone when there is only one worker: nothing runs beside them.
    one_by_one.extend(&serial);
    if !one_by_one.is_empty() {
        let tracer = tracers();
        for job in one_by_one {
            runs.run_alone(tracer.as_ref(), job, false, recorder)?;
        }
    }

    for (index, units) in untraced {
        let (Some(project), Some(entry)) = (plan.projects.get(index), owner(plan, index)) else {
            continue;
        };
        let (results, error) = run_project(repo, ctx, plan, entry, project, &units, recorder);
        for result in results {
            if let Some(unit) = units.iter().find(|unit| unit.id == result.id) {
                let known = if !result.passed {
                    Err(String::new()) // A failure records no inputs.
                } else if unit.stack == Stack::Rust && unit.run.kind == "doc" {
                    let count = recorder.findings.doc_tests.get(&unit.id).copied();
                    doc_observations(repo, plan, &runs.normalizer, project, unit, count)
                } else {
                    Err(format!(
                        "the {} runner cannot run one unit alone under the tracer yet",
                        project.stack
                    ))
                };
                let (observations, manifest, untraceable) = match known {
                    Ok((observations, manifest)) => (observations, Some(manifest), None),
                    Err(reason) => (BTreeMap::new(), None, Some(reason)),
                };
                let input = TracedPassInput {
                    unit,
                    toolchain: &project.toolchain,
                    universe: &plan.universe,
                    observations,
                    env: plan.env.digest.clone(),
                    untraceable,
                    executable: manifest.as_deref(),
                };
                record_traced_result(
                    &mut recorder.store,
                    plan,
                    input,
                    result.passed,
                    &recorder.sha,
                    &recorder.at,
                );
            }
            recorder.push_result(result);
        }
        if let Some(error) = error {
            return Err(error);
        }
        recorder.store.add()?;
    }
    Ok(())
}

/// What a Rust doc unit that passed with `doc_tests` doc tests depends on
/// ([`doc_inputs`]), as if a trace had observed it: every input file as read,
/// every full folder as listed and every other doc-holding folder as searched
/// with [`DOC_SEARCH_PATTERNS`], with their digests. Also returns the
/// `Cargo.toml` of its package, which stands for the test executable a doc unit
/// does not have. The `clean_ignore` files (`TODO.md` and `DOSSIER/`, which
/// change with every task) are no inputs, unless the docs include them. An
/// error says why the unit always runs.
fn doc_observations(
    repo: &Repo,
    plan: &Plan,
    normalizer: &Normalizer,
    project: &Project,
    unit: &TestUnit,
    doc_tests: Option<usize>,
) -> Result<(BTreeMap<Observation, String>, String), String> {
    let mut inputs = doc_inputs(
        repo.root(),
        project,
        unit,
        &plan.universe,
        &plan.rust_args,
        doc_tests,
    )?;
    // Any other document may be included by a module that a macro declares.
    let ignore: Vec<String> = plan
        .ignore
        .iter()
        .filter(|pattern| !select::files::DEFAULT_IGNORE.contains(&pattern.as_str()))
        .cloned()
        .collect();
    // `PassRecord::leave_out` drops the files that `[test_select] ignore`
    // matches, and remembers why.
    let planning: Vec<String> = ignore
        .iter()
        .filter(|pattern| !plan.user_ignore.contains(pattern))
        .cloned()
        .collect();
    let config = TraceLog {
        opened: raw_paths(&inputs.config.files),
        absent: raw_paths(&inputs.config.absent),
        ..TraceLog::default()
    };
    let included = |path: &String| matches!(&unit.deps, Deps::Files(deps) if deps.contains(path));
    inputs
        .files
        .retain(|path| included(path) || !is_ignored(path, &planning));
    let keep_folder =
        |folder: &String| folder.is_empty() || !is_ignored(&format!("{folder}/file"), &ignore);
    inputs.folders.retain(keep_folder);
    inputs.searched.retain(keep_folder);
    let searched = inputs.searched.into_iter().flat_map(|folder| {
        DOC_SEARCH_PATTERNS
            .into_iter()
            .map(move |pattern| Observation::Searched {
                folder: folder.clone(),
                pattern: pattern.to_string(),
            })
    });
    let observations: BTreeSet<Observation> = inputs
        .files
        .into_iter()
        .map(Observation::Read)
        .chain(inputs.folders.into_iter().map(Observation::Listed))
        .chain(searched)
        .chain(normalizer.normalize(&config).observations)
        .collect();
    let digests = observation_digests(repo, plan, &observations)
        .map_err(|error| format!("its inputs could not be digested: {error}"))?;
    Ok((digests, inputs.manifest))
}

/// True when `job` runs without the tracer (T-348): its last pass failed only
/// under the tracer of this version of phase, and its own file ([`own_file`])
/// is still the same. Never with `--all` and `--audit`.
fn skips_tracer(plan: &Plan, normalizer: &Normalizer, job: &TracedJob<'_>) -> bool {
    if plan.whole {
        return false;
    }
    let Some(traced) = plan
        .store
        .get(&job.unit.id)
        .and_then(|record| record.trace.as_ref())
    else {
        return false;
    };
    if traced.untraceable.as_deref() != Some(TRACER_ONLY_FAILURE_REASON)
        || traced.phase_version.as_deref() != Some(VERSION)
    {
        return false;
    }
    own_file(normalizer, job).is_some_and(|own| {
        traced.observations.get(&own).is_some_and(|recorded| {
            let context = DigestContext::new(&plan.root, &plan.universe);
            trace::digest_matches(recorded, own.path(), &context)
        })
    })
}

/// The file that is the unit of `job` itself, as a read. For Rust that is the
/// file `tests/<target>.rs`, or the test executable when there is none: the
/// executable changes with every source file. `None` when the normalizer drops it.
fn own_file(normalizer: &Normalizer, job: &TracedJob<'_>) -> Option<Observation> {
    match &job.inputs.executable {
        Some(executable) => {
            let test_file = Path::new("tests").join(format!("{}.rs", job.unit.run.target));
            let source = job
                .inputs
                .files
                .iter()
                .find(|file| file.ends_with(&test_file));
            normalized_read(normalizer, source.unwrap_or(executable))
        }
        None => select::engine::unit_test_file(job.unit),
    }
    .map(Observation::Read)
}

/// Shared scheduling state for [`run_pool`].
struct PoolQueue {
    /// Indices of jobs not yet started, in submission order.
    pending: VecDeque<usize>,
    /// Projects whose running jobs keep others of the same project away
    /// ([`BatchJob::project_use`]): how many run, and whether that is one that
    /// must be the only one.
    busy_projects: BTreeMap<usize, (usize, bool)>,
    /// Set when the receiver asks the pool to stop starting new jobs.
    stop: bool,
}

impl PoolQueue {
    fn new(len: usize) -> Self {
        Self {
            pending: (0..len).collect(),
            busy_projects: BTreeMap::new(),
            stop: false,
        }
    }

    /// Takes the next job index that can run beside the jobs that are running.
    fn take_runnable(&mut self, jobs: &[BatchJob<'_>]) -> Option<usize> {
        let may_start = |job: &BatchJob<'_>| {
            job.project_use().is_none_or(|(project, only_one)| {
                self.busy_projects
                    .get(&project)
                    .is_none_or(|(_, one_runs)| !only_one && !one_runs)
            })
        };
        let pos = self
            .pending
            .iter()
            .position(|&index| jobs.get(index).is_some_and(may_start))?;
        let index = self.pending.remove(pos)?;
        if let Some((project, only_one)) = jobs.get(index).and_then(BatchJob::project_use) {
            let (count, one_runs) = self.busy_projects.entry(project).or_default();
            *count += 1;
            *one_runs = only_one;
        }
        Some(index)
    }

    fn finish(&mut self, job: &BatchJob<'_>) {
        if let Some((project, _)) = job.project_use()
            && let Some((count, _)) = self.busy_projects.get_mut(&project)
        {
            *count -= 1;
            if *count == 0 {
                self.busy_projects.remove(&project);
            }
        }
    }
}

/// Runs `jobs` on `workers` threads, each with its own tracer from `tracers`,
/// and hands every outcome to `done` on this thread as soon as it is there.
/// Jobs that would disturb each other in one project do not run at the same time
/// ([`BatchJob::project_use`]); all others do.
/// When `done` returns `false` no further job starts; the running ones
/// finish and are handed over too.
fn run_pool(
    jobs: &[BatchJob<'_>],
    workers: usize,
    tracers: &TracerFactory,
    untraced: &UntracedRunner,
    watch: &UnitWatch,
    mut done: impl FnMut(usize, BatchOutcome) -> bool,
) {
    if jobs.is_empty() {
        return;
    }
    let queue = Mutex::new(PoolQueue::new(jobs.len()));
    let wake = Condvar::new();
    thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel::<(usize, BatchOutcome)>();
        for _ in 0..workers.max(1) {
            let sender = sender.clone();
            let queue = &queue;
            let wake = &wake;
            scope.spawn(move || {
                let tracer = tracers();
                loop {
                    let index = {
                        let mut state = queue.lock().unwrap_or_else(PoisonError::into_inner);
                        loop {
                            if state.stop {
                                return;
                            }
                            if let Some(index) = state.take_runnable(jobs) {
                                break index;
                            }
                            if state.pending.is_empty() {
                                return;
                            }
                            state = wake.wait(state).unwrap_or_else(PoisonError::into_inner);
                        }
                    };
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    let outcome = run_batch_job(tracer.as_ref(), untraced, watch, job);
                    {
                        let mut state = queue.lock().unwrap_or_else(PoisonError::into_inner);
                        state.finish(job);
                        wake.notify_all();
                    }
                    if sender.send((index, outcome)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        for (index, outcome) in receiver {
            if !done(index, outcome) {
                let mut state = queue.lock().unwrap_or_else(PoisonError::into_inner);
                state.stop = true;
                wake.notify_all();
            }
        }
    });
}

/// Runs one job of the batch, silently: the output of commands that run at the
/// same time would mix. A job that runs without the tracer has an empty trace.
fn run_batch_job(
    tracer: &dyn Tracer,
    untraced: &UntracedRunner,
    watch: &UnitWatch,
    job: &BatchJob<'_>,
) -> BatchOutcome {
    if let BatchJob::Alone(job) = job
        && job.untraced
    {
        let outcome = run_job_untraced(untraced, watch, job, Echo::Silent)?;
        return Ok((outcome, SplitTrace::default()));
    }
    let log_dir = fresh_log_dir(job.dir())?;
    let command = job.command();
    let options = run_options(command, Echo::Silent);
    let _running = watch.running(&job.units());
    if let BatchJob::Shared(call) = job
        && call.is_split_by_worker()
    {
        for (path, text) in &call.files {
            write_atomic_str(path, text)?;
        }
        return tracer.run_split_by_worker(&command.command, &options, &log_dir);
    }
    tracer.run_split(&command.command, &options, &log_dir)
}

/// Runs one unit under `tracer` in a fresh folder of its own.
fn run_job(tracer: &dyn Tracer, watch: &UnitWatch, job: &TracedJob<'_>, echo: Echo) -> JobOutcome {
    let log_dir = fresh_log_dir(&job.dir)?;
    let options = run_options(&job.command, echo);
    let _running = watch.running(&[job.unit]);
    tracer.run_split(&job.command.command, &options, &log_dir)
}

/// Runs one unit without the tracer in a fresh folder of its own.
fn run_job_untraced(
    untraced: &UntracedRunner,
    watch: &UnitWatch,
    job: &TracedJob<'_>,
    echo: Echo,
) -> Result<RunOutcome, PhaseError> {
    fresh_dir(&job.dir)?;
    let _running = watch.running(&[job.unit]);
    untraced(&job.command.command, &run_options(&job.command, echo))
}

/// The options of a run of `command`: its folder, with session variables
/// removed so the test cannot see variables left out of the environment digest
/// (DEC-044), and its own variables added on top.
fn run_options(command: &UnitCommand, echo: Echo) -> RunOptions {
    let options = trace::strip_session_env_options(RunOptions::new().cwd(&command.cwd).echo(echo));
    command
        .env
        .iter()
        .fold(options, |options, (key, value)| options.env(key, value))
}

/// Makes `dir` a new, empty folder.
fn fresh_dir(dir: &Path) -> Result<(), PhaseError> {
    match fs::remove_dir_all(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    fs::create_dir_all(dir)?;
    Ok(())
}

/// Makes `dir` a new folder and returns the empty folder in it that the
/// tracer writes its raw logs to.
fn fresh_log_dir(dir: &Path) -> Result<PathBuf, PhaseError> {
    fresh_dir(dir)?;
    let log_dir = dir.join(LOG_DIR);
    fs::create_dir_all(&log_dir)?;
    Ok(log_dir)
}

/// What the traced runs of one `phase test-changed` have in common.
struct TracedRuns<'a> {
    repo: &'a Repo,
    ctx: &'a Ctx,
    plan: &'a Plan,
    normalizer: Normalizer,
    listings: PytestListings<'a>,
    /// What cargo made in this run (T-376).
    outputs: CargoOutputs<'a>,
    /// Runs a unit without the tracer: one that just failed under it, or one
    /// that is known to ([`TracedJob::untraced`]).
    untraced: &'a UntracedRunner,
    watch: Arc<UnitWatch>,
}

impl TracedRuns<'_> {
    /// The units of `jobs` that would run the same as at their last pass, each with
    /// the commit of that pass (T-403, DEC-090): the built program, how it starts and
    /// everything the unit observed while it ran are unchanged. Only a unit that was
    /// selected because an input changed can be one. A changed file that matches
    /// `[test_select] global` runs every unit, so it runs these too.
    fn same_programs<'j>(
        &self,
        jobs: impl Iterator<Item = &'j TracedJob<'j>>,
    ) -> Result<BTreeMap<String, String>, PhaseError> {
        let plan = self.plan;
        let jobs: Vec<&TracedJob<'_>> = jobs.collect();
        let programs = jobs.iter().filter_map(|job| job.inputs.executable.as_ref());
        self.outputs.read_ahead(programs);
        // The passes without what only the build read, for the usual selection.
        let mut passes = PassStore::empty(plan.store.path());
        let mut projects: BTreeMap<usize, Project> = BTreeMap::new();
        for job in jobs {
            let id = &job.unit.id;
            let (Some(choice), Some(project), Some(record), Some(program)) = (
                plan.selection.get(id),
                plan.projects.get(job.project),
                plan.store.get(id),
                plan.store.program(id),
            ) else {
                continue;
            };
            let is_global = |path: &String| is_ignored(path, &plan.user_global);
            if !matches!(choice.reason, Reason::Changed { .. })
                || job.inputs.untraceable.is_some()
                || changed_paths(&record.inputs, &choice.inputs)
                    .iter()
                    .any(is_global)
            {
                continue;
            }
            let left = self.outputs.still_same(program, &job.inputs, &job.command);
            let (Some(observations), Some(traced)) = (left, &record.trace) else {
                continue;
            };
            let record = PassRecord {
                digest: choice.digest.clone(),
                inputs: choice.inputs.clone(),
                trace: Some(TracedPass {
                    observations,
                    ..traced.clone()
                }),
                ..record.clone()
            };
            passes.record_pass(id, record);
            let of_project = projects.entry(job.project).or_insert_with(|| Project {
                units: Vec::new(),
                ..project.clone()
            });
            of_project.units.push(job.unit.clone());
        }
        if projects.is_empty() {
            return Ok(BTreeMap::new());
        }
        let projects: Vec<Project> = projects.into_values().collect();
        let selection = select_traced_since(
            &projects,
            // A build script may have changed a file since the first selection.
            &FileUniverse::from_git(&plan.root)?,
            &plan.ignore,
            &[],
            &passes,
            false,
            TraceContext::with_env(&plan.root, &plan.env).with_path_folders(&plan.path_folders),
            &plan.user_ignore,
            &plan.user_global,
            None,
        )?;
        let skipped = selection.skipped.into_iter();
        Ok(skipped
            .filter_map(|choice| match choice.reason {
                Reason::Unchanged { sha } => Some((choice.id, sha)),
                _ => None,
            })
            .collect())
    }

    /// Skips the units of `jobs`, which are [`TracedRuns::same_programs`]. Each gets
    /// the record that a run would give it, with what its program was built from now,
    /// so the next selection needs no build to skip it. The record still says when the
    /// unit really passed.
    fn skip(&self, jobs: &[TracedJob<'_>], recorder: &mut Recorder) {
        if jobs.is_empty() {
            return;
        }
        let line = format!(
            "Skipped {} of them after the build: the test program and everything it observed are the same as at its last pass.",
            jobs.len()
        );
        echo_line(self.ctx, &line);
        let store = &self.plan.store;
        let passes: Vec<(&TracedJob<'_>, trace::Observed)> = jobs
            .iter()
            .map(|job| {
                let mut observed = observe(&self.normalizer, &TraceLog::default(), job);
                let program = store.program(&job.unit.id).into_iter();
                let ran = program.flat_map(|program| program.observations.keys().cloned());
                observed.observations.extend(ran);
                (job, observed)
            })
            .collect();
        let marks: Vec<Option<SerialCause>> = jobs
            .iter()
            .map(|job| recorder.store.serial_cause(&job.unit.id).cloned())
            .collect();
        self.record_passes(&passes, &BTreeMap::new(), recorder);
        for (job, mark) in jobs.iter().zip(marks) {
            let id = &job.unit.id;
            echo_line(self.ctx, &step_line(id, "skipped", 0.0));
            // It ran no test, so it says nothing about the tests of its library.
            recorder.findings.rest.retain(|(unit, _)| unit != id);
            let (Some(before), Some(program), Some(now)) =
                (store.get(id), store.program(id), recorder.store.get(id))
            else {
                continue;
            };
            let mut record = PassRecord {
                at: before.at.clone(),
                sha: before.sha.clone(),
                ..now.clone()
            };
            if let (Some(now), Some(before)) = (&mut record.trace, &before.trace) {
                // What these entries left out of the last run is not known here.
                now.ignored.extend(before.ignored.iter().cloned());
            }
            recorder.store.record_pass(id, record);
            recorder.store.record_program(id, program.clone());
            if let Some(cause) = mark {
                recorder.store.mark_serial_because(id, cause);
            }
        }
    }

    /// Adds to the pass of `job` that was just recorded which program ran and what it
    /// observed ([`CargoOutputs::program_pass`]). Only for a Rust unit; a pass that
    /// cannot be trusted gets none.
    fn record_program(&self, job: &TracedJob<'_>, trace: &SplitTrace, recorder: &mut Recorder) {
        if job.inputs.executable.is_none() {
            return;
        }
        let ran = self.normalizer.normalize(&trace.whole()).observations;
        let record = recorder.store.get(&job.unit.id);
        let program = record
            .and_then(|record| record.trace.as_ref())
            .filter(|traced| traced.untraceable.is_none())
            .and_then(|traced| {
                self.outputs.program_pass(
                    &job.inputs,
                    &job.command,
                    &ran,
                    &traced.observations,
                    &self.plan.user_ignore,
                )
            });
        if let Some(program) = program {
            recorder.store.record_program(&job.unit.id, program);
        }
    }

    /// Runs `batch` on `workers` threads and records every pass. Two units
    /// whose traces clash are both marked serial. A unit that did not pass
    /// then goes through the retry ladder:
    ///
    /// - (a) it runs alone, traced: when it passes, the pass is recorded, and
    ///   the unit is marked serial when it had failed itself, since it clashed;
    /// - (b) else it runs alone, untraced: a pass is recorded as untraceable
    ///   with a warning and counted as passed;
    /// - (c) else it is a real failure.
    ///
    /// A unit that ran without the tracer skips (a): when it fails beside other
    /// units it runs alone once more, untraced, and is marked serial when it
    /// passes, since it clashed.
    ///
    /// A unit whose command cannot be started fails at once, and the units of a
    /// shared call that cannot be started run alone. Any other error ends the
    /// run.
    ///
    /// Returns the units that a shared call says nothing about, in the order of
    /// the batch: they are still to run.
    fn run_batch<'j>(
        &self,
        batch: &[BatchJob<'j>],
        workers: usize,
        tracers: &TracerFactory,
        recorder: &mut Recorder,
    ) -> Result<Vec<Unshared<'j>>, PhaseError> {
        let mut failure: Option<PhaseError> = None;
        let mut traces: Vec<(&str, trace::Observed)> = Vec::new();
        let mut todo: Vec<(usize, Again<'j>)> = Vec::new();
        run_pool(
            batch,
            workers,
            tracers,
            self.untraced,
            &self.watch,
            |index, outcome| {
                let Some(&job) = batch.get(index) else {
                    return true;
                };
                let again = match outcome {
                    Ok((outcome, trace)) => Ok(match job {
                        BatchJob::Alone(job) => self
                            .finish_unit(job, &outcome, &trace, &mut traces, recorder)
                            .into(),
                        BatchJob::Shared(call) if call.is_split_by_worker() => {
                            self.finish_split_call(call, &outcome, trace, &mut traces, recorder)
                        }
                        BatchJob::Shared(call) => self
                            .finish_call(call, &outcome, &trace, &mut traces, recorder)
                            .into(),
                    }),
                    Err(error) => match runner::start_failure(&error) {
                        Some(failure) => {
                            Ok(self.finish_not_started(job, &failure, recorder).into())
                        }
                        None => Err(error),
                    },
                };
                let done = again.and_then(|again: Again<'j>| {
                    let failed = again.retries.iter().filter(|retry| retry.failed_itself);
                    recorder
                        .failed_once
                        .extend(failed.map(|retry| retry.job.unit.id.clone()));
                    todo.push((index, again));
                    recorder.save_now_and_then()
                });
                let _ = fs::remove_dir_all(job.dir());
                match done {
                    Ok(()) => true,
                    Err(error) => {
                        failure.get_or_insert(error);
                        false
                    }
                }
            },
        );
        if let Some(error) = failure {
            return Err(error);
        }

        // Clash detection: mark any pair where one wrote a path the other
        // opened, listed, looked up or wrote.
        let clashes = detect_clashes(&traces, &recorder.pytest_folders, |path| {
            self.plan.is_harmless(path)
        });
        for warning in clash_warnings(&clashes) {
            warn_line(self.ctx, &warning);
            recorder.warnings.push(warning);
        }
        let own_calls: BTreeSet<&str> = batch
            .iter()
            .filter_map(|job| match job {
                BatchJob::Alone(job) => Some(job.unit.id.as_str()),
                BatchJob::Shared(_) => None,
            })
            .collect();
        for (id, paths) in clashes {
            for clash in &paths {
                let units = recorder.clashes.entry(clash.path.clone()).or_default();
                units.insert(id.clone());
            }
            let mut paths = paths.into_iter();
            let Some(OtherClash { path, kind }) = paths.next() else {
                continue;
            };
            recorder.store.mark_serial_because(
                &id,
                SerialCause::Clash {
                    path,
                    kind,
                    rule: CLASH_RULE,
                    own_call: own_calls.contains(id.as_str()),
                    more: paths.collect(),
                },
            );
        }

        todo.sort_unstable_by_key(|(index, _)| *index);
        let (mut retries, mut unshared) = (Vec::new(), Vec::new());
        for (_, again) in todo {
            retries.extend(again.retries);
            unshared.extend(again.unshared);
        }
        if !retries.is_empty() {
            let tracer = tracers();
            for Retry { job, failed_itself } in retries {
                self.run_alone(tracer.as_ref(), job, failed_itself, recorder)?;
            }
        }
        Ok(unshared)
    }

    /// Says how many Vitest files run in a call of their own although their
    /// project has shared ones: one line for each reason.
    fn warn_unshared(&self, unshared: &[Unshared<'_>], recorder: &mut Recorder) {
        let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for (job, reason) in unshared {
            *counts.entry((&job.unit.project_dir, reason)).or_default() += 1;
        }
        for ((dir, reason), count) in counts {
            let project = if dir.is_empty() {
                String::new()
            } else {
                format!(" of {dir}")
            };
            let files = match count {
                1 => format!("1 Vitest file{project} runs in a call of its own"),
                count => format!("{count} Vitest files{project} run in calls of their own"),
            };
            let warning = format!("warning: {files}: {reason}");
            warn_line(self.ctx, &warning);
            recorder.warnings.push(warning);
        }
    }

    /// Handles a job of the batch whose command could not be started: a unit
    /// alone failed, the units of a shared call are returned to run alone.
    fn finish_not_started<'j>(
        &self,
        job: BatchJob<'j>,
        failure: &StartFailure,
        recorder: &mut Recorder,
    ) -> Vec<Retry<'j>> {
        match job {
            BatchJob::Alone(job) => {
                self.record_not_started(job, failure, recorder);
                Vec::new()
            }
            BatchJob::Shared(call) => {
                let command = Some(call.command.command.as_str());
                call_not_started(self.ctx, call.jobs.len(), failure, command, recorder);
                let retry = |job| Retry {
                    job,
                    failed_itself: false,
                };
                call.jobs.iter().map(retry).collect()
            }
        }
    }

    /// Records the failure of a unit whose command could not be started.
    fn record_not_started(
        &self,
        job: &TracedJob<'_>,
        failure: &StartFailure,
        recorder: &mut Recorder,
    ) {
        // The tracer wraps the command, so the error may name another one.
        let command = Some(job.command.command.as_str());
        let result = unit_not_started(self.ctx, job.unit, failure, command, recorder);
        recorder.store.record_fail(&job.unit.id);
        recorder.push_result(result);
    }

    /// Records the pass of a unit that ran alone in the batch, and returns it
    /// for another run when it failed. Its trace joins `traces`: of a Flutter
    /// file only what its own process observed, since every `flutter test` call
    /// writes the same build cache.
    fn finish_unit<'j>(
        &self,
        job: &'j TracedJob<'j>,
        outcome: &RunOutcome,
        trace: &SplitTrace,
        traces: &mut Vec<(&'j str, trace::Observed)>,
        recorder: &mut Recorder,
    ) -> Vec<Retry<'j>> {
        let (Some(project), Some(entry)) = (
            self.plan.projects.get(job.project),
            owner(self.plan, job.project),
        ) else {
            return Vec::new();
        };
        let echo = self.ctx.echo();
        if job.untraced {
            let result = entry
                .runner
                .unit_result(job.unit, &job.command, outcome, echo);
            if !result.passed {
                return vec![Retry {
                    job,
                    failed_itself: true,
                }];
            }
            echo_output(echo, outcome);
            echo_line(self.ctx, &format_step_line(&result));
            self.record_tracer_only(job, project, recorder);
            recorder.push_result(result);
            return Vec::new();
        }
        let files = trace_files(
            &self.normalizer,
            &project.units,
            std::slice::from_ref(job),
            &[job],
            trace,
        );
        self.note_pytest_folders(job, recorder);
        if files.own.is_empty() {
            let id = job.unit.id.as_str();
            traces.extend(files.passes.iter().map(|(_, all)| {
                // What a Rust unit was built from does not say that it used the
                // path while it ran.
                let ran = if job.inputs.is_empty() {
                    all.clone()
                } else {
                    self.normalizer.normalize(&trace.whole())
                };
                (id, ran)
            }));
        } else {
            traces.extend(files.own);
        }
        let result = entry
            .runner
            .unit_result(job.unit, &job.command, outcome, echo);
        if !result.passed {
            return vec![Retry {
                job,
                failed_itself: true,
            }];
        }
        echo_output(echo, outcome);
        echo_line(self.ctx, &format_step_line(&result));
        self.record_passes(&files.passes, &files.shared_only_pubspec, recorder);
        self.record_program(job, trace, recorder);
        recorder.push_result(result);
        Vec::new()
    }

    /// Records the pass of every unit of a shared call that passed, and
    /// returns the others for another run. What each unit's own processes
    /// observed joins `traces`; what all units share would make them clash.
    ///
    /// When the call failed as a whole, every unit runs again. Nothing then
    /// shows which one is to blame, so a pass alone marks none serial.
    fn finish_call<'j>(
        &self,
        call: &'j SharedCall<'j>,
        outcome: &RunOutcome,
        trace: &SplitTrace,
        traces: &mut Vec<(&'j str, trace::Observed)>,
        recorder: &mut Recorder,
    ) -> Vec<Retry<'j>> {
        let (Some(project), Some(entry)) = (
            self.plan.projects.get(call.project),
            owner(self.plan, call.project),
        ) else {
            return Vec::new();
        };
        let retry = |failed_itself| move |job| Retry { job, failed_itself };
        let units: Vec<&TestUnit> = call.jobs.iter().map(|job| job.unit).collect();
        let Some(results) =
            entry
                .runner
                .shared_results(&units, &call.command, outcome, self.ctx.echo())
        else {
            return call.jobs.iter().map(retry(false)).collect();
        };
        let passed_result = |job: &TracedJob<'_>| {
            results
                .iter()
                .find(|result| result.id == job.unit.id && result.passed)
        };
        let (passed, failed): (Vec<&TracedJob<'_>>, Vec<&TracedJob<'_>>) = call
            .jobs
            .iter()
            .partition(|job| passed_result(job).is_some());

        let files = trace_files(&self.normalizer, &project.units, &call.jobs, &passed, trace);
        if let Some(reason) = files.not_split
            && !passed.is_empty()
        {
            let divided = if files.divided {
                ", with the Dart sources still divided by imports"
            } else {
                ""
            };
            let warning = format!(
                "warning: the trace of {} test files that ran in one call could not be split ({reason}): each file gets everything the call observed{divided}",
                call.jobs.len()
            );
            warn_line(self.ctx, &warning);
            recorder.warnings.push(warning);
        }
        traces.extend(files.own);
        self.record_passes(&files.passes, &files.shared_only_pubspec, recorder);
        for result in passed.iter().filter_map(|job| passed_result(job)) {
            echo_line(self.ctx, &format_step_line(result));
            recorder.push_result(result.clone());
        }
        failed.into_iter().map(retry(true)).collect()
    }

    /// Records the pass of every unit of a shared call that its runner splits
    /// ([`StackRunner::split_shared`]), and returns the others: a unit that
    /// failed for another run, and one the call says nothing about for a call of
    /// its own. What each unit's own processes observed joins `traces`.
    ///
    /// A unit that passed observed what its own processes did, the files its
    /// runner loaded for it, and what the shared processes observed. Only the
    /// files of the repository that the runner loaded for other units alone are
    /// left out.
    ///
    /// A unit that was offered to the call ([`Plan::is_offered`]) and passed loses
    /// its mark, unless its own processes used a path of the mark.
    fn finish_split_call<'j>(
        &self,
        call: &'j SharedCall<'j>,
        outcome: &RunOutcome,
        trace: SplitTrace,
        traces: &mut Vec<(&'j str, trace::Observed)>,
        recorder: &mut Recorder,
    ) -> Again<'j> {
        let mut again = Again::default();
        let Some(entry) = owner(self.plan, call.project) else {
            return again;
        };
        let units: Vec<&TestUnit> = call.jobs.iter().map(|job| job.unit).collect();
        let echo = self.ctx.echo();
        let mut split = entry
            .runner
            .split_shared(&units, &call.command, outcome, trace, echo);

        let normalizer = &self.normalizer;
        let shared = normalizer.normalize(&split.shared);
        // The units of a call mostly use the same files.
        let mut known: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut place = |file: String| -> Option<String> {
            known
                .entry(file)
                .or_insert_with_key(|file| normalized_read(normalizer, Path::new(file)))
                .clone()
        };
        let divided: BTreeSet<String> = std::mem::take(&mut split.divided)
            .into_iter()
            .filter_map(&mut place)
            .filter(|path| !path.starts_with(trace::ABS_PREFIX))
            .map(|path| clash_key(&path))
            .collect();

        let mut passes: Vec<(&TracedJob<'_>, trace::Observed)> = Vec::new();
        let mut results: Vec<UnitResult> = Vec::new();
        // The offered units that passed, each with the mark that stays.
        let mut offered: Vec<(&str, Option<SerialCause>)> = Vec::new();
        for job in &call.jobs {
            let id = job.unit.id.as_str();
            if let Some(PassedUnit { result, own, used }) = split.passed.remove(id) {
                let own = observe(normalizer, &own, job);
                let mut of_unit = own.clone();
                let used = used.into_iter().filter_map(&mut place);
                of_unit.observations.extend(used.map(Observation::Read));
                let kept: BTreeSet<String> = of_unit
                    .observations
                    .iter()
                    .map(|observation| clash_key(observation.path()))
                    .collect();
                let mut observed = shared.joined(&of_unit);
                observed.observations.retain(|observation| {
                    let path = clash_key(observation.path());
                    !divided.contains(&path) || kept.contains(&path)
                });
                keep_own_inputs(normalizer, &mut observed, job);
                passes.push((job, observed));
                if job.offered {
                    let mark = recorder.store.serial_cause(id);
                    let mark = mark.filter(|cause| still_uses(&own, cause));
                    offered.push((id, mark.cloned().map(found_in_shared_call)));
                }
                traces.push((id, own));
                results.push(result);
            } else if let Some(own) = split.failed.remove(id) {
                traces.push((id, observe(normalizer, &own, job)));
                again.retries.push(Retry {
                    job,
                    failed_itself: true,
                });
            } else {
                let reason = split.alone.remove(id);
                let reason = reason.unwrap_or_else(|| "the shared call left it out".to_string());
                again.unshared.push((job, reason));
            }
        }
        self.record_passes(&passes, &BTreeMap::new(), recorder);
        for (id, mark) in offered {
            match mark {
                Some(cause) => recorder.store.mark_serial_because(id, cause),
                None => recorder.store.clear_serial(id),
            }
        }
        for result in results {
            echo_line(self.ctx, &format_step_line(&result));
            recorder.push_result(result);
        }
        again
    }

    /// Runs one unit alone under `tracer`; if it passes, records the traced
    /// pass (and marks it serial when `mark_serial_on_pass` is true, meaning it
    /// failed in a parallel batch and passed alone). If it fails alone under
    /// the tracer, retries it alone without the tracer: a pass is recorded as
    /// untraceable (`fails only under the tracer`) with a warning and counted
    /// as passed; a failure is a real failure. A unit that is known to fail
    /// only under the tracer goes straight to the run without it. A unit whose
    /// command cannot be started, with or without the tracer, fails.
    fn run_alone(
        &self,
        tracer: &dyn Tracer,
        job: &TracedJob<'_>,
        mark_serial_on_pass: bool,
        recorder: &mut Recorder,
    ) -> Result<(), PhaseError> {
        let (Some(project), Some(entry)) = (
            self.plan.projects.get(job.project),
            owner(self.plan, job.project),
        ) else {
            return Ok(());
        };
        // The path that clashed in the batch, when there is one, says more.
        let cause = mark_serial_on_pass.then(|| {
            let known = recorder.store.serial_cause(&job.unit.id).cloned();
            let known = known.unwrap_or(SerialCause::FailedBesideOthers);
            // An offered unit that failed did so in the shared call.
            if job.offered {
                found_in_shared_call(known)
            } else {
                known
            }
        });
        if job.untraced {
            let passed = self.run_without_tracer(job, recorder)?;
            if passed && let Some(cause) = cause {
                recorder.store.mark_serial_because(&job.unit.id, cause);
            }
            let _ = fs::remove_dir_all(&job.dir);
            return recorder.save_now_and_then();
        }
        let echo = self.ctx.echo();
        let (outcome, trace) = match run_job(tracer, &self.watch, job, echo) {
            Ok(done) => done,
            Err(error) => {
                let Some(failure) = runner::start_failure(&error) else {
                    return Err(error);
                };
                self.record_not_started(job, &failure, recorder);
                let _ = fs::remove_dir_all(&job.dir);
                return recorder.save_now_and_then();
            }
        };
        let result = entry
            .runner
            .unit_result(job.unit, &job.command, &outcome, echo);
        if result.passed {
            let files = trace_files(
                &self.normalizer,
                &project.units,
                std::slice::from_ref(job),
                &[job],
                &trace,
            );
            echo_line(self.ctx, &format_step_line(&result));
            self.note_pytest_folders(job, recorder);
            self.record_passes(&files.passes, &files.shared_only_pubspec, recorder);
            self.record_program(job, &trace, recorder);
            if let Some(cause) = cause {
                recorder.store.mark_serial_because(&job.unit.id, cause);
            }
            recorder.push_result(result);
        } else {
            self.run_without_tracer(job, recorder)?;
        }
        let _ = fs::remove_dir_all(&job.dir);
        recorder.save_now_and_then()
    }

    /// Step (b) and (c) of the retry ladder: runs `job` alone without the
    /// tracer. If it passes, records `untraceable: fails only under the tracer`
    /// and counts the run as passed, with a warning when this run tried it under
    /// the tracer; if it fails, records a real failure. Returns whether it
    /// passed.
    fn run_without_tracer(
        &self,
        job: &TracedJob<'_>,
        recorder: &mut Recorder,
    ) -> Result<bool, PhaseError> {
        let plan = self.plan;
        let (Some(project), Some(entry)) =
            (plan.projects.get(job.project), owner(plan, job.project))
        else {
            return Ok(false);
        };
        let echo = self.ctx.echo();
        let outcome = match run_job_untraced(self.untraced, &self.watch, job, echo) {
            Ok(outcome) => outcome,
            Err(error) => {
                let Some(failure) = runner::start_failure(&error) else {
                    return Err(error);
                };
                self.record_not_started(job, &failure, recorder);
                return Ok(false);
            }
        };
        let result = entry
            .runner
            .unit_result(job.unit, &job.command, &outcome, echo);
        echo_line(self.ctx, &format_step_line(&result));
        let passed = result.passed;
        if passed {
            if !job.untraced {
                let warning = format!(
                    "warning: {} failed under the tracer but passed untraced (untraceable: {TRACER_ONLY_FAILURE_REASON})",
                    job.unit.id
                );
                warn_line(self.ctx, &warning);
                recorder.warnings.push(warning);
            }
            self.record_tracer_only(job, project, recorder);
        } else {
            recorder.store.record_fail(&job.unit.id);
        }
        recorder.push_result(result);
        Ok(passed)
    }

    /// Records a pass without the tracer of a unit that fails only under it.
    /// The record holds the unit's own file, so [`skips_tracer`] sees when it
    /// changed; without a digest the next run tries the tracer again.
    fn record_tracer_only(&self, job: &TracedJob<'_>, project: &Project, recorder: &mut Recorder) {
        let plan = self.plan;
        let observations = own_file(&self.normalizer, job)
            .and_then(|own| observation_digests(self.repo, plan, [&own]).ok())
            .unwrap_or_default();
        let input = TracedPassInput {
            unit: job.unit,
            toolchain: &project.toolchain,
            universe: &plan.universe,
            observations,
            env: plan.env.digest.clone(),
            untraceable: Some(TRACER_ONLY_FAILURE_REASON.to_string()),
            executable: None,
        };
        record_traced_result(
            &mut recorder.store,
            plan,
            input,
            true,
            &recorder.sha,
            &recorder.at,
        );
    }

    /// Notes the folders that only the pytest process of `job` listed in the run
    /// that just ended (T-375, DEC-085, refined by GitHub #78 / DEC-098).
    ///
    /// With the listings of the pytest plugin ([`python_run::read_listings`]),
    /// words in the code do not matter: a folder counts in full when the plugin
    /// noted it or another process of the unit listed it, and otherwise the
    /// names of other test files are left out ([`WITHOUT_TESTS`]). Falls back
    /// to the word rule ([`PytestListings::could_look_into_folders`]) when the
    /// plugin gave no listings (`None`) or the pytest process read a repository
    /// `.pyd` or `.dll` outside `site-packages` ([`is_repo_compiled_code`]).
    /// Nothing is noted when the logs do not show the pytest process, and for
    /// other stacks.
    fn note_pytest_folders(&self, job: &TracedJob<'_>, recorder: &mut Recorder) {
        let id = &job.unit.id;
        recorder.pytest_folders.remove(id);
        if job.unit.stack != Stack::Python {
            return;
        }
        let Some((pytest, others)) = split_off_pytest(job) else {
            return;
        };
        let pytest = self.normalizer.normalize(&pytest).observations;
        let plugin = self.plugin_listed_folders(job);
        let fallback_to_words = plugin.is_none() || read_paths(&pytest).any(is_repo_compiled_code);
        if fallback_to_words
            && self
                .listings
                .could_look_into_folders(job.unit, read_paths(&pytest))
        {
            return;
        }
        let by_plugin = plugin.unwrap_or_default();
        let others = TraceLog {
            listed: others.listed,
            searched: others.searched,
            ..TraceLog::default()
        };
        let others = self.normalizer.normalize(&others).observations;
        let listed_in = |observations: &BTreeSet<Observation>| -> BTreeSet<String> {
            let listed = observations.iter().filter_map(|it| match it {
                Observation::Listed(folder) => Some(clash_key(folder)),
                _ => None,
            });
            listed.collect()
        };
        let by_others = listed_in(&others);
        let mut listed = listed_in(&pytest);
        listed.retain(|folder| {
            !by_others.contains(folder) && !by_plugin.contains(&folder.to_lowercase())
        });
        let searched = others
            .into_iter()
            .filter(|it| {
                matches!(it, Observation::Searched { folder, .. } if listed.contains(&clash_key(folder)))
            })
            .collect();
        recorder
            .pytest_folders
            .insert(id.clone(), PytestFolders { listed, searched });
    }

    /// Normalized folders that the pytest plugin noted as listed by code other
    /// than pytest ([`python_run::read_listings`]), in lower case so they
    /// compare without regard to case (DEC-085, refined by GitHub #78 /
    /// DEC-098). `None` when the listings file is missing, incomplete, or holds
    /// a path that cannot be normalized.
    fn plugin_listed_folders(&self, job: &TracedJob<'_>) -> Option<BTreeSet<String>> {
        let paths = python_run::read_listings(&pytest_listings_path(job))?;
        let mut log = TraceLog::default();
        for path in paths {
            if path.is_empty() {
                return None;
            }
            let fs_path = Path::new(&path);
            if fs_path.is_absolute() {
                log.listed.insert(
                    crate::git::normalize_path(fs_path)
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            log.listed.insert(path);
        }
        let observed = self.normalizer.normalize(&log);
        if observed.untraceable.is_some() {
            return None;
        }
        let folders = observed
            .observations
            .into_iter()
            .filter_map(|it| match it {
                Observation::Listed(folder) => Some(folder.to_lowercase()),
                _ => None,
            })
            .collect();
        Some(folders)
    }

    /// Digests the folders from the project folder to the test file of `unit`
    /// that only pytest listed without the names of other test files. Without
    /// these digests the ones of the whole listings stay, which is always safe.
    fn leave_out_tests(
        &self,
        unit: &TestUnit,
        folders: &PytestFolders,
        observations: &mut BTreeMap<Observation, String>,
    ) {
        let listed: BTreeMap<Observation, String> = folders_to_test(unit)
            .into_iter()
            .filter(|folder| folders.listed.contains(&clash_key(folder)))
            .map(Observation::Listed)
            .filter_map(|listed| {
                let digest = observations.get(&listed)?.clone();
                Some((listed, digest))
            })
            .collect();
        let Ok(names) = self.listings.names_in(&listed) else {
            return;
        };
        // The record will not have what the owner ignores, so it must not
        // decide here either.
        let read = read_paths(observations.keys())
            .filter(|path| select::engine::ignoring_entry(path, &self.plan.user_ignore).is_none());
        let named = self.listings.named_tests(unit, read);
        for (folder, names) in names {
            observations.insert(Observation::Listed(folder), names.digest(&named));
        }
    }

    /// Replaces the digest of a package's own `pubspec.yaml` with
    /// `without-version:<sha256>` when it came only from the shared part of a
    /// split Flutter call (GitHub #79). Without that digest the whole-file
    /// digest stays, which is always safe.
    fn leave_out_pubspec_version(
        &self,
        pubspec: &Observation,
        observations: &mut BTreeMap<Observation, String>,
        cache: &mut BTreeMap<String, Option<String>>,
    ) {
        if !matches!(pubspec, Observation::Read(_)) || !observations.contains_key(pubspec) {
            return;
        }
        let path = pubspec.path();
        let digest = cache.entry(path.to_string()).or_insert_with(|| {
            let on_disk = match path.strip_prefix(trace::ABS_PREFIX) {
                Some(abs) => PathBuf::from(abs),
                None => self.repo.root().join(path),
            };
            trace::digest_without_version(&on_disk)
        });
        if let Some(digest) = digest {
            observations.insert(pubspec.clone(), digest.clone());
        }
    }

    /// Records passing traced units with their normalized, digested
    /// observations. What several units of a call observed is digested once. What
    /// cargo made is not digested, see [`CargoOutputs::judge`].
    fn record_passes(
        &self,
        passes: &[(&TracedJob<'_>, trace::Observed)],
        shared_only_pubspec: &BTreeMap<&str, Observation>,
        recorder: &mut Recorder,
    ) {
        let plan = self.plan;
        let mut pubspec_digests: BTreeMap<String, Option<String>> = BTreeMap::new();
        // A listing hides that another program searched the same folder with a
        // pattern. Without all its names that search counts on its own.
        let searched = passes
            .iter()
            .filter_map(|(job, _)| recorder.pytest_folders.get(&job.unit.id))
            .flat_map(|folders| &folders.searched);
        let judged: Vec<JudgedOutputs> = passes
            .iter()
            .map(|(job, observed)| {
                let observations = &observed.observations;
                self.outputs.judge(&self.normalizer, job.unit, observations)
            })
            .collect();
        let digests = observation_digests(
            self.repo,
            plan,
            passes
                .iter()
                .zip(&judged)
                .flat_map(|((_, observed), judged)| judged.inputs(&observed.observations))
                .chain(searched),
        );
        for ((job, observed), judged) in passes.iter().zip(&judged) {
            let Some(project) = plan.projects.get(job.project) else {
                continue;
            };
            let executable = job
                .inputs
                .executable
                .as_deref()
                .and_then(|exe| normalized_read(&self.normalizer, exe));
            let missing = missing_for_build(&self.normalizer, job);
            let folders = recorder.pytest_folders.get(&job.unit.id);
            let is_of_unit = |observation: &Observation| {
                judged.is_input(observation, &observed.observations)
                    || folders.is_some_and(|folders| folders.searched.contains(observation))
            };
            let (mut observations, digest_error) = match &digests {
                Ok(digests) => (
                    digests
                        .iter()
                        .filter(|(observation, _)| is_of_unit(observation))
                        .map(|(observation, digest)| {
                            // Also when a test created it since the build.
                            let is_missing = missing.contains(observation)
                                || judged.missing.contains(observation);
                            let digest = if is_missing {
                                trace::ABSENT.to_string()
                            } else {
                                digest.clone()
                            };
                            (observation.clone(), digest)
                        })
                        .collect(),
                    None,
                ),
                Err(error) => (
                    BTreeMap::new(),
                    Some(format!("its observations could not be digested: {error}")),
                ),
            };
            if digest_error.is_none() {
                self.outputs.settle(judged, &mut observations);
            }
            if let Some(folders) = folders {
                self.leave_out_tests(job.unit, folders, &mut observations);
            }
            if let Some(pubspec) = shared_only_pubspec.get(job.unit.id.as_str()) {
                self.leave_out_pubspec_version(pubspec, &mut observations, &mut pubspec_digests);
            }
            let input = TracedPassInput {
                unit: job.unit,
                toolchain: &project.toolchain,
                universe: &plan.universe,
                observations,
                env: plan.env.digest.clone(),
                untraceable: observed.untraceable.clone().or(digest_error),
                executable: executable.as_deref(),
            };
            let id = &job.unit.id;
            let marked = recorder
                .store
                .serial_cause(id)
                .cloned()
                .map(|cause| (cause, observed_besides_dart(&recorder.store, id)));
            record_traced_result(
                &mut recorder.store,
                plan,
                input,
                true,
                &recorder.sha,
                &recorder.at,
            );
            // New observations lift a serial mark. Which Dart sources the
            // compiler reads depends on the other files of the call, though, so
            // they say nothing about the unit. Neither does any other path that
            // a Vitest file observed in a shared call and not alone.
            if let Some((cause, before)) = marked
                && (before == observed_besides_dart(&recorder.store, id)
                    || (job.unit.stack == Stack::Js && still_uses(observed, &cause)))
            {
                recorder.store.mark_serial_because(id, cause);
            }
        }
    }
}

/// What the last traced pass of unit `id` observed, without the Dart sources.
fn observed_besides_dart(store: &PassStore, id: &str) -> Option<BTreeSet<Observation>> {
    let traced = store.get(id)?.trace.as_ref()?;
    let observations = traced.observations.keys();
    Some(
        observations
            .filter(|observation| !is_dart_source(observation.path()))
            .cloned()
            .collect(),
    )
}

/// True when `observed` has a path of the clash that is the `cause` of a mark,
/// or lists its folder.
fn still_uses(observed: &trace::Observed, cause: &SerialCause) -> bool {
    let SerialCause::Clash { path, more, .. } = cause else {
        return false;
    };
    std::iter::once(path)
        .chain(more.iter().map(|other| &other.path))
        .any(|path| {
            let folder = parent_dir(path).map(|folder| clash_key(&folder));
            let path = clash_key(path);
            observed.observations.iter().any(|observation| {
                let seen = clash_key(observation.path());
                let lists = matches!(
                    observation,
                    Observation::Listed(_) | Observation::Searched { .. }
                );
                seen == path || (lists && Some(&seen) == folder.as_ref())
            })
        })
}

/// The mark `cause` of a unit that a shared call did not clear: the unit is not
/// offered to one again.
fn found_in_shared_call(mut cause: SerialCause) -> SerialCause {
    if let SerialCause::Clash { rule, own_call, .. } = &mut cause {
        *rule = CLASH_RULE;
        *own_call = false;
    }
    cause
}

fn is_dart_source(path: &str) -> bool {
    path.ends_with(".dart")
}

/// What the units of one call observed, by unit.
struct FileTraces<'a> {
    /// Each unit that passed, with everything it observed.
    passes: Vec<(&'a TracedJob<'a>, trace::Observed)>,
    /// Unit id -> what the process that ran the unit's test file, and those
    /// below it, observed. Empty when the trace could not be split.
    own: BTreeMap<&'a str, trace::Observed>,
    /// Unit id -> `Read(<project_dir>/pubspec.yaml)` when it came only from the
    /// shared part of a split Flutter call and not from the unit's own
    /// processes (GitHub #79).
    shared_only_pubspec: BTreeMap<&'a str, Observation>,
    /// Why the trace could not be split.
    not_split: Option<String>,
    /// Whether Dart sources that only other units import were left out.
    divided: bool,
}

/// Splits the `trace` of a call of `jobs` (from a project with
/// `project_units`), of which `passed` passed (DEC-078). A unit observed what
/// its own processes observed and what the shared ones did. Only a Dart source
/// that other units of the project import and the unit does not (and its own
/// process did not touch) is left out: the compiler read it for them or from a
/// warm build cache. A Dart source that no unit of the project imports stays,
/// and a unit without an import graph ([`Deps::Global`]) keeps everything.
///
/// A unit without a process of its own ran no test: its file did not compile,
/// or it is skipped as a whole. The exception is a unit that is the only one of
/// its call, as every file of `dart test`: it keeps all the call observed. When
/// the tracer could not split the run, or a
/// process ran a file that is no unit of the call, some observations could be
/// missing from their unit, so every unit gets everything the call observed.
/// Dart sources are still left out as above, but none that any test program of
/// the call touched, because nothing tells which unit read it while it ran
/// (T-397). When the test programs are not known either, none is left out.
fn trace_files<'a>(
    normalizer: &Normalizer,
    project_units: &[TestUnit],
    jobs: &'a [TracedJob<'a>],
    passed: &[&'a TracedJob<'a>],
    trace: &SplitTrace,
) -> FileTraces<'a> {
    let units: BTreeMap<String, &str> = jobs
        .iter()
        .filter_map(|job| {
            let file = select::engine::unit_test_file(job.unit)?;
            Some((file, job.unit.id.as_str()))
        })
        .collect();
    let mut logs: BTreeMap<&str, &TraceLog> = BTreeMap::new();
    let mut not_split = trace.unusable.as_ref().map(|why| why.reason.clone());
    for (path, log) in &trace.files {
        match normalized_read(normalizer, Path::new(path)).and_then(|file| units.get(&file)) {
            Some(id) => {
                logs.insert(*id, log);
            }
            None => {
                not_split.get_or_insert_with(|| {
                    format!("a process ran {path}, which is not a file of the call")
                });
            }
        }
    }
    let own: BTreeMap<&str, trace::Observed> = jobs
        .iter()
        .filter_map(|job| {
            let id = job.unit.id.as_str();
            Some((id, observe(normalizer, logs.get(id)?, job)))
        })
        .collect();
    let imported: BTreeSet<&str> = project_units
        .iter()
        .filter_map(|unit| match &unit.deps {
            Deps::Files(files) => Some(files),
            Deps::Global => None,
        })
        .flatten()
        .map(String::as_str)
        .filter(|path| is_dart_source(path))
        .collect();
    // What the test programs of a call that was not split observed together.
    let testers: Option<TraceLog> = match &trace.unusable {
        Some(why) => why.testers.clone(),
        None => not_split
            .is_some()
            .then(|| TraceLog::merged(trace.files.values().cloned())),
    };
    // A file that ran alone and has no process of its own in the trace, such as
    // in `dart test`, where one process compiles and runs it: nothing tells what
    // the test read while it ran from what was compiled.
    let is_alone_unknown = jobs.len() == 1 && logs.is_empty();
    let divides = !is_alone_unknown && (not_split.is_none() || testers.is_some());
    // What `job` observed of `log`, without the Dart sources that only other
    // units import.
    let divided = |job: &TracedJob<'_>, log: &TraceLog| {
        let mut observed = observe(normalizer, log, job);
        if let Deps::Files(files) = &job.unit.deps
            && divides
        {
            let by_testers = testers.as_ref().map(|log| observe(normalizer, log, job));
            let touched: BTreeSet<&str> = own
                .get(job.unit.id.as_str())
                .into_iter()
                .chain(&by_testers)
                .flat_map(|own| &own.observations)
                .map(Observation::path)
                .collect();
            observed.observations.retain(|observation| {
                let path = observation.path();
                !imported.contains(path) || files.contains(path) || touched.contains(path)
            });
        }
        observed
    };
    let whole = not_split.is_some().then(|| trace.whole());
    let shared = whole
        .is_none()
        .then(|| normalizer.normalize(&trace.shared).observations);
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    // The paths of the shared part that only the flutter tool looked at.
    let tool_inputs = |job: &TracedJob<'_>| -> BTreeSet<String> {
        let Some(shared) = shared.as_ref().filter(|_| job.unit.stack == Stack::Dart) else {
            return BTreeSet::new();
        };
        let mut kept = shared.clone();
        let home = home.as_deref().map(Path::new);
        without_tool_inputs(&mut kept, &job.unit.project_dir, home);
        let gone = shared.difference(&kept);
        gone.map(|observation| observation.path().to_string())
            .collect()
    };
    let mut pubspecs: BTreeMap<&'a str, Observation> = BTreeMap::new();
    let passes = passed
        .iter()
        .map(|&job| {
            let observed = match &whole {
                Some(log) => divided(job, log),
                None => {
                    let mut log = trace.shared.clone();
                    if let Some(own_log) = logs.get(job.unit.id.as_str()) {
                        log.add(own_log);
                    }
                    let mut observed = divided(job, &log);
                    // What the unit's own processes observed stays.
                    let gone = tool_inputs(job);
                    let own = own.get(job.unit.id.as_str());
                    observed.observations.retain(|observation| {
                        !gone.contains(observation.path())
                            || own.is_some_and(|own| own.observations.contains(observation))
                    });
                    if !is_alone_unknown
                        && job.unit.stack == Stack::Dart
                        && let Some(shared) = shared.as_ref()
                        && let Some(pubspec) = shared_only_pubspec(
                            shared,
                            own.map(|own| &own.observations),
                            &job.unit.project_dir,
                        )
                        && observed.observations.contains(&pubspec)
                    {
                        pubspecs.insert(job.unit.id.as_str(), pubspec);
                    }
                    observed
                }
            };
            (job, observed)
        })
        .collect();
    FileTraces {
        passes,
        own: if whole.is_some() {
            BTreeMap::new()
        } else {
            own
        },
        shared_only_pubspec: pubspecs,
        not_split,
        divided: divides,
    }
}

/// Records a traced result like [`PassStore::record_traced_result`], with the
/// inputs of the owner's `[test_select] global` files in the record (DEC-053):
/// the next selection compares the same inputs it computes now. What the
/// owner's `ignore` entries match is not stored ([`PassRecord::leave_out`]).
fn record_traced_result(
    store: &mut PassStore,
    plan: &Plan,
    input: TracedPassInput<'_>,
    passed: bool,
    sha: &str,
    at: &str,
) {
    if passed {
        store.record_env(&plan.env);
    }
    // Without owner entries traced_inputs equals static_deps, which the store
    // records itself; with an ignore entry alone the recorded inputs must
    // still leave the ignored paths out, or the unit would never be skipped.
    if !passed || (plan.user_global.is_empty() && plan.user_ignore.is_empty()) {
        store.record_traced_result(input, passed, sha, at);
        return;
    }
    let id = input.unit.id.clone();
    let inputs = traced_inputs(
        input.unit,
        input.universe,
        &plan.user_ignore,
        &plan.user_global,
    );
    let mut record = PassRecord::from_traced(input, sha, at);
    record.digest = digest(&inputs, &record.toolchain);
    record.inputs = inputs;
    record.leave_out(&plan.user_ignore);
    store.record_pass(&id, record);
}

/// Files outside a project that programs write whenever they start, as patterns
/// that match without regard to case, each with the reason why two tests that
/// write one do not disturb each other.
const HARMLESS_FILES: [(&str, &str); 2] = [
    (
        "C:/ProgramData/NVIDIA Corporation/Drs",
        "the NVIDIA driver keeps its own profiles there and writes them for every program that draws",
    ),
    (
        "**/ms-playwright/**/debug.log",
        "Chromium only appends messages to the log in its own folder, and no test reads them",
    ),
];

/// True when `file` (repository-relative or absolute) is the lock file of a
/// Python environment: uv opens it for writing at every start.
fn is_python_env_lock(root: &Path, file: &str) -> bool {
    let file = Path::new(file);
    file.file_name() == Some(OsStr::new(".lock"))
        && file
            .parent()
            .is_some_and(|dir| root.join(dir).join("pyvenv.cfg").is_file())
}

/// The locks that cargo keeps for itself in a profile folder such as `target/debug`.
const CARGO_LOCKS: [&str; 3] = [".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

/// True when `file` (repository-relative or absolute) is a lock of cargo, or a
/// dependency file (`.d`) in a folder that cargo locks. cargo guards those folders
/// with these locks itself, and every start of cargo writes them (GitHub #70).
fn is_cargo_own(root: &Path, file: &str) -> bool {
    let path = Path::new(file);
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    // This includes `.cargo-lock` itself.
    if name.starts_with(".cargo-") && name.ends_with("-lock") {
        return true;
    }
    // The folder of the file and the two folders above it may hold the locks.
    path.extension() == Some(OsStr::new("d"))
        && path.ancestors().skip(1).take(3).any(|dir| {
            CARGO_LOCKS
                .iter()
                .any(|lock| root.join(dir).join(lock).is_file())
        })
}

/// True when `file` lies in the package cache of uv, or is the lock of the Python
/// versions that uv installs. Every start of uv writes some of these files, and uv
/// locks them itself (GitHub #60).
fn is_uv_cache(file: &str) -> bool {
    let mut patterns = vec![
        "%LOCALAPPDATA%/uv/cache".to_string(),
        "%APPDATA%/uv/python/.lock".to_string(),
    ];
    if std::env::var_os("UV_CACHE_DIR").is_some_and(|dir| !dir.is_empty()) {
        patterns.push("%UV_CACHE_DIR%".to_string());
    }
    config::is_shared_file(file, &patterns)
}

/// True when `file` lies in a cache that Vite or one of its plugins keeps in
/// `node_modules/.vite`, such as the results of Vitest. Each start writes the same
/// content there (GitHub #71). The optimizer folder `.vite/deps` is no such cache:
/// Vite renames it, and tests in a browser may load from it.
fn is_vite_cache(file: &str) -> bool {
    let lower = file.to_lowercase();
    let parts: Vec<&str> = lower
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    parts.windows(3).any(|three| {
        three[0] == "node_modules" && three[1] == ".vite" && !three[2].starts_with("deps")
    })
}

/// `path` of an observation as a person writes it in `phase.toml`: without
/// [`trace::ABS_PREFIX`] and with `/`.
fn shown_path(path: &str) -> String {
    let path = path.strip_prefix(trace::ABS_PREFIX).unwrap_or(path);
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_string()
    }
}

/// The folders that only the pytest process of a unit listed, when that says
/// nothing about the unit (T-375, DEC-085, refined by GitHub #78 / DEC-098).
#[derive(Debug, Clone, Default)]
struct PytestFolders {
    /// The folders, by [`clash_key`].
    listed: BTreeSet<String>,
    /// The searches with a pattern in these folders by the other processes, such
    /// as that of cmd for the program it starts.
    searched: BTreeSet<Observation>,
}

/// The file in which the pytest plugin notes the folders that other code listed
/// (matches `PLUGIN_LISTINGS_VAR` and `LISTINGS_FILENAME` in
/// `src/select/python_run.rs`).
fn pytest_listings_path(job: &TracedJob<'_>) -> PathBuf {
    job.command
        .env
        .iter()
        .find(|(key, _)| key == "PHASE_PYTEST_LISTINGS")
        .map(|(_, value)| PathBuf::from(value))
        .unwrap_or_else(|| job.dir.join("listings.txt"))
}

/// What the pytest process of `job` and what all other processes of its last run
/// observed, from the raw logs of the tracer. The pytest process is the one that
/// wrote the report. `None` when the logs do not show exactly one, as for a
/// tracer without such logs.
#[cfg(windows)]
fn split_off_pytest(job: &TracedJob<'_>) -> Option<(TraceLog, TraceLog)> {
    use crate::select::trace_windows::parse_log_dir;

    // The folder of a run has a name of its own, so the end of the path is
    // enough, however the log spells the rest.
    let report = job.command.report.as_deref()?;
    let report = Path::new(report.parent()?.file_name()?).join(report.file_name()?);
    let parsed = parse_log_dir(&job.dir.join(LOG_DIR)).ok()?;
    let (pytest, others): (Vec<TraceLog>, Vec<TraceLog>) = parsed
        .processes
        .into_iter()
        .map(|process| process.log)
        .partition(|log| {
            let mut written = log.written.iter();
            written.any(|path| Path::new(path).ends_with(&report))
        });
    let [pytest] = <[TraceLog; 1]>::try_from(pytest).ok()?;
    let mut rest = parsed.unplaced;
    for log in &others {
        rest.add(log);
    }
    Some((pytest, rest))
}

/// Only the Windows tracer has logs by process.
#[cfg(not(windows))]
fn split_off_pytest(_job: &TracedJob<'_>) -> Option<(TraceLog, TraceLog)> {
    None
}

/// Finds units in a parallel batch that clashed: two units clash when one
/// wrote a path the other opened, listed (itself or its containing folder),
/// looked up or wrote. A folder that was only searched with a pattern counts as
/// listed. Normalized observations already drop paths under the system temp dir. A
/// path for which `is_harmless` is true is no clash.
///
/// For a unit of `pytest` a new entry in a folder that only its pytest process
/// listed is no clash (T-375), and a search counts only when it finds the entry:
/// cmd searches the project folder for the program of every run.
///
/// Returns by unit id every clashing path and what the unit did with it. The
/// path that the most units share comes first, so one line of the report covers
/// as many units as possible.
fn detect_clashes(
    batch: &[(&str, trace::Observed)],
    pytest: &BTreeMap<String, PytestFolders>,
    is_harmless: impl Fn(&str) -> bool,
) -> BTreeMap<String, Vec<OtherClash>> {
    // Key -> the path as observed, and what each unit did with it.
    let mut written: BTreeMap<String, (&str, BTreeMap<usize, ClashKind>)> = BTreeMap::new();
    // Folder -> who listed it, with the pattern when only the names count that
    // it finds.
    let mut listed_by: BTreeMap<String, Vec<(usize, Option<&str>)>> = BTreeMap::new();
    for (index, (id, observed)) in batch.iter().enumerate() {
        let folders = pytest.get(*id);
        let searched = folders.into_iter().flat_map(|folders| &folders.searched);
        for obs in observed.observations.iter().chain(searched) {
            match obs {
                Observation::Written(path) => {
                    let (_, units) = written
                        .entry(clash_key(path))
                        .or_insert_with(|| (path, BTreeMap::new()));
                    units.insert(index, ClashKind::Wrote);
                }
                Observation::Listed(path) => {
                    let key = clash_key(path);
                    if folders.is_none_or(|folders| !folders.listed.contains(&key)) {
                        listed_by.entry(key).or_default().push((index, None));
                    }
                }
                Observation::Searched { folder, pattern } => {
                    let pattern = folders.map(|_| pattern.as_str());
                    let searchers = listed_by.entry(clash_key(folder)).or_default();
                    searchers.push((index, pattern));
                }
                Observation::Read(_) | Observation::Absent(_) => {}
            }
        }
    }
    for (index, (_, observed)) in batch.iter().enumerate() {
        for obs in &observed.observations {
            let kind = match obs {
                Observation::Written(_) => continue,
                Observation::Read(_) => ClashKind::Read,
                Observation::Absent(_) => ClashKind::LookedFor,
                Observation::Listed(_) | Observation::Searched { .. } => ClashKind::Listed,
            };
            if let Some((_, units)) = written.get_mut(&clash_key(obs.path())) {
                units.entry(index).or_insert(kind);
            }
        }
    }
    for (key, (_, units)) in &mut written {
        let Some(parent) = parent_dir(key) else {
            continue;
        };
        let name = key.strip_prefix(&parent).unwrap_or(key);
        let name = name.trim_start_matches(['/', '\\']);
        for &(index, pattern) in listed_by.get(&parent).into_iter().flatten() {
            if pattern.is_none_or(|pattern| trace::matches_pattern(pattern, name)) {
                units.entry(index).or_insert(ClashKind::Listed);
            }
        }
    }

    let mut clashes: Vec<_> = written
        .into_values()
        .filter(|(path, units)| units.len() > 1 && !is_harmless(path))
        .collect();
    // Stable, so paths with as many units stay in alphabetical order.
    clashes.sort_by_key(|(_, units)| std::cmp::Reverse(units.len()));
    let mut clashing: BTreeMap<String, Vec<OtherClash>> = BTreeMap::new();
    for (path, units) in clashes {
        for (index, kind) in units {
            if let Some((id, _)) = batch.get(index) {
                let path = path.to_string();
                let paths = clashing.entry((*id).to_string()).or_default();
                paths.push(OtherClash { path, kind });
            }
        }
    }
    clashing
}

/// The paths with the number of their units, most units first, else by name.
fn most_shared<'a>(units: impl Iterator<Item = (&'a str, usize)>) -> Vec<(&'a str, usize)> {
    let mut paths: Vec<_> = units.collect();
    paths.sort_by_cached_key(|&(path, count)| (std::cmp::Reverse(count), clash_key(path)));
    paths
}

/// How many of `jobs` run one at a time because of a mark, by the path of the
/// mark. `None` counts the marks of FailedBesideOthers, which have no path.
fn kept_out_by_mark(
    plan: &Plan,
    store: &PassStore,
    jobs: &[TracedJob<'_>],
) -> BTreeMap<Option<String>, usize> {
    let mut kept = BTreeMap::new();
    for job in jobs {
        let by = match plan.serial_cause(store, &job.unit.id) {
            Some(OneAtATime::Clash { path, .. }) => Some(shown_path(path)),
            Some(OneAtATime::FailedBesideOthers) => None,
            None => continue,
        };
        *kept.entry(by).or_default() += 1;
    }
    kept
}

/// The warning for the Vitest files of one JS project that run one at a time
/// and not in its shared call, counted by [`kept_out_by_mark`]. It names the
/// mark that keeps the most files out and counts the other marks. `None` when
/// no file is kept out.
fn kept_out_line(kept: &BTreeMap<Option<String>, usize>) -> Option<String> {
    let total: usize = kept.values().sum();
    let (lead, _) = kept
        .iter()
        .min_by_key(|&(by, count)| (std::cmp::Reverse(*count), by))?;
    let (one, many) = match lead {
        Some(path) => (format!("it uses {path}"), format!("they use {path}")),
        None => (
            "it failed beside other files".to_string(),
            "they failed beside other files".to_string(),
        ),
    };
    let line = match total {
        1 => format!("warning: 1 Vitest file runs one at a time and not in the shared call: {one}"),
        count => {
            let others = match kept.len().saturating_sub(1) {
                0 => String::new(),
                more => format!(" and {more} other files"),
            };
            format!(
                "warning: {count} Vitest files run one at a time and not in the shared call: {many}{others}"
            )
        }
    };
    Some(line)
}

/// One warning per first path for the units that `clashes` marks serial. It
/// names the other paths of these units too.
fn clash_warnings(clashes: &BTreeMap<String, Vec<OtherClash>>) -> Vec<String> {
    let mut by_path: BTreeMap<&str, Vec<ClashKind>> = BTreeMap::new();
    let mut others: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut shared: BTreeMap<&str, usize> = BTreeMap::new();
    for paths in clashes.values() {
        for clash in paths {
            *shared.entry(&clash.path).or_default() += 1;
        }
        if let Some((first, more)) = paths.split_first() {
            by_path.entry(&first.path).or_default().push(first.kind);
            let others = others.entry(&first.path).or_default();
            others.extend(more.iter().map(|clash| clash.path.as_str()));
        }
    }
    by_path
        .into_iter()
        .map(|(path, kinds)| {
            let also = others.get(path).into_iter().flatten();
            let also = most_shared(
                also.map(|&other| (other, shared.get(other).copied().unwrap_or_default())),
            );
            let mut named = also
                .iter()
                .take(4)
                .map(|(other, _)| shown_path(other).to_string())
                .collect::<Vec<_>>()
                .join(", ");
            if also.len() > 4 {
                named.push_str(&format!(" and {} more", also.len() - 4));
            }
            let (also, add) = if also.is_empty() {
                (String::new(), "the file")
            } else {
                (format!(" (they also share: {named})"), "the files")
            };
            let path = shown_path(path);
            let units = match kinds.len() {
                1 => "1 unit runs".to_string(),
                count => format!("{count} units run"),
            };
            let why = match kinds.as_slice() {
                [ClashKind::Wrote] => format!("it writes {path}, which other units use"),
                [_] => format!("it uses {path}, which another unit writes"),
                kinds if kinds.iter().all(|kind| *kind == ClashKind::Wrote) => {
                    format!("they all write {path}")
                }
                _ => format!("they all use {path}, and at least one unit writes it"),
            };
            format!(
                "warning: {units} one at a time from now on: {why}{also} (if that disturbs no test, add {add} to [test_select] shared_files)"
            )
        })
        .collect()
}

fn clash_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_string()
    }
}

fn parent_dir(path: &str) -> Option<String> {
    if let Some(rest) = path.strip_prefix(trace::ABS_PREFIX) {
        let sep = if cfg!(windows) { '\\' } else { '/' };
        let (dir, _) = rest.rsplit_once(sep)?;
        if !cfg!(windows) && dir.is_empty() {
            Some(format!("{}/", trace::ABS_PREFIX))
        } else {
            Some(format!("{}{dir}", trace::ABS_PREFIX))
        }
    } else if path.is_empty() {
        None
    } else {
        Some(
            path.rsplit_once('/')
                .map_or(String::new(), |(dir, _)| dir.to_string()),
        )
    }
}

/// The normalized observations of a traced run: what `log` reports plus the
/// unit's `inputs` (its executable and what it was built from, read before the
/// run), untraceable when the inputs are incomplete.
///
/// The unit's own inputs stay reads even when the run writes them (T-228): its
/// test file, and for Rust its executable and what it was built from. A path
/// that was missing for the build stays absent. Every other path the run wrote
/// is an output ([`trace::OUTPUT`]), see [`observation_digests`].
fn observe(normalizer: &Normalizer, log: &TraceLog, job: &TracedJob<'_>) -> trace::Observed {
    let mut observed = if job.inputs.is_empty() {
        normalizer.normalize(log)
    } else {
        let mut log = log.clone();
        log.add(&input_log(&job.inputs));
        normalizer.normalize(&log)
    };
    keep_own_inputs(normalizer, &mut observed, job);
    observed
}

/// The `inputs` of a unit as a log of the build.
fn input_log(inputs: &UnitInputs) -> TraceLog {
    TraceLog {
        opened: raw_paths(inputs.files.iter().chain(&inputs.executable)),
        listed: raw_paths(&inputs.folders),
        absent: raw_paths(&inputs.absent),
        untraceable: inputs.untraceable.clone(),
        ..TraceLog::default()
    }
}

/// `paths` as a [`TraceLog`] holds them.
fn raw_paths<'p>(paths: impl IntoIterator<Item = &'p PathBuf>) -> BTreeSet<String> {
    let paths = paths.into_iter();
    paths
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

/// The paths that did not exist when the unit of `job` was built, although a
/// build script or cargo looked for them.
fn missing_for_build(normalizer: &Normalizer, job: &TracedJob<'_>) -> BTreeSet<Observation> {
    let log = TraceLog {
        absent: raw_paths(&job.inputs.absent),
        ..TraceLog::default()
    };
    normalizer.normalize(&log).observations
}

/// Puts back the unit's own inputs that the run also wrote: the normalizer
/// reports a path that was written as written only, and the self check of
/// `trace_contains_unit` needs the test file (or the executable) as a read.
fn keep_own_inputs(normalizer: &Normalizer, observed: &mut trace::Observed, job: &TracedJob<'_>) {
    observed
        .observations
        .extend(missing_for_build(normalizer, job));
    let keep: BTreeSet<String> = normalizer
        .normalize(&input_log(&job.inputs))
        .observations
        .into_iter()
        .filter_map(|obs| match obs {
            Observation::Read(path) => Some(path),
            _ => None,
        })
        .chain(select::engine::unit_test_file(job.unit))
        .map(|path| clash_key(&path))
        .collect();
    let rewritten: Vec<String> = observed
        .observations
        .iter()
        .filter_map(|obs| match obs {
            Observation::Written(path) if keep.contains(&clash_key(path)) => Some(path.clone()),
            _ => None,
        })
        .collect();
    observed
        .observations
        .extend(rewritten.into_iter().map(Observation::Read));
}

/// The normalized path of `path` as a file read; `None` when it is dropped
/// (such as a path under the temp folder).
fn normalized_read(normalizer: &Normalizer, path: &Path) -> Option<String> {
    let mut log = TraceLog::default();
    log.opened.insert(path.to_string_lossy().into_owned());
    normalizer
        .normalize(&log)
        .observations
        .into_iter()
        .find_map(|obs| match obs {
            Observation::Read(path) => Some(path),
            _ => None,
        })
}

/// The digest of every one of `observations`. Repository files read during
/// the run keep the blob ids of the checkout from before the run. A path the
/// run wrote is an output, not an input (T-228): it is recorded as
/// [`trace::OUTPUT`], which matches whatever the path holds later, so a unit
/// whose own run (or another unit's run) rewrites a log, a lock or a cache
/// file is not "changed" by it. The observation itself stays in the record,
/// so the set of paths a unit touches is still known.
fn observation_digests<'o>(
    repo: &Repo,
    plan: &Plan,
    observations: impl IntoIterator<Item = &'o Observation>,
) -> Result<BTreeMap<Observation, String>, PhaseError> {
    let (written, observed): (BTreeSet<&Observation>, BTreeSet<&Observation>) = observations
        .into_iter()
        .partition(|observation| observation.after_run());
    let mut digests =
        trace::digest_all(observed, &DigestContext::new(repo.root(), &plan.universe))?;
    digests.extend(
        written
            .into_iter()
            .map(|observation| (observation.clone(), trace::OUTPUT.to_string())),
    );
    Ok(digests)
}

/// Prints the captured output of a unit run as `echo` says: stdout to stdout
/// and stderr to stderr ([`Echo::Split`]), or both to stderr
/// ([`Echo::Stderr`]).
fn echo_output(echo: Echo, outcome: &RunOutcome) {
    match echo {
        Echo::Silent => {}
        Echo::Split => {
            let mut out = io::stdout().lock();
            let _ = out
                .write_all(outcome.stdout.as_bytes())
                .and_then(|()| out.flush());
            let mut err = io::stderr().lock();
            let _ = err
                .write_all(outcome.stderr.as_bytes())
                .and_then(|()| err.flush());
        }
        Echo::Stderr => {
            let mut err = io::stderr().lock();
            let _ = err
                .write_all(outcome.stdout.as_bytes())
                .and_then(|()| err.write_all(outcome.stderr.as_bytes()))
                .and_then(|()| err.flush());
        }
    }
}

/// The failed result of a unit the runner did not report (a runner bug, or its
/// command could not be started); its `PHASE-STEP` line is printed here, since
/// the runner did not print one.
fn missing_result(unit: &TestUnit, ctx: &Ctx) -> UnitResult {
    echo_line(ctx, &step_line(&unit.id, "failed", 0.0));
    UnitResult {
        id: unit.id.clone(),
        passed: false,
        seconds: 0.0,
    }
}

/// Adds what the run learned about the Rust lib units to a report: one line of
/// `human` per rest unit that ran tests in modules, and the `rest_tests` key of
/// `data`. With `every_unit` also the module units that no test belongs to
/// (`units_without_tests`).
fn report_lib_findings(
    findings: &RunFindings,
    every_unit: bool,
    data: &mut Value,
    human: &mut String,
) {
    data["rest_tests"] = findings
        .rest
        .iter()
        .map(|(unit, tests)| json!({ "unit": unit, "tests": tests }))
        .collect();
    for (unit, tests) in &findings.rest {
        human.push_str(&format!(
            "\n{unit} also runs {} {} in modules that phase does not see in the source: {}",
            tests.len(),
            if tests.len() == 1 { "test" } else { "tests" },
            short_list(tests)
        ));
    }
    if !every_unit {
        return;
    }
    let unmatched = &findings.unmatched;
    data["units_without_tests"] = json!(unmatched);
    if !unmatched.is_empty() {
        human.push_str(&format!(
            "\n{} module {} matched no test: {}",
            unmatched.len(),
            if unmatched.len() == 1 {
                "unit"
            } else {
                "units"
            },
            short_list(unmatched)
        ));
    }
}

/// The first [`MAX_NAMES`] of `names`, then `and N more`.
fn short_list(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(MAX_NAMES).map(String::as_str).collect();
    let mut text = shown.join(", ");
    if names.len() > MAX_NAMES {
        text.push_str(&format!(" and {} more", names.len() - MAX_NAMES));
    }
    text
}

/// The report of a run that `error` ended before every selected unit had a
/// result: what has a result, what failed so far and what has none.
fn early_end_report(
    plan: &Plan,
    all: bool,
    audit: bool,
    outcome: &Executed,
    error: &PhaseError,
) -> Report {
    let results = &outcome.results;
    let selection = &plan.selection;
    let done: BTreeSet<&str> = results.iter().map(|result| result.id.as_str()).collect();
    let without_result: Vec<String> = selection
        .selected
        .iter()
        .map(|choice| choice.id.clone())
        .filter(|id| !done.contains(id.as_str()))
        .collect();
    let failed: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed)
        .map(|result| result.id.as_str())
        .collect();
    let failed_once: Vec<&String> = without_result
        .iter()
        .filter(|id| outcome.failed_once.contains(*id))
        .collect();
    let passed = results.len() - failed.len();

    let mut warnings = plan.warnings();
    warnings.extend(outcome.warnings.iter().cloned());
    let mut lines = warnings.clone();
    lines.push(format!("error[{}]: {error}", error.code()));
    if let Some(hint) = error.hint() {
        lines.push(format!("  hint: {hint}"));
    }
    lines.extend(error.fixes().iter().map(|fix| format!("  fix: {fix}")));
    let mut summary = format!(
        "The run ended early: {passed} passed, {} failed, {} of {} selected test units have no result",
        failed.len(),
        without_result.len(),
        selection.selected.len()
    );
    if !without_result.is_empty() {
        summary.push_str(&format!(": {}", short_list(&without_result)));
    }
    lines.push(summary);
    lines.extend(failed.iter().map(|id| format!("  failed {id}")));
    lines.extend(
        failed_once
            .iter()
            .map(|id| format!("  failed {id} beside other tests; its second try did not run")),
    );

    let mut data = json!({
        "dry_run": false,
        "all": all,
        "traced": plan.tracing.traced(),
        "warning": (!warnings.is_empty()).then(|| warnings.join("\n")),
        "warnings": warnings,
        "clashes": clashes_json(&outcome.clashes),
        "units": plan.unit_count(),
        "selected": choices_json(plan, &outcome.store, &selection.selected),
        "skipped": choices_json(plan, &outcome.store, &selection.skipped),
        "results": results.iter().map(|result| json!({
            "id": result.id,
            "passed": result.passed,
            "seconds": result.seconds,
        })).collect::<Vec<_>>(),
        "passed": passed,
        "failed": failed.len(),
        "units_without_result": without_result,
        "failed_once": failed_once,
        "error": {
            "code": error.code(),
            "message": error.to_string(),
            "hint": error.hint(),
            "fixes": error.fixes(),
        },
        "ok": false,
    });
    if audit {
        data["audit"] = json!(true);
    }
    let again = if audit {
        "phase test-changed --audit"
    } else {
        "phase test-changed"
    };
    Report::new(COMMAND, data, lines.join("\n"))
        .with_next(vec![again.to_string()])
        .with_failure(format!(
            "the run ended early, {} selected test unit(s) have no result: {error}",
            without_result.len()
        ))
}

fn run_report(plan: &Plan, all: bool, outcome: &Executed) -> Report {
    let Executed {
        results, warnings, ..
    } = outcome;
    let selection = &plan.selection;
    let passed = results.iter().filter(|result| result.passed).count();
    let failed: Vec<&str> = results
        .iter()
        .filter(|result| !result.passed)
        .map(|result| result.id.as_str())
        .collect();

    let mut human = if results.is_empty() {
        format!(
            "Nothing to run: all {} test units are unchanged since they passed.",
            selection.skipped.len()
        )
    } else {
        format!(
            "Ran {} of {} test units: {passed} passed, {} failed, {} skipped unchanged.",
            results.len(),
            plan.unit_count(),
            failed.len(),
            selection.skipped.len()
        )
    };
    if plan.unit_count() == 0 {
        human = "No test units found.".to_string();
    }
    let old_env_note = old_env_digest_line(plan);
    if let Some(line) = no_history_line(plan) {
        human.push_str(&format!("\n{line}"));
    }
    if let Some(line) = old_env_note {
        human.push_str(&format!("\n{line}"));
    }
    for id in &failed {
        human.push_str(&format!("\n  failed {id}"));
    }
    let mut all_warnings = plan.warnings();
    all_warnings.extend(warnings.iter().cloned());
    if !all_warnings.is_empty() {
        human = format!("{}\n{human}", all_warnings.join("\n"));
    }
    let warning = if all_warnings.is_empty() {
        None
    } else {
        Some(all_warnings.join("\n"))
    };

    let mut data = json!({
        "dry_run": false,
        "all": all,
        "no_history": no_history_json(plan),
        "traced": plan.tracing.traced(),
        "warning": warning,
        "warnings": all_warnings,
        "units": plan.unit_count(),
        "selected": choices_json(plan, &outcome.store, &selection.selected),
        "skipped": choices_json(plan, &outcome.store, &selection.skipped),
        "same_program": outcome.same_programs.keys().collect::<Vec<_>>(),
        "clashes": clashes_json(&outcome.clashes),
        "results": results.iter().map(|result| json!({
            "id": result.id,
            "passed": result.passed,
            "seconds": result.seconds,
        })).collect::<Vec<_>>(),
        "passed": passed,
        "failed": failed.len(),
        "units_without_result": [],
        "ok": failed.is_empty(),
    });
    if let Some(line) = old_env_note {
        data["note"] = json!(line);
    }
    add_path_change(plan, &mut data);
    report_lib_findings(&outcome.findings, all, &mut data, &mut human);
    plan.report_listed(all, &mut data, &mut human);
    plan.report_left_out_targets(all, &mut data, &mut human);
    plan.report_workspace_features(all, &mut data, &mut human);
    plan.report_left_out(&mut data, &mut human);
    let report = Report::new(COMMAND, data, human);
    if failed.is_empty() {
        report.with_next(vec!["phase status".to_string()])
    } else {
        report
            .with_next(vec!["phase test-changed".to_string()])
            .with_failure(format!(
                "{} test unit(s) failed: {}",
                failed.len(),
                failed.join(", ")
            ))
    }
}

/// One `PHASE-STEP` line (T-162 format).
fn step_line(id: &str, status: &str, seconds: f64) -> String {
    format!("PHASE-STEP {id} {status} {seconds}")
}

/// Prints a warning line to stderr, unless quiet.
fn warn_line(ctx: &Ctx, line: &str) {
    warn_unless(ctx.quiet, line);
}

/// [`warn_line`] for a thread, which cannot borrow the [`Ctx`].
fn warn_unless(quiet: bool, line: &str) {
    if quiet {
        return;
    }
    let mut err = io::stderr().lock();
    let _ = writeln!(err, "{line}").and_then(|()| err.flush());
}

/// Prints a line to stdout, or to stderr with `--json` so stdout keeps only
/// the JSON envelope.
fn echo_line(ctx: &Ctx, line: &str) {
    if ctx.quiet {
        return;
    }
    let _ = if ctx.json {
        let mut err = io::stderr().lock();
        writeln!(err, "{line}").and_then(|()| err.flush())
    } else {
        let mut out = io::stdout().lock();
        writeln!(out, "{line}").and_then(|()| out.flush())
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::select::RunSpec;

    #[test]
    fn a_unit_without_an_import_graph_or_a_process_of_its_own_keeps_every_dart_source() {
        let root = Path::new(if cfg!(windows) { r"C:\repo" } else { "/repo" });
        let paths = ["lib/a.dart", "test/a_test.dart", "test/b_test.dart"];
        let universe = FileUniverse::from_entries(paths.map(|path| (path, "blob")));
        let normalizer = Normalizer::new(&TraceRoots::new(root), &universe);
        let absolute = |path: &str| root.join(path).to_string_lossy().into_owned();
        let unit = |target: &str, deps: Deps| TestUnit {
            id: format!("dart:{target}"),
            stack: Stack::Dart,
            project_dir: String::new(),
            run: RunSpec {
                target: target.to_string(),
                ..RunSpec::default()
            },
            deps,
        };
        let imports = |paths: &[&str]| Deps::Files(paths.iter().map(ToString::to_string).collect());
        let trace = SplitTrace {
            files: ["test/a_test.dart", "test/b_test.dart"]
                .map(|path| (absolute(path), TraceLog::default()))
                .into(),
            shared: TraceLog {
                opened: paths.map(absolute).into(),
                ..TraceLog::default()
            },
            unusable: None,
        };
        let reads_of_b = |deps: Deps, trace: &SplitTrace, alone: bool| -> Vec<String> {
            let units = [
                unit(
                    "test/a_test.dart",
                    imports(&["lib/a.dart", "test/a_test.dart"]),
                ),
                unit("test/b_test.dart", deps),
            ];
            let jobs: Vec<TracedJob<'_>> = units
                .iter()
                .map(|unit| TracedJob {
                    project: 0,
                    unit,
                    command: UnitCommand {
                        command: String::new(),
                        cwd: root.to_path_buf(),
                        report: None,
                        env: Vec::new(),
                    },
                    dir: root.to_path_buf(),
                    inputs: UnitInputs::default(),
                    untraced: false,
                    offered: false,
                })
                .collect();
            let call = if alone { &jobs[1..] } else { &jobs[..] };
            let files = trace_files(&normalizer, &units, call, &[&jobs[1]], trace);
            assert_eq!(files.not_split, None);
            let (_, observed) = &files.passes[0];
            let reads = observed.observations.iter();
            reads.map(|read| read.path().to_string()).collect()
        };

        let own = || imports(&["test/b_test.dart"]);
        assert_eq!(reads_of_b(own(), &trace, false), ["test/b_test.dart"]);
        assert_eq!(reads_of_b(Deps::Global, &trace, false), paths);

        // `dart test` has no process per file, so b may have read the others.
        let dart_test = SplitTrace {
            files: BTreeMap::new(),
            ..trace
        };
        assert_eq!(reads_of_b(own(), &dart_test, true), paths);
        // A file without a process in a call of several ran no test.
        assert_eq!(reads_of_b(own(), &dart_test, false), ["test/b_test.dart"]);
    }

    #[test]
    fn a_folder_search_is_explained_by_its_pattern_and_clashes_like_a_listing() {
        let search = |pattern: &str| Observation::Searched {
            folder: "web".to_string(),
            pattern: pattern.to_string(),
        };
        let unit = TestUnit {
            id: "js:web/a.test.js".to_string(),
            stack: Stack::Js,
            project_dir: "web".to_string(),
            run: RunSpec::default(),
            deps: Deps::Global,
        };
        let traced = TracedPass {
            observations: [search("<.txt"), search("pnpm\"*")]
                .map(|seen| (seen, "names".to_string()))
                .into_iter()
                .collect(),
            ..TracedPass::default()
        };
        let facts =
            |path: &str| observed_facts(Path::new("nowhere"), &unit, &traced, path, || false);
        let found = |words: &str| vec![(words.to_string(), "listed-folder")];
        assert_eq!(facts("web/new.txt"), found("listed its folder (*.txt)"));
        assert_eq!(facts("web/pnpm.cmd"), found("listed its folder (pnpm.*)"));
        assert_eq!(facts("web/new.md"), []);
        assert_eq!(facts("web/sub/new.txt"), []);
        assert_eq!(facts("web"), [("listed it (*.txt)".to_string(), "listed")]);

        // What a test looks for in a folder that another one writes to can
        // differ from run to run, as with a listing.
        let batch = [
            ("a", BTreeSet::from([search("<.txt")])),
            (
                "b",
                BTreeSet::from([Observation::Written("web/new.txt".to_string())]),
            ),
        ]
        .map(|(id, observations)| {
            let observed = trace::Observed {
                observations,
                untraceable: None,
            };
            (id, observed)
        });
        let clashes = detect_clashes(&batch, &BTreeMap::new(), |_| false);
        assert_eq!(clashes.len(), 2);
        assert!(matches!(
            clashes.get("a").and_then(|paths| paths.first()),
            Some(OtherClash { path, kind: ClashKind::Listed }) if path == "web/new.txt"
        ));
    }

    #[test]
    fn test_all_env_var_selects_every_unit_unless_empty_zero_or_audit() {
        let plain = TestChangedArgs::default();
        assert!(!requests_all(&plain, None));
        assert!(!requests_all(&plain, Some(OsStr::new(""))));
        assert!(!requests_all(&plain, Some(OsStr::new("0"))));
        assert!(requests_all(&plain, Some(OsStr::new("1"))));
        assert!(requests_all(&plain, Some(OsStr::new("true"))));

        let flag = TestChangedArgs {
            all: true,
            ..TestChangedArgs::default()
        };
        assert!(requests_all(&flag, None));
        assert!(requests_all(&flag, Some(OsStr::new("0"))));

        let audit = TestChangedArgs {
            audit: true,
            ..TestChangedArgs::default()
        };
        assert!(!requests_all(&audit, Some(OsStr::new("1"))));
    }
}
