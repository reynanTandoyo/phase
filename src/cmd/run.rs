//! Implementation of `phase run test|build|live-check|clean` (DEC-018, DEC-019,
//! DEC-024, DEC-029, DEC-030).
//!
//! Executes the configured command from the frozen accepted `phase.toml`,
//! streams output to the terminal while capturing it, runs the configured test
//! stages first and stops at the first failing one (DEC-064), then runs `test_cmd`
//! and, when the project wants it, its failed steps once more (DEC-101, see
//! [`crate::cmd::retry_alone`]), marks the task checks it reports as covered,
//! retries the tasks a failed check gave back and runs the other deferred task
//! checks via `todo verify --wave` (DEC-071; none of this while `test_cmd` is
//! red), stamps `HEAD` on completion, and
//! bounces failed builds back to `CODE`. A cycle gets no test stamp unless
//! `phase test-changed` chose its tests (DEC-079, see [`crate::select::rule`]).
//! In `DONE` and `OFF` the three targets are plain runs instead, see
//! [`crate::cmd::plain_run`].

use std::collections::HashSet;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::accepted;
use crate::atomic::write_atomic_str;
use crate::cli::{RunArgs, RunTarget};
use crate::cmd::lifecycle::cycle_check_ids;
use crate::cmd::retry_alone::{self, FirstRun, RETRY_ALONE_VAR, RUN_STARTED_AT_VAR, Retry, Tree};
use crate::cmd::{Ctx, Report, plain_run};
use crate::config::{CompiledConfig, DeferredChecks, TestStage};
use crate::error::PhaseError;
use crate::gates::TodoInspector;
use crate::git::{Repo, is_clean_ignored};
use crate::guard::{shell, whole_suite};
use crate::owner::{self, Permit};
use crate::queue::{self, QueueEvent, QueueGuard, Request, RunEstimate, Target, WaitStatus};
use crate::runner::{self, RunOptions, RunOutcome};
use crate::select::mark::{SELECTION_PATH_VAR, SelectionFile, TestSelection};
use crate::select::rule;
use crate::state::{
    CycleState, JournalEntry, PhaseKind, RunRecord, Stamp, StampOutcome, StateStore, TestRule,
};
use crate::steps::{self, StepList, StepResult, StepStatus};
use crate::todo_cli::{PendingCheck, TodoCli, VerifyFailure, VerifyWaveOutcome};

/// Runs the task checks that `phase run test` makes after `test_cmd` ran:
/// the retry of tasks a failed check gave back, then the deferred checks
/// (DEC-029, DEC-071). `only` limits each step to the listed tasks (todo 1.6.0,
/// DEC-038); `None` means every task.
///
/// Implemented for [`TodoCli`] in production; tests can supply a fake.
pub trait WaveVerifier {
    /// Runs the deferred task checks as `agent`: of the tasks in `only`, or of
    /// every unverified done task when `only` is `None`.
    fn verify_wave(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError>;

    /// Finishes again the tasks that a failed check gave back, whose check now
    /// passes (`todo verify --retry-given-back`, todo 1.5.0), limited by `only`
    /// as in [`Self::verify_wave`].
    fn retry_given_back(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError>;

    /// The todo reader that finds the tasks created during the cycle with a
    /// pending check (T-161). `None` (the default) limits the cycle's tasks to
    /// the ones open at start and dispatched.
    fn inspector(&self) -> Option<&dyn TodoInspector> {
        None
    }

    /// The deferred checks that have not run yet, with their commands. The
    /// default knows none, so `test_cmd` cannot cover any.
    fn pending_checks(&self) -> Result<Vec<PendingCheck>, PhaseError> {
        Ok(Vec::new())
    }

    /// Marks the checks of `ids` as verified without running them, because
    /// `test_cmd` covered them (DEC-071), and returns the IDs that were marked.
    /// The default marks none.
    fn mark_verified(
        &self,
        _agent: &str,
        _ids: &[String],
        _note: &str,
    ) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }
}

impl WaveVerifier for TodoCli {
    fn inspector(&self) -> Option<&dyn TodoInspector> {
        Some(self)
    }

    fn pending_checks(&self) -> Result<Vec<PendingCheck>, PhaseError> {
        TodoCli::pending_checks(self)
    }

    fn mark_verified(
        &self,
        agent: &str,
        ids: &[String],
        note: &str,
    ) -> Result<Vec<String>, PhaseError> {
        TodoCli::mark_verified(self, agent, ids, note)
    }

    fn verify_wave(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        match only {
            Some(ids) => TodoCli::verify_wave_only(self, agent, ids),
            None => TodoCli::verify_wave(self, agent),
        }
    }

    fn retry_given_back(
        &self,
        agent: &str,
        only: Option<&[String]>,
    ) -> Result<VerifyWaveOutcome, PhaseError> {
        match only {
            Some(ids) => TodoCli::retry_given_back_only(self, agent, ids),
            None => TodoCli::retry_given_back(self, agent),
        }
    }
}

/// Hint for a refused `phase run test` whose task checks failed (DEC-030).
const DEFERRED_FAILURE_HINT: &str = "fix each failed check or its code (a wrong verify line: todo set <id> --verify \"<command>\"), then run `phase run test` again; it retries the tasks a failed check gave back";

/// Set to `1` for `test_cmd` and the test stages during `phase run test --all`,
/// so every `phase test-changed` inside the run selects every test unit (DEC-079).
pub const TEST_ALL_VAR: &str = "PHASE_TEST_ALL";

/// Exact owner command for `phase run test --all` (with `--alone` when set).
pub fn run_test_all_owner_command(alone: bool) -> String {
    if alone {
        "phase run test --all --alone".to_owned()
    } else {
        "phase run test --all".to_owned()
    }
}

/// Runs `phase run`.
pub fn run(args: &RunArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let verifier = TodoCli::default().with_cwd(repo.root());
    run_in_repo(&repo, args, ctx, &verifier, false)
}

/// Runs `phase run` using a caller-supplied [`WaveVerifier`] for deferred task
/// checks in `phase run test`.
pub fn run_with_verifier<W>(args: &RunArgs, ctx: &Ctx, verifier: &W) -> Result<Report, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    let repo = Repo::discover(&ctx.dir)?;
    run_in_repo(&repo, args, ctx, verifier, false)
}

/// Like [`run_with_verifier`], skipping the reason-or-terminal gate for
/// `phase run test --all`.
///
/// Callers implementing CLI commands must enforce [`owner::authorize`]
/// first (or call [`run`] / [`run_with_verifier`] directly).
pub fn run_as_owner_with_verifier<W>(
    args: &RunArgs,
    ctx: &Ctx,
    verifier: &W,
) -> Result<Report, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    let repo = Repo::discover(&ctx.dir)?;
    run_in_repo(&repo, args, ctx, verifier, true)
}

fn run_in_repo<W>(
    repo: &Repo,
    args: &RunArgs,
    ctx: &Ctx,
    verifier: &W,
    owner_confirmed: bool,
) -> Result<Report, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    if let RunTarget::Probe(probe_args) = &args.target {
        return crate::cmd::probe::run(repo, probe_args, args.no_wait, args.priority, ctx);
    }

    let store = StateStore::from_repo(repo);
    let (config, state) = load_config_and_state(repo, &store)?;

    if plain_run::applies(state.phase) {
        let plain = match &args.target {
            RunTarget::Test(test_args) => Some(plain_run::PlainOptions {
                target: Target::Test,
                no_wait: args.no_wait,
                alone: test_args.alone,
                all: test_args.all,
                priority: args.priority,
            }),
            RunTarget::Build => Some(plain_run::PlainOptions {
                target: Target::Build,
                no_wait: args.no_wait,
                alone: false,
                all: false,
                priority: args.priority,
            }),
            RunTarget::LiveCheck => Some(plain_run::PlainOptions {
                target: Target::LiveCheck,
                no_wait: args.no_wait,
                alone: false,
                all: false,
                priority: args.priority,
            }),
            RunTarget::Probe(_) | RunTarget::Clean => None,
        };
        if let Some(options) = plain {
            return plain_run::run(repo, &config, &store, ctx, options);
        }
    }

    // The cheap refusals come first, so a refused run never waits.
    let mut permit = None;
    let (target, alone, all) = match &args.target {
        RunTarget::Test(test_args) => {
            test_command(&config, &state)?;
            if test_args.all {
                permit = Some(if owner_confirmed {
                    Permit {
                        actor: "owner",
                        reason: None,
                    }
                } else {
                    let command = run_test_all_owner_command(test_args.alone);
                    owner::authorize(
                        "run test --all",
                        &command,
                        &ctx.dir,
                        test_args.reason.as_deref(),
                    )?
                });
            }
            cycle_test_rule(repo, &config, &state)?;
            (Target::Test, test_args.alone, test_args.all)
        }
        RunTarget::Build => {
            build_command(repo, &config, &state)?;
            (Target::Build, false, false)
        }
        RunTarget::LiveCheck => {
            live_check_command(repo, &config, &state)?;
            (Target::LiveCheck, false, false)
        }
        RunTarget::Probe(probe_args) => {
            return crate::cmd::probe::run(repo, probe_args, args.no_wait, args.priority, ctx);
        }
        RunTarget::Clean => return run_clean(repo, &config, &store, &state, ctx),
    };
    let options = TurnOptions {
        target,
        no_wait: args.no_wait,
        alone,
        priority: args.priority,
        length: RunLength::OfTarget { all },
    };
    let turn = take_turn_for(ctx, repo, &store, &options)?;

    // Config, state and HEAD may have changed during the wait: read them again.
    // Each run function repeats its refusals.
    let (config, state) = load_config_and_state(repo, &store)?;
    match &args.target {
        RunTarget::Test(_) => {
            let run_ctx = TestRunContext {
                repo,
                config: &config,
                store: &store,
                state: &state,
                ctx,
            };
            run_test(&run_ctx, verifier, turn, permit.as_ref())
        }
        RunTarget::Build => run_build(repo, &config, &store, &state, ctx, &turn),
        RunTarget::LiveCheck => run_live_check(repo, &config, &store, &state, ctx, turn),
        RunTarget::Probe(probe_args) => {
            crate::cmd::probe::run(repo, probe_args, args.no_wait, args.priority, ctx)
        }
        RunTarget::Clean => run_clean(repo, &config, &store, &state, ctx),
    }
}

pub(super) fn load_config_and_state(
    repo: &Repo,
    store: &StateStore,
) -> Result<(CompiledConfig, CycleState), PhaseError> {
    let config = accepted::load_accepted(repo)?.ok_or_else(|| {
        PhaseError::gate_refused("no accepted phase.toml found for the current cycle")
            .with_hint("start a cycle first to freeze phase.toml")
            .with_fix("phase start")
    })?;
    Ok((config, store.read_unlocked()?))
}

/// Hint printed once after the first `Waiting` line caused by a screen claim.
const FREE_SCREEN_HINT: &str = "Free the screen with: phase queue free-screen --reason \"<why>\"";

/// Another project's run that was active beside this one (DEC-074).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedWith {
    pub project: String,
    pub target: Target,
}

impl From<queue::Entry> for SharedWith {
    fn from(entry: queue::Entry) -> Self {
        Self {
            project: entry.project,
            target: entry.target,
        }
    }
}

/// Formats unique `project (target)` labels in order of first appearance.
fn neighbour_labels(shared_with: &[SharedWith]) -> Vec<String> {
    let mut labels: Vec<String> = Vec::new();
    for item in shared_with {
        let label = format!("{} ({})", item.project, item.target.as_str());
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    labels
}

/// Formats a wait line, appending the reason when the queue gave one.
pub fn wait_line(status: &WaitStatus, now: DateTime<Utc>) -> String {
    let line = status.line(now);
    match status.reason {
        Some(reason) => format!("{line} Waiting because {}.", reason.as_str()),
        None => line,
    }
}

/// One-line notice printed when a run starts beside one or more active runs.
pub fn running_beside_line(shared_with: &[SharedWith]) -> Option<String> {
    let labels = neighbour_labels(shared_with);
    (!labels.is_empty()).then(|| format!("Running beside {}.", labels.join(", ")))
}

/// Hint for a failed `phase run test` that shared the PC with another run.
pub fn shared_failure_note(shared_with: &[SharedWith]) -> Option<String> {
    let labels = neighbour_labels(shared_with);
    (!labels.is_empty()).then(|| {
        format!(
            "{} ran beside this test. If the failure looks like a timeout, repeat it with: phase run test --alone.",
            labels.join(", ")
        )
    })
}

/// Adds [`shared_failure_note`] to `error`'s hint and puts
/// `phase run test --alone` into its fixes (`next`) when `shared_with` is not
/// empty. Returns `error` unchanged for a run that was alone.
pub fn attach_shared_failure_hint(error: PhaseError, shared_with: &[SharedWith]) -> PhaseError {
    let Some(note) = shared_failure_note(shared_with) else {
        return error;
    };
    let hint = match error.hint() {
        Some(existing) if !existing.is_empty() => {
            let sep = if existing.ends_with(['.', '!', '?']) {
                " "
            } else {
                ". "
            };
            format!("{existing}{sep}{note}")
        }
        _ => note,
    };
    error.with_hint(hint).with_fix("phase run test --alone")
}

/// A heavy command's turn in its lane of the machine-wide queue (DEC-074).
/// Dropping it frees the lane.
#[derive(Debug)]
pub(crate) struct Turn {
    /// Time spent waiting; not part of any `duration_ms`.
    pub(crate) waited_ms: u64,
    /// `None` for in-process callers, which do not queue.
    guard: Option<QueueGuard>,
    /// True when no other compute run may be beside this one.
    alone: bool,
    /// Priority level requested for this run (0 first, 5 last).
    priority: u8,
    /// The runs that were beside this one in a seat it has given back.
    met_before: Vec<SharedWith>,
    /// Whole-run Job Object for compute runs started on the command line.
    meter: Option<runner::RunMeter>,
}

impl Turn {
    /// Claims the screen for `cycle_id` in `common_dir` while this turn holds
    /// the Live lane. Returns false without writing when this turn holds no
    /// Live lane (quiet caller, nested run, or unavailable queue).
    pub(crate) fn claim_screen(
        &self,
        common_dir: &Path,
        cycle_id: &str,
    ) -> Result<bool, PhaseError> {
        match &self.guard {
            Some(guard) => guard.claim_screen(common_dir, cycle_id),
            None => Ok(false),
        }
    }

    /// Takes back a screen claim made by [`Self::claim_screen`] when the state
    /// change that would activate it was refused.
    pub(crate) fn unclaim_screen(&self) -> Result<(), PhaseError> {
        match &self.guard {
            Some(guard) => guard.unclaim_screen(),
            None => Ok(()),
        }
    }

    /// Every run that was beside this one so far (also one that started later
    /// or has ended), in the order they met. Read just before the journal entry
    /// is written, while the lane is still held.
    pub(crate) fn shared_with(&self) -> Vec<SharedWith> {
        let now = self.guard.iter().flat_map(QueueGuard::shared_with);
        self.met_before
            .iter()
            .cloned()
            .chain(now.map(SharedWith::from))
            .collect()
    }

    /// The requested priority level when it is not the default (5).
    pub(crate) fn non_default_priority(&self) -> Option<u8> {
        (self.priority != queue::DEFAULT_PRIORITY).then_some(self.priority)
    }

    /// Adds `"priority"` to `target` when this run asked for a level other
    /// than the default (5).
    pub(crate) fn add_priority(&self, target: &mut Value) {
        if let Some(level) = self.non_default_priority() {
            target["priority"] = json!(level);
        }
    }

    /// True when no other compute run may be beside this one.
    pub(super) fn is_alone(&self) -> bool {
        self.alone
    }

    /// Gives the compute seat back and waits in line for one without a
    /// neighbour (DEC-101). It must not wait while it holds the seat: two runs
    /// that both want to be alone would block each other. The whole-run Job
    /// Object stays, because this process cannot leave it.
    ///
    /// A turn that is alone already, or that holds no seat, stays as it is.
    pub(super) fn retake_alone(&mut self, ctx: &Ctx, repo: &Repo) -> Result<(), PhaseError> {
        if self.alone || !self.guard.as_ref().is_some_and(QueueGuard::holds_lane) {
            return Ok(());
        }
        self.met_before = self.shared_with();
        self.guard = None;
        // A few steps, so the usual time of a whole run would mislead the others.
        let request = Request {
            target: Target::Test,
            repo_root: repo.root().to_path_buf(),
            expected_ms: None,
            alone: true,
            expected_peak_bytes: None,
        };
        // `--no-wait` is only about the start of the run, which is over.
        let guard = wait_for_seat(ctx, &request, false, Some(self.priority), None)?;
        self.waited_ms = self.waited_ms.saturating_add(guard.waited_ms);
        self.guard = Some(guard);
        self.alone = true;
        Ok(())
    }

    /// Whole-run CPU time and peak memory from the process Job Object, falling
    /// back to `fallback` (the sum over commands) when the Job Object could not
    /// be made or for quiet callers.
    pub(crate) fn usage(&self, fallback: RunUsage) -> RunUsage {
        let Some(meter) = &self.meter else {
            return fallback;
        };
        let (cpu_ms, peak_memory_bytes) = meter.usage();
        RunUsage {
            cpu_ms: cpu_ms.or(fallback.cpu_ms),
            peak_memory_bytes: peak_memory_bytes.or(fallback.peak_memory_bytes),
        }
    }
}

/// What a run that waits for its turn can find out about its own length.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RunLength {
    /// Nothing more than the last run of the target tells.
    Unknown,
    /// The estimate that the caller has already, when there is one.
    Seconds(Option<f64>),
    /// `phase test-changed` selects its units, every one with `all`.
    OfSelection { all: bool },
    /// What the target starts. Only a `test_cmd` that is `phase test-changed`
    /// tells its length; `all` is that of `phase run test --all`.
    OfTarget { all: bool },
}

/// Who waits for a turn, and how.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TurnOptions {
    pub(crate) target: Target,
    pub(crate) no_wait: bool,
    /// Waits until no other compute run is active and keeps the other compute
    /// seats closed for the whole run (DEC-074).
    pub(crate) alone: bool,
    pub(crate) priority: Option<u8>,
    pub(crate) length: RunLength,
}

/// Waits until `target` may run on this PC. A compute run then lowers the
/// priority of this process and puts it in a whole-run Job Object (without
/// kill-on-close), which its child processes inherit.
///
/// Never call this while holding the state lock: the wait can take long.
pub(crate) fn take_turn(
    ctx: &Ctx,
    repo: &Repo,
    store: &StateStore,
    target: Target,
    no_wait: bool,
    priority: Option<u8>,
) -> Result<Turn, PhaseError> {
    take_turn_with(ctx, repo, store, target, no_wait, false, priority)
}

/// Like [`take_turn`], with `alone` waiting until no other compute run is
/// active and keeping the other compute seats closed for the whole run
/// (DEC-074).
pub(crate) fn take_turn_with(
    ctx: &Ctx,
    repo: &Repo,
    store: &StateStore,
    target: Target,
    no_wait: bool,
    alone: bool,
    priority: Option<u8>,
) -> Result<Turn, PhaseError> {
    let options = TurnOptions {
        target,
        no_wait,
        alone,
        priority,
        length: RunLength::Unknown,
    };
    take_turn_for(ctx, repo, store, &options)
}

/// Like [`take_turn`], for a run that may estimate its own length while it waits.
pub(crate) fn take_turn_for(
    ctx: &Ctx,
    repo: &Repo,
    store: &StateStore,
    options: &TurnOptions,
) -> Result<Turn, PhaseError> {
    let TurnOptions {
        target,
        no_wait,
        alone,
        priority,
        length,
    } = *options;
    let level = priority.unwrap_or(queue::DEFAULT_PRIORITY);
    if ctx.quiet {
        return Ok(Turn {
            waited_ms: 0,
            guard: None,
            alone,
            priority: level,
            met_before: Vec::new(),
            meter: None,
        });
    }
    let (expected_ms, expected_peak_bytes) = last_run_needs(store, target);
    let request = Request {
        target,
        repo_root: repo.root().to_path_buf(),
        expected_ms,
        alone,
        expected_peak_bytes,
    };
    // Without a wait nothing asks for the estimate.
    let estimate = if no_wait {
        None
    } else {
        own_estimate(repo, target, length)
    };
    let guard = wait_for_seat(ctx, &request, no_wait, priority, estimate)?;
    let meter = if target.lane() == queue::Lane::Compute {
        if let Some(warning) = queue::lower_priority() {
            echo_line(ctx, &format!("warning: {warning}"));
        }
        runner::RunMeter::attach_current()
    } else {
        None
    };
    Ok(Turn {
        waited_ms: guard.waited_ms,
        guard: Some(guard),
        alone,
        priority: level,
        met_before: Vec::new(),
        meter,
    })
}

/// How a waiting run estimates its own length.
struct OwnEstimate {
    run: RunEstimate,
    /// The process that `run` starts, when it needs one.
    process: Option<DryRun>,
}

/// The estimate that `length` allows, or `None`. It only informs the queue, so
/// every error counts as no estimate.
fn own_estimate(repo: &Repo, target: Target, length: RunLength) -> Option<OwnEstimate> {
    let all = match length {
        RunLength::Unknown => return None,
        RunLength::Seconds(seconds) => {
            let ms = seconds.and_then(seconds_to_ms)?;
            return Some(OwnEstimate {
                run: Box::new(move || Some(ms)),
                process: None,
            });
        }
        RunLength::OfSelection { all } => all,
        RunLength::OfTarget { all } => {
            if target != Target::Test {
                return None;
            }
            let config = accepted::load_accepted(repo).ok()??;
            all || test_cmd_selection(config.raw.test_cmd.as_deref()?)?
        }
    };
    let process = DryRun::default();
    let own = process.clone();
    let command = dry_run_command(repo.root(), all)?;
    Some(OwnEstimate {
        run: Box::new(move || own.expected_ms(command)),
        process: Some(process),
    })
}

/// Whether the `phase test-changed` that `test_cmd` starts runs every unit.
/// `None` when it starts none.
fn test_cmd_selection(test_cmd: &str) -> Option<bool> {
    let starts = shell::command_starts(test_cmd)?;
    starts
        .iter()
        .filter_map(|start| whole_suite::test_changed_args(start))
        .find(|args| whole_suite::test_changed_runs(args))
        .map(|args| args.contains(&"--all") || args.contains(&"--audit"))
}

/// `phase --json test-changed --dry-run`, which runs no test and never queues.
fn dry_run_command(root: &Path, all: bool) -> Option<Command> {
    let mut command = Command::new(std::env::current_exe().ok()?);
    command
        .arg("--json")
        .arg("--dir")
        .arg(root)
        .args(["test-changed", "--dry-run"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if all {
        command.arg("--all");
    }
    // The run itself does not inherit the variables of an outer run either.
    for var in PHASE_RUN_VARS {
        command.env_remove(var);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Some(command)
}

/// The expected time in the JSON report of `phase test-changed --dry-run`.
fn dry_run_ms(report: &str) -> Option<u64> {
    let report: Value = serde_json::from_str(report).ok()?;
    seconds_to_ms(report["data"]["expected_seconds"].as_f64()?)
}

fn seconds_to_ms(seconds: f64) -> Option<u64> {
    (seconds.is_finite() && seconds >= 0.0).then_some((seconds * 1000.0) as u64)
}

/// The process that estimates a waiting run. The selection reads the process
/// environment, which [`pass_token_to_children`] changes, so it does not run on
/// a thread of this process.
#[derive(Clone, Default)]
struct DryRun(Arc<Mutex<DryRunState>>);

#[derive(Default)]
enum DryRunState {
    #[default]
    NotStarted,
    Started(Child),
    /// The turn came. Nothing starts any more.
    Over,
}

impl DryRun {
    /// Starts `command` and waits for its answer. Only the start reads the
    /// environment of this process, and it happens under the lock, so never
    /// after [`Self::stop`].
    fn expected_ms(&self, mut command: Command) -> Option<u64> {
        let stdout = {
            let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            if matches!(*state, DryRunState::Over) {
                return None;
            }
            let mut child = command.spawn().ok()?;
            let stdout = child.stdout.take();
            *state = DryRunState::Started(child);
            stdout
        };
        let mut report = String::new();
        stdout?.read_to_string(&mut report).ok()?;
        dry_run_ms(&report)
    }

    /// Ends the process, or keeps it from starting.
    fn stop(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let DryRunState::Started(mut child) = std::mem::replace(&mut *state, DryRunState::Over) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Waits in line for the seat of `request`, reports the wait and the
/// neighbours, and hands the token of the seat to later child processes. With
/// `estimate` the queue learns the length of this run while it waits.
fn wait_for_seat(
    ctx: &Ctx,
    request: &Request,
    no_wait: bool,
    priority: Option<u8>,
    estimate: Option<OwnEstimate>,
) -> Result<QueueGuard, PhaseError> {
    let (estimate, dry_run) = match estimate {
        Some(OwnEstimate { run, process }) => (Some(run), process),
        None => (None, None),
    };
    let mut waited = false;
    let mut screen_hint_printed = false;
    let on_event = |event| match event {
        QueueEvent::Started(status)
        | QueueEvent::Moved(status)
        | QueueEvent::StillWaiting(status) => {
            waited = true;
            echo_line(ctx, &wait_line(&status, Utc::now()));
            if !screen_hint_printed
                && status
                    .holder
                    .as_ref()
                    .is_some_and(|holder| holder.target == Target::LiveTest)
            {
                screen_hint_printed = true;
                echo_line(ctx, FREE_SCREEN_HINT);
            }
        }
        QueueEvent::Unavailable(message) => echo_line(ctx, &format!("warning: {message}")),
    };
    let guard = queue::Queue::from_env()
        .with_priority(priority.unwrap_or(queue::DEFAULT_PRIORITY))
        .acquire_with_estimate(request, !no_wait, on_event, estimate);
    // Before the environment changes below.
    if let Some(dry_run) = dry_run {
        dry_run.stop();
    }
    let guard = guard?;
    if waited {
        let time = queue::spoken_duration(guard.waited_ms);
        echo_line(ctx, &format!("Your turn after {time}."));
    }
    let neighbours: Vec<SharedWith> = guard
        .shared_with()
        .into_iter()
        .map(SharedWith::from)
        .collect();
    if let Some(line) = running_beside_line(&neighbours) {
        echo_line(ctx, &line);
    }
    pass_token_to_children(&guard);
    Ok(guard)
}

/// Sets the token in this process's own environment, so that every child gets
/// it: the configured commands, `todo verify` and the test runners alike.
fn pass_token_to_children(guard: &QueueGuard) {
    // SAFETY: only the command line gets here (in-process callers are quiet),
    // on its main thread, and no other thread uses the environment: `run_shell`
    // joins the reader threads of a command before it returns, and after
    // `DryRun::stop` the thread of an estimate only reads a pipe.
    unsafe {
        match guard.child_token() {
            Some(token) => std::env::set_var(queue::QUEUE_TOKEN_ENV, token),
            None => std::env::remove_var(queue::QUEUE_TOKEN_ENV),
        }
    }
}

/// Expected duration and peak memory of `target` from the last run of that
/// target in the journal that did not fail, in a cycle or as a plain run. Only
/// informs the queue, so an unreadable journal counts as no run.
///
/// `phase test-changed` run directly records nothing of its own, so it takes the
/// peak, and no duration, of the last test run that had a selection.
pub fn last_run_needs(store: &StateStore, target: Target) -> (Option<u64>, Option<u64>) {
    let action = match target {
        Target::Test => "run_test",
        Target::Build => "run_build",
        Target::LiveCheck => "run_live_check",
        Target::Baseline => "baseline_record",
        Target::TestChanged => return (None, last_selected_test_peak(store)),
        Target::Probe | Target::LiveTest => return (None, None),
    };
    let Ok(journal) = store.read_journal() else {
        return (None, None);
    };
    let Some(entry) = journal.iter().rev().find(|entry| {
        let same_target = entry.action == action
            || (entry.action == plain_run::ACTION && entry.details["target"] == target.as_str());
        same_target && entry.details["outcome"] != json!(StampOutcome::Fail)
    }) else {
        return (None, None);
    };
    let details = &entry.details;
    // The journal keeps the time of the test stages apart from test_cmd's.
    let stage_seconds: f64 = details["stages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|stage| {
            stage["seconds"]
                .as_f64()
                .filter(|s| s.is_finite() && *s >= 0.0)
        })
        .sum();
    let checks_ms = details["checks_ms"].as_u64().unwrap_or(0);
    let expected_ms = details["duration_ms"].as_u64().map(|command_ms| {
        command_ms
            .saturating_add((stage_seconds * 1000.0) as u64)
            .saturating_add(checks_ms)
    });
    let expected_peak_bytes = details["peak_memory_bytes"].as_u64().filter(|&b| b > 0);
    (expected_ms, expected_peak_bytes)
}

/// Peak memory of the last test run, in a cycle or as a plain run, that did not
/// fail and in which `phase test-changed` picked the tests.
fn last_selected_test_peak(store: &StateStore) -> Option<u64> {
    let journal = store.read_journal().ok()?;
    let entry = journal.iter().rev().find(|entry| {
        let is_test = entry.action == "run_test"
            || (entry.action == plain_run::ACTION
                && entry.details["target"] == Target::Test.as_str());
        is_test
            && entry.details["outcome"] != json!(StampOutcome::Fail)
            && !entry.details["selection"].is_null()
    })?;
    entry.details["peak_memory_bytes"]
        .as_u64()
        .filter(|&b| b > 0)
}

/// The configured `test_cmd`, or the refusal of `phase run test`.
fn test_command<'a>(config: &'a CompiledConfig, state: &CycleState) -> Result<&'a str, PhaseError> {
    if state.phase != PhaseKind::Test {
        return Err(wrong_phase_error("test", PhaseKind::Test, state.phase));
    }
    configured_command(config.raw.test_cmd.as_deref(), "test_cmd")
}

/// The rule of DEC-079 that the running cycle is under, or the refusal of
/// `phase run test` when the configured commands visibly break it. `None` for a
/// cycle without the rule.
fn cycle_test_rule<'a>(
    repo: &Repo,
    config: &CompiledConfig,
    state: &'a CycleState,
) -> Result<Option<&'a TestRule>, PhaseError> {
    let Some(cycle) = state.active_test_rule() else {
        return Ok(None);
    };
    match rule::check_commands(repo.root(), config, Some(cycle))? {
        Some(problem) => Err(rule::run_refusal(&problem)),
        None => Ok(Some(cycle)),
    }
}

/// The one warning of a cycle that an older phase started: it keeps its old
/// rules, but the next one will not start like this (DEC-079). `None` when the
/// next one will, or when phase cannot tell.
fn old_cycle_warning(repo: &Repo, config: &CompiledConfig, state: &CycleState) -> Option<String> {
    if state.active_test_rule().is_some() {
        return None;
    }
    let problem = rule::check_commands(repo.root(), config, None).ok()??;
    Some(format!(
        "warning: this cycle started without the rule about `phase test-changed`, so its old rules hold until it ends; the next `phase start` refuses: {problem}"
    ))
}

/// The configured `build_cmd`, or the refusal of `phase run build`.
fn build_command<'a>(
    repo: &Repo,
    config: &'a CompiledConfig,
    state: &CycleState,
) -> Result<&'a str, PhaseError> {
    if state.phase != PhaseKind::Build {
        return Err(wrong_phase_error("build", PhaseKind::Build, state.phase));
    }
    require_fresh_passing_stamp(
        repo,
        state.test_stamp.as_ref(),
        "test stamp",
        "build",
        &config.raw.clean_ignore,
    )?;
    configured_command(config.raw.build_cmd.as_deref(), "build_cmd")
}

/// The `live_check_cmd`, or the refusal of `phase run live-check`.
fn live_check_command<'a>(
    repo: &Repo,
    config: &'a CompiledConfig,
    state: &CycleState,
) -> Result<&'a str, PhaseError> {
    if state.phase != PhaseKind::LiveTest {
        return Err(wrong_phase_error(
            "live-check",
            PhaseKind::LiveTest,
            state.phase,
        ));
    }
    require_fresh_passing_stamp(
        repo,
        state.build_stamp.as_ref(),
        "build stamp",
        "live-check",
        &config.raw.clean_ignore,
    )?;
    Ok(config.raw.live_check_cmd.trim())
}

pub(super) fn configured_command<'a>(
    value: Option<&'a str>,
    key: &str,
) -> Result<&'a str, PhaseError> {
    value
        .map(str::trim)
        .filter(|cmd| !cmd.is_empty())
        .ok_or_else(|| {
            PhaseError::config_error(format!("{key} is not configured in phase.toml"))
                .with_hint(format!("set {key} in phase.toml and accept it"))
                .with_fix(crate::accepted::ACCEPT_COMMAND)
        })
}

pub(super) fn echo_line(ctx: &Ctx, line: &str) {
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

pub(super) fn run_options(repo: &Repo, ctx: &Ctx) -> RunOptions {
    let echo = ctx.echo();
    RunOptions::new().cwd(repo.root()).echo(echo)
}

fn wrong_phase_error(target: &str, expected: PhaseKind, actual: PhaseKind) -> PhaseError {
    let fix = match actual {
        PhaseKind::Off | PhaseKind::Done => "phase start",
        PhaseKind::Code => "phase advance",
        PhaseKind::Test if expected == PhaseKind::Build => "phase advance",
        PhaseKind::Build if expected == PhaseKind::LiveTest => "phase advance",
        _ => "phase status",
    };
    PhaseError::gate_refused(format!(
        "cannot run `phase run {target}` in phase {actual}; expected {expected}"
    ))
    .with_hint(format!(
        "`phase run {target}` is only allowed in phase {expected}"
    ))
    .with_fix(fix)
}

fn require_fresh_passing_stamp(
    repo: &Repo,
    stamp: Option<&Stamp>,
    label: &str,
    target: &str,
    clean_ignore: &[String],
) -> Result<(), PhaseError> {
    let Some(stamp) = stamp else {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run {target}`: missing {label}"
        ))
        .with_hint(format!(
            "a fresh passing {label} is required before running `phase run {target}`"
        ))
        .with_fix(format!("phase back --reason \"missing {label}\"")));
    };

    if stamp.outcome != StampOutcome::Pass {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run {target}`: {label} did not pass"
        ))
        .with_hint(format!(
            "a fresh passing {label} is required before running `phase run {target}`"
        ))
        .with_fix(format!("phase back --reason \"{label} failed\"")));
    }

    if !repo.is_fresh(&stamp.sha, clean_ignore) {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run {target}`: {label} at {} is stale",
            short_sha(&stamp.sha)
        ))
        .with_hint("code changed since the stamp was recorded")
        .with_fix(format!("phase back --reason \"{label} is stale\"")));
    }

    Ok(())
}

pub(super) fn short_sha(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

/// The paths that a run command changed or created (DEC-033): the paths that
/// are dirty after it and were not dirty before it, minus the `clean_ignore`
/// paths. Sorted and unique.
pub(super) fn changed_by_command(
    before: &[String],
    after: &[String],
    clean_ignore: &[String],
) -> Vec<String> {
    let before: HashSet<&str> = before.iter().map(String::as_str).collect();
    let mut changed: Vec<String> = after
        .iter()
        .filter(|path| !before.contains(path.as_str()) && !is_clean_ignored(path, clean_ignore))
        .cloned()
        .collect();
    changed.sort();
    changed.dedup();
    changed
}

/// Adds the files a run command changed to its report (DEC-033): the
/// `changed_by_command` data field, a line of human text, and `git restore`
/// as the first next step. The stamp is still recorded by the caller. Does
/// nothing when the command changed no file.
fn report_changed_files(
    changed: &[String],
    data: &mut Value,
    human: &mut String,
    next: &mut Vec<String>,
) {
    if changed.is_empty() {
        return;
    }
    data["changed_by_command"] = json!(changed);
    let line = format!(
        "The command changed or created files: {}. The stamp is stale until they are restored or committed.",
        changed.join(", ")
    );
    human.push('\n');
    human.push_str(&line);
    next.insert(0, format!("git restore {}", changed.join(" ")));
}

/// One failed task check of a `phase run test`, together with whether it came
/// from the second try after a timeout in the wave (GitHub #29).
struct CheckFailure {
    failure: VerifyFailure,
    after_timeout: bool,
}

impl CheckFailure {
    fn plain(failure: VerifyFailure) -> Self {
        Self {
            failure,
            after_timeout: false,
        }
    }

    fn after_timeout(failure: VerifyFailure) -> Self {
        Self {
            failure,
            after_timeout: true,
        }
    }

    fn involves_timeout(&self) -> bool {
        self.after_timeout || self.failure.timed_out
    }
}

fn format_check_failure(item: &CheckFailure) -> String {
    let mut parts: Vec<String> = Vec::new();
    if item.after_timeout {
        if item.failure.timed_out {
            parts.push("timed out twice".to_owned());
        } else {
            parts.push("timed out and then failed".to_owned());
            if let Some(code) = item.failure.exit_code {
                parts.push(format!("exit {code}"));
            }
        }
    } else if item.failure.timed_out {
        parts.push("timed out".to_owned());
    } else if let Some(code) = item.failure.exit_code {
        parts.push(format!("exit {code}"));
    }
    let detail = item.failure.last_line.trim();
    if !detail.is_empty() {
        parts.push(detail.to_owned());
    }
    if let Some(log) = item
        .failure
        .log
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("log: {log}"));
    }
    if parts.is_empty() {
        item.failure.task.clone()
    } else {
        format!("{} ({})", item.failure.task, parts.join(", "))
    }
}

/// Task ids of `failed`, in order and without repeats.
fn failed_task_ids(failed: &[CheckFailure]) -> Vec<&str> {
    let mut ids: Vec<&str> = Vec::new();
    for item in failed {
        if !ids.contains(&item.failure.task.as_str()) {
            ids.push(item.failure.task.as_str());
        }
    }
    ids
}

/// One line per failed task check: the task id and what its check printed.
fn failed_checks_summary(failed: &[CheckFailure]) -> String {
    failed
        .iter()
        .map(format_check_failure)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The failed task checks as JSON, for the `deferred_checks` value.
fn failures_json(failed: &[CheckFailure]) -> Value {
    Value::Array(
        failed
            .iter()
            .map(|item| {
                let mut obj = json!({
                    "task": item.failure.task,
                    "exit_code": item.failure.exit_code,
                    "last_line": item.failure.last_line,
                    "timed_out": item.failure.timed_out,
                    "log": item.failure.log,
                });
                if item.after_timeout {
                    obj["retried_after_timeout"] = json!(true);
                }
                obj
            })
            .collect(),
    )
}

/// Adds the failed task checks to the `deferred_checks` value (GitHub #19).
fn with_failed_checks(checks: Value, failed: &[CheckFailure]) -> Value {
    if failed.is_empty() {
        return checks;
    }
    match checks {
        Value::Object(mut map) => {
            map.insert("failed".to_owned(), failures_json(failed));
            Value::Object(map)
        }
        other => json!({ "state": other, "failed": failures_json(failed) }),
    }
}

/// Adds the task checks `test_cmd` covered to the `deferred_checks` value
/// (DEC-071). The plain `"off"` stays as it is when nothing was covered.
fn with_covered_checks(checks: Value, covered: &[String]) -> Value {
    match checks {
        Value::Object(mut map) => {
            map.insert("covered".to_owned(), json!(covered));
            Value::Object(map)
        }
        other if covered.is_empty() => other,
        other => json!({ "state": other, "covered": covered }),
    }
}

/// Hint suffix when a failed check timed out (GitHub #29).
const TIMEOUT_HINT_SUFFIX: &str =
    "; raise verify_timeout_seconds in todo.toml if a slow check needs more time";

/// The error of a `phase run test` that failed because task checks (the retry of
/// given-back tasks or the deferred wave) failed (GitHub #19). `test_note` says
/// how `test_cmd` passed: no check runs after a failed `test_cmd`. TEST stays
/// open.
fn deferred_checks_failure(failed: &[CheckFailure], test_note: &str) -> PhaseError {
    let ids = failed_task_ids(failed);
    let summary = failed_checks_summary(failed);
    let fixes = ids.join(" ");
    let timeout_suffix = if failed.iter().any(CheckFailure::involves_timeout) {
        TIMEOUT_HINT_SUFFIX
    } else {
        ""
    };
    PhaseError::command_failed(format!(
        "deferred task checks failed: {summary}; {test_note}; TEST remains open"
    ))
    .with_hint(format!("{DEFERRED_FAILURE_HINT}{timeout_suffix}"))
    .with_fix(format!("todo show {fixes}"))
    .with_fix("phase run test")
}

/// The outcome of the task checks after a failed `test_cmd`: todo is not
/// called, so no check runs, no task is given back and every check of `pending`
/// stays pending for the next run.
fn checks_not_run(ctx: &Ctx, pending: &[String]) -> DeferredChecksOutcome {
    let human = if pending.is_empty() {
        String::new()
    } else {
        format!(
            "task checks: {} not run, because test_cmd failed; they stay pending for the next run",
            pending.len()
        )
    };
    if !human.is_empty() {
        echo_line(ctx, &human);
    }
    DeferredChecksOutcome {
        value: json!({
            "checked": 0,
            "passed": [],
            "retried": [],
            "given_back": [],
            "without_check": null,
            "not_run": pending,
        }),
        human,
        failures: Vec::new(),
        checks_ms: 0,
        any_ran: false,
    }
}

/// Names the tasks a check step covers, for the progress lines of `phase run test`.
fn scope_phrase(only: Option<&[String]>) -> String {
    match only {
        Some(ids) => {
            let noun = if ids.len() == 1 { "task" } else { "tasks" };
            format!("{} cycle {noun}", ids.len())
        }
        None => "every task".to_owned(),
    }
}

/// Formats the one-line summary printed after `todo verify --wave`.
fn format_deferred_checks_line(
    checked: usize,
    passed: usize,
    given_back: usize,
    without_check: Option<usize>,
) -> String {
    match without_check {
        Some(k) => {
            let noun = if k == 1 { "task" } else { "tasks" };
            format!(
                "deferred checks: {checked} run, {passed} passed, {given_back} given back ({k} scope {noun} with no pending check)"
            )
        }
        None => {
            format!("deferred checks: {checked} run, {passed} passed, {given_back} given back")
        }
    }
}

/// Result of running the given-back retry and the deferred task checks.
struct DeferredChecksOutcome {
    value: Value,
    human: String,
    failures: Vec<CheckFailure>,
    checks_ms: u64,
    /// Whether todo ran at least one check command.
    any_ran: bool,
}

/// Runs the retry of given-back tasks limited to `retry_only`, then the deferred
/// wave limited to `only` (`None` means every task), in that order (DEC-029,
/// DEC-038). `only` leaves out the checks that must not run in this run
/// (DEC-071); when it is empty, the wave is skipped. Any wave failure with
/// `timed_out` gets one second try via `todo verify --retry-given-back --only`
/// right after the wave (GitHub #29). Returns the `deferred_checks` report
/// value, its human lines, the task checks that failed, and the elapsed
/// milliseconds of the retry and wave together. A failed retry does not stop
/// the wave (GitHub #19). A todo that cannot run at all is an error.
fn run_deferred_checks<W>(
    ctx: &Ctx,
    verifier: &W,
    retry_only: Option<&[String]>,
    only: Option<&[String]>,
) -> Result<DeferredChecksOutcome, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    let pending_in_scope = match (only, verifier.inspector()) {
        (Some(ids), Some(todo)) => todo.pending_deferred_checks().ok().map(|pending| {
            ids.iter()
                .filter(|id| pending.iter().any(|p| p.eq_ignore_ascii_case(id)))
                .count()
        }),
        _ => None,
    };

    let checks_start = Instant::now();
    echo_line(
        ctx,
        &format!(
            "Retrying tasks given back by a failed check for {} with `todo verify --retry-given-back`...",
            scope_phrase(retry_only)
        ),
    );
    let mut failures: Vec<CheckFailure> = Vec::new();
    let (retry_checked, retried, retry_line) =
        match verifier.retry_given_back("phase", retry_only)? {
            VerifyWaveOutcome::Ran {
                checked,
                passed,
                failed,
                ..
            } => {
                let line = if checked == 0 {
                    "given-back retry: none".to_owned()
                } else {
                    format!(
                        "given-back retry: {checked} retried, {} passed",
                        passed.len()
                    )
                };
                echo_line(ctx, &line);
                failures.extend(failed.into_iter().map(CheckFailure::plain));
                (checked, passed, line)
            }
            VerifyWaveOutcome::Off => {
                let line = "given-back retry: none".to_owned();
                echo_line(ctx, &line);
                (0, Vec::new(), line)
            }
        };

    let wave = if matches!(only, Some([])) {
        VerifyWaveOutcome::Ran {
            checked: 0,
            passed: Vec::new(),
            failed: Vec::new(),
            given_back: Vec::new(),
        }
    } else {
        echo_line(
            ctx,
            &format!(
                "Running deferred task checks for {} with `todo verify --wave`...",
                scope_phrase(only)
            ),
        );
        verifier.verify_wave("phase", only)?
    };

    let any_ran = retry_checked > 0
        || matches!(&wave, VerifyWaveOutcome::Ran { checked, .. } if *checked > 0);
    let (deferred_checks, deferred_human, checks_ms) = match wave {
        VerifyWaveOutcome::Ran {
            checked,
            mut passed,
            failed,
            mut given_back,
        } => {
            // GitHub #29: a wave check that timed out gets one second try right
            // after the wave; plain failures get no second try.
            let mut timed_out_ids: Vec<String> = Vec::new();
            for item in &failed {
                if item.timed_out && !has_id(&timed_out_ids, &item.task) {
                    timed_out_ids.push(item.task.clone());
                }
            }
            let retry_outcome = if timed_out_ids.is_empty() {
                None
            } else {
                let noun = if timed_out_ids.len() == 1 {
                    "check"
                } else {
                    "checks"
                };
                echo_line(
                    ctx,
                    &format!(
                        "Retrying {} timed-out task {noun} once with `todo verify --retry-given-back` ({})...",
                        timed_out_ids.len(),
                        timed_out_ids.join(", ")
                    ),
                );
                Some(verifier.retry_given_back("phase", Some(&timed_out_ids))?)
            };
            match retry_outcome {
                Some(VerifyWaveOutcome::Ran {
                    passed: retry_passed,
                    failed: retry_failed,
                    ..
                }) => {
                    for id in &retry_passed {
                        if !has_id(&passed, id) {
                            passed.push(id.clone());
                        }
                        given_back.retain(|g| !g.eq_ignore_ascii_case(id));
                    }
                    for item in failed {
                        if !item.timed_out {
                            failures.push(CheckFailure::plain(item));
                        } else if has_id(&retry_passed, &item.task) {
                            // Passed on the second try: counts as passed, not a failure.
                        } else if let Some(second) = retry_failed
                            .iter()
                            .find(|f| f.task.eq_ignore_ascii_case(&item.task))
                        {
                            failures.push(CheckFailure::after_timeout(second.clone()));
                        } else {
                            failures.push(CheckFailure::plain(item));
                        }
                    }
                }
                Some(VerifyWaveOutcome::Off) | None => {
                    failures.extend(failed.into_iter().map(CheckFailure::plain));
                }
            }

            let checks_ms = u64::try_from(checks_start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let without_check = match (only, pending_in_scope) {
                (Some(ids), Some(pending)) => {
                    let with_check = pending.max(checked);
                    Some(ids.len().saturating_sub(with_check))
                }
                _ => None,
            };
            let wave_line =
                format_deferred_checks_line(checked, passed.len(), given_back.len(), without_check);
            echo_line(ctx, &wave_line);
            let total_checked = retry_checked.saturating_add(checked);
            let time_line = format!(
                "task checks: {total_checked} run in {}",
                format_duration(checks_ms)
            );
            echo_line(ctx, &time_line);
            (
                json!({
                    "checked": checked,
                    "passed": passed,
                    "retried": retried,
                    "given_back": given_back,
                    "without_check": without_check,
                }),
                format!("{retry_line}\n{wave_line}\n{time_line}"),
                checks_ms,
            )
        }
        VerifyWaveOutcome::Off => {
            let checks_ms = u64::try_from(checks_start.elapsed().as_millis()).unwrap_or(u64::MAX);
            echo_line(ctx, "deferred checks: off");
            (
                json!("off"),
                "deferred task checks are off in todo.toml".to_owned(),
                checks_ms,
            )
        }
    };
    let deferred_checks = with_failed_checks(deferred_checks, &failures);
    Ok(DeferredChecksOutcome {
        value: deferred_checks,
        human: deferred_human,
        failures,
        checks_ms,
        any_ran,
    })
}

/// Most step names a rerun warning lists before it says `and N more` (T-167).
const MAX_WARNED_STEP_NAMES: usize = 10;

/// Milliseconds in a minute, for the duration warnings (T-167).
const MS_PER_MINUTE: u64 = 60_000;

/// The warnings about one `phase run test` that repeats work or runs slowly
/// (T-167): a rerun that repeats steps which passed in the failed run before it,
/// a run much slower than the run before, and a run longer than
/// `max_test_minutes`. `previous` is the test run before this one, `steps` the
/// step results of this run and `duration_ms` how long its command ran. The
/// warnings only inform: they never change the outcome.
pub fn run_warnings(
    previous: Option<&RunRecord>,
    steps: &[StepResult],
    duration_ms: u64,
    max_test_minutes: Option<f64>,
) -> Vec<String> {
    [
        rerun_warning(previous, steps),
        slower_warning(previous, duration_ms),
        max_minutes_warning(duration_ms, max_test_minutes),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Formats seconds as minutes with two decimals, such as `1.50`.
fn minutes(seconds: f64) -> String {
    format!("{:.2}", seconds / 60.0)
}

/// A rerun after a failed run warns about the steps that repeat a pass: every
/// step reported `ok` or `failed` now that was `ok` in that run. Skipped steps
/// do not count. The warning names at most [`MAX_WARNED_STEP_NAMES`] steps.
fn rerun_warning(previous: Option<&RunRecord>, steps: &[StepResult]) -> Option<String> {
    let previous = previous.filter(|run| run.outcome == StampOutcome::Fail)?;
    let passed_before: HashSet<&str> = previous
        .steps
        .iter()
        .filter(|step| step.status == StepStatus::Ok)
        .map(|step| step.name.as_str())
        .collect();
    let repeated: Vec<&StepResult> = steps
        .iter()
        .filter(|step| {
            step.status != StepStatus::Skipped && passed_before.contains(step.name.as_str())
        })
        .collect();
    if repeated.is_empty() {
        return None;
    }

    let seconds: f64 = repeated.iter().map(|step| step.seconds).sum();
    let names: Vec<&str> = repeated
        .iter()
        .take(MAX_WARNED_STEP_NAMES)
        .map(|step| step.name.as_str())
        .collect();
    let mut list = names.join(", ");
    let more = repeated.len().saturating_sub(MAX_WARNED_STEP_NAMES);
    if more > 0 {
        list = format!("{list} and {more} more");
    }
    let noun = if repeated.len() == 1 { "step" } else { "steps" };
    Some(format!(
        "warning: this rerun repeated {} {noun} that passed before ({} min): {list}. test_cmd can skip them with PHASE_RERUN_STEPS and PHASE_CHANGED_SINCE.",
        repeated.len(),
        minutes(seconds)
    ))
}

/// A run that took more than 20% and at least one minute longer than the run
/// before warns with both times (T-167).
fn slower_warning(previous: Option<&RunRecord>, duration_ms: u64) -> Option<String> {
    let before = previous?.duration_ms;
    let at_least_a_minute_longer = duration_ms >= before.saturating_add(MS_PER_MINUTE);
    // More than 20% longer, in integers: duration > 6/5 of before.
    let more_than_a_fifth_longer = u128::from(duration_ms) * 5 > u128::from(before) * 6;
    (at_least_a_minute_longer && more_than_a_fifth_longer).then(|| {
        format!(
            "warning: this run took {} min, the run before took {} min",
            minutes(duration_ms as f64 / 1000.0),
            minutes(before as f64 / 1000.0)
        )
    })
}

/// A run longer than `max_test_minutes` warns with its time and the limit (T-167).
fn max_minutes_warning(duration_ms: u64, max_test_minutes: Option<f64>) -> Option<String> {
    let max = max_test_minutes?;
    (duration_ms as f64 > max * MS_PER_MINUTE as f64).then(|| {
        format!(
            "warning: this run took {} min, more than max_test_minutes ({max})",
            minutes(duration_ms as f64 / 1000.0)
        )
    })
}

/// Most characters of the joined changed-file list that go into an environment
/// variable (T-168). A longer list is not set; its file still lists every path.
const MAX_CHANGED_ENV_CHARS: usize = 8000;

/// The file and environment variables of one changed-file list that `test_cmd`
/// receives (T-168).
struct ChangedListVars {
    /// File name under `<phase_dir>/run/`.
    file: &'static str,
    /// Variable holding the path of the file.
    path_var: &'static str,
    /// Variable holding the paths joined by single spaces.
    list_var: &'static str,
    /// Variable set to `1` when the joined list was too long for `list_var`.
    truncated_var: &'static str,
}

/// The files changed in the cycle, since its start commit (T-168).
const CYCLE_CHANGED: ChangedListVars = ChangedListVars {
    file: "changed-files.txt",
    path_var: "PHASE_CHANGED_FILES_PATH",
    list_var: "PHASE_CHANGED_FILES",
    truncated_var: "PHASE_CHANGED_FILES_TRUNCATED",
};

/// The files changed since the last test run (T-168).
const SINCE_LAST_RUN_CHANGED: ChangedListVars = ChangedListVars {
    file: "changed-since-last-run.txt",
    path_var: "PHASE_CHANGED_SINCE_LAST_RUN_PATH",
    list_var: "PHASE_CHANGED_SINCE_LAST_RUN",
    truncated_var: "PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED",
};

/// The two changed-file lists of one `phase run test` (T-168).
pub(super) struct ChangedFiles {
    /// The files changed since the cycle's start commit.
    cycle: Vec<String>,
    /// The files changed since the last test run, or `cycle` when there is none.
    since_last_run: Vec<String>,
}

/// The value of a changed-file environment variable (T-168): `paths` joined by
/// single spaces, or empty when that text is longer than 8000 characters. The
/// flag is true in that second case.
pub fn changed_list_env(paths: &[String]) -> (String, bool) {
    let joined = paths.join(" ");
    if joined.chars().count() <= MAX_CHANGED_ENV_CHARS {
        (joined, false)
    } else {
        (String::new(), true)
    }
}

/// Drops the `clean_ignore` paths from a changed-file list (T-168).
fn without_clean_ignored(paths: Vec<String>, clean_ignore: &[String]) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| !is_clean_ignored(path, clean_ignore))
        .collect()
}

/// The cycle's changed files and the files changed since the last test run,
/// without the `clean_ignore` paths (T-168). `None` when the state has no
/// `start_sha` (a state from an older phase), and then no variable is set. A git
/// error refuses the run, so `test_cmd` never receives a wrong list.
fn changed_files_for_run(
    repo: &Repo,
    state: &CycleState,
    last_run: Option<&RunRecord>,
    clean_ignore: &[String],
) -> Result<Option<ChangedFiles>, PhaseError> {
    let Some(start) = state.start_sha.as_deref() else {
        return Ok(None);
    };
    let cycle = without_clean_ignored(repo.changed_paths(start)?, clean_ignore);
    let since_last_run = match last_run {
        Some(last) => without_clean_ignored(repo.changed_paths(&last.sha)?, clean_ignore),
        None => cycle.clone(),
    };
    Ok(Some(ChangedFiles {
        cycle,
        since_last_run,
    }))
}

/// Writes one changed-file list to `<run_dir>/<vars.file>`, one path per line,
/// and adds its variables to `options` (T-168).
fn changed_list_options(
    options: RunOptions,
    run_dir: &Path,
    vars: &ChangedListVars,
    paths: &[String],
) -> Result<RunOptions, PhaseError> {
    let path = run_dir.join(vars.file);
    let mut content = String::new();
    for changed in paths {
        content.push_str(changed);
        content.push('\n');
    }
    write_atomic_str(&path, &content)?;

    let (text, truncated) = changed_list_env(paths);
    let mut options = options
        .env(vars.path_var, path.as_os_str())
        .env(vars.list_var, text);
    if truncated {
        options = options.env(vars.truncated_var, "1");
    }
    Ok(options)
}

/// Variable with the path of the file that lists the pending task checks of the
/// run, one JSON object per line (DEC-071).
const TASK_CHECKS_PATH_VAR: &str = "PHASE_TASK_CHECKS_PATH";

/// Variable with the path of the file where `test_cmd` appends the IDs of the
/// tasks whose check it covered, one per line (DEC-071).
const COVERED_CHECKS_PATH_VAR: &str = "PHASE_COVERED_CHECKS_PATH";

/// True when `ids` holds `id`, ignoring case.
fn has_id(ids: &[String], id: &str) -> bool {
    ids.iter().any(|known| known.eq_ignore_ascii_case(id))
}

/// The entries of `ids` that are not in `excluded`.
fn without_ids(ids: &[String], excluded: &[String]) -> Vec<String> {
    ids.iter()
        .filter(|id| !has_id(excluded, id))
        .cloned()
        .collect()
}

/// The pending checks of one `phase run test` and the file in which `test_cmd`
/// reports the ones it covered (DEC-071).
pub(super) struct CheckReport {
    /// The IDs of the tasks in scope with a pending check.
    pending: Vec<String>,
    /// The report file.
    path: PathBuf,
}

impl CheckReport {
    /// Writes the list of `checks` and an empty report file to `run_dir`, both
    /// new for this run, and adds their paths to `options`.
    pub(super) fn create(
        run_dir: &Path,
        checks: &[PendingCheck],
        options: RunOptions,
    ) -> Result<(Self, RunOptions), PhaseError> {
        let mut list = String::new();
        for check in checks {
            list.push_str(&json!(check).to_string());
            list.push('\n');
        }
        let list_path = run_dir.join("task-checks.jsonl");
        write_atomic_str(&list_path, &list)?;
        let path = run_dir.join("covered-checks.txt");
        write_atomic_str(&path, "")?;
        let options = options
            .env(TASK_CHECKS_PATH_VAR, list_path.as_os_str())
            .env(COVERED_CHECKS_PATH_VAR, path.as_os_str());
        let pending = checks.iter().map(|check| check.task.clone()).collect();
        Ok((Self { pending, path }, options))
    }

    /// The reported IDs that are pending in this run, and the unknown ones. A
    /// missing or unreadable report covers nothing.
    fn read(&self) -> (Vec<String>, Vec<String>) {
        // Windows PowerShell 5.1 appends UTF-16 with `>>`. IDs are ASCII, so
        // dropping its zero and byte-order-mark bytes leaves the plain text.
        let bytes: Vec<u8> = std::fs::read(&self.path)
            .unwrap_or_default()
            .into_iter()
            .filter(|byte| !matches!(byte, 0 | 0xFE | 0xFF))
            .collect();
        let text = String::from_utf8_lossy(&bytes);
        let (mut known, mut unknown): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        for line in text.lines() {
            let id = line.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
            if id.is_empty() {
                continue;
            }
            let pending = self.pending.iter().find(|p| p.eq_ignore_ascii_case(id));
            let (list, id) = match pending {
                Some(task) => (&mut known, task.as_str()),
                None => (&mut unknown, id),
            };
            if !has_id(list, id) {
                list.push(id.to_owned());
            }
        }
        (known, unknown)
    }
}

/// How `test_cmd` ended, as far as its covered-checks report is concerned.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TestResult {
    /// It exited 0.
    Passed,
    /// It failed, but an accepted baseline excuses every failed step.
    Excused,
    /// It failed, but every failed step that no baseline excuses passed in the
    /// repeat of failed steps (DEC-101).
    PassedAlone,
    /// It failed.
    Failed,
}

/// What `phase run test` does with the covered-checks report (DEC-071).
#[derive(Default)]
struct Coverage {
    /// The checks marked as verified; they do not run.
    covered: Vec<String>,
    /// The human line about the report; `None` without a reported check or
    /// after a failed `test_cmd`.
    line: Option<String>,
    /// Warnings for the report of the run.
    warnings: Vec<String>,
}

/// Marks the checks that `test_cmd` reported, as [`CheckReport::read`] gives
/// them, as verified, when every step passed (directly or alone) and HEAD is
/// still the commit the run started on (DEC-071). When todo cannot mark them,
/// they run like the others. `pending` is the number of pending checks.
fn apply_coverage<W>(
    (reported, unknown): (Vec<String>, Vec<String>),
    pending: usize,
    result: TestResult,
    head_changed: bool,
    cmd: &str,
    sha: &str,
    verifier: &W,
) -> Coverage
where
    W: WaveVerifier + ?Sized,
{
    let mut coverage = Coverage::default();
    if !unknown.is_empty() {
        coverage.warnings.push(format!(
            "warning: test_cmd reported covered task checks that are not pending in this run; ignored: {}",
            unknown.join(", ")
        ));
    }
    if pending == 0 || result == TestResult::Failed {
        return coverage;
    }
    let line = if head_changed && !reported.is_empty() {
        "task checks: HEAD changed during the run, so none counts as covered by test_cmd".to_owned()
    } else {
        match result {
            TestResult::Passed | TestResult::PassedAlone => {
                if !reported.is_empty() {
                    let cmd = cmd.split_whitespace().collect::<Vec<_>>().join(" ");
                    let note = format!("covered by test_cmd `{cmd}`, which passed on commit {sha}");
                    match verifier.mark_verified("phase", &reported, &note) {
                        Ok(marked) => {
                            coverage.covered = reported
                                .into_iter()
                                .filter(|id| has_id(&marked, id))
                                .collect();
                        }
                        Err(err) => coverage.warnings.push(format!(
                            "warning: todo could not mark the covered task checks, so they run: {err}"
                        )),
                    }
                }
                format!(
                    "task checks: {} covered by this run, {} to run",
                    coverage.covered.len(),
                    pending.saturating_sub(coverage.covered.len())
                )
            }
            TestResult::Excused if !reported.is_empty() => {
                "task checks: test_cmd passed only with its accepted baseline, so none counts as covered"
                    .to_owned()
            }
            TestResult::Excused => {
                format!("task checks: 0 covered by this run, {pending} to run")
            }
            // Returned above: no check runs after a failed test_cmd.
            TestResult::Failed => return coverage,
        }
    };
    coverage.line = Some(line);
    coverage
}

/// Every variable `phase run test` may give test_cmd or a test stage.
const PHASE_RUN_VARS: [&str; 15] = [
    TEST_ALL_VAR,
    SELECTION_PATH_VAR,
    TASK_CHECKS_PATH_VAR,
    COVERED_CHECKS_PATH_VAR,
    RETRY_ALONE_VAR,
    RUN_STARTED_AT_VAR,
    "PHASE_STAGE",
    "PHASE_RERUN_STEPS",
    "PHASE_CHANGED_SINCE",
    "PHASE_CHANGED_FILES",
    "PHASE_CHANGED_FILES_PATH",
    "PHASE_CHANGED_FILES_TRUNCATED",
    "PHASE_CHANGED_SINCE_LAST_RUN",
    "PHASE_CHANGED_SINCE_LAST_RUN_PATH",
    "PHASE_CHANGED_SINCE_LAST_RUN_TRUNCATED",
];

/// Most non-empty lines kept in `output_tail` for a failed run (T-290).
const MAX_OUTPUT_TAIL_LINES: usize = 30;

/// Most characters kept in `output_tail` for a failed run (T-290).
const MAX_OUTPUT_TAIL_CHARS: usize = 3000;

/// Builds the `output_tail` stored in the journal for a failed run (T-290):
/// the last 30 non-empty lines, at most 3000 characters cut at the front, with
/// ANSI colour and escape codes stripped.
///
/// When only one stream has output (including `live_check_cmd`, whose stdout
/// and stderr are captured together in order into `stdout`), that stream is
/// tailed directly. When both `stdout` and `stderr` were captured apart and
/// both have output, the end of each is kept under a line that names it
/// (`stdout:` and `stderr:`). Returns `None` when there is no non-empty
/// output.
///
/// The journal lies in the git common dir and is never pushed. Command output
/// can hold private data (secrets, tokens, local paths) and must not be copied
/// elsewhere.
pub fn output_tail(stdout: &str, stderr: &str) -> Option<String> {
    let out_lines = clean_non_empty_lines(stdout);
    let err_lines = clean_non_empty_lines(stderr);

    match (out_lines.is_empty(), err_lines.is_empty()) {
        (true, true) => None,
        (false, true) => Some(tail_single(
            &out_lines,
            MAX_OUTPUT_TAIL_LINES,
            MAX_OUTPUT_TAIL_CHARS,
        )),
        (true, false) => Some(tail_single(
            &err_lines,
            MAX_OUTPUT_TAIL_LINES,
            MAX_OUTPUT_TAIL_CHARS,
        )),
        (false, false) => Some(tail_both(&out_lines, &err_lines)),
    }
}

/// Strips ANSI escape sequences and returns the non-empty lines.
fn clean_non_empty_lines(text: &str) -> Vec<String> {
    let stripped = strip_ansi(text);
    stripped
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .collect()
}

/// Strips ANSI escape sequences (CSI, OSC and two-byte ESC sequences) from
/// `text`, leaving plain text behind.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            // CSI: ESC [ <params/intermediates>* <final 0x40..=0x7e>
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if matches!(next, '\x40'..='\x7e') {
                        break;
                    }
                }
            }
            // OSC: ESC ] ... (BEL | ESC \)
            Some(']') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            // Character set designation: ESC ( X, ESC ) X, etc.
            Some('(' | ')' | '*' | '+') => {
                chars.next();
                chars.next();
            }
            // Other two-byte ESC sequence.
            Some('\x20'..='\x7e') => {
                chars.next();
            }
            _ => {}
        }
    }
    out
}

/// Keeps the last `max_lines` of `lines`, joined with `\n`, cut at the front
/// to at most `max_chars` characters.
fn tail_single(lines: &[String], max_lines: usize, max_chars: usize) -> String {
    let start = lines.len().saturating_sub(max_lines);
    let joined = lines.get(start..).unwrap_or_default().join("\n");
    tail_chars(&joined, max_chars).to_owned()
}

/// Keeps the end of both `out_lines` and `err_lines`, each under a header line
/// (`stdout:` / `stderr:`), staying within [`MAX_OUTPUT_TAIL_LINES`] lines and
/// [`MAX_OUTPUT_TAIL_CHARS`] characters total.
fn tail_both(out_lines: &[String], err_lines: &[String]) -> String {
    const OUT_HEADER: &str = "stdout:\n";
    const ERR_HEADER: &str = "\nstderr:\n";
    const HEADER_LINES: usize = 2;

    let line_budget = MAX_OUTPUT_TAIL_LINES.saturating_sub(HEADER_LINES);
    let half_lines = line_budget / 2;
    let other_half_lines = line_budget - half_lines;
    let take_out = out_lines
        .len()
        .min(half_lines + other_half_lines.saturating_sub(err_lines.len()));
    let take_err = err_lines.len().min(line_budget.saturating_sub(take_out));

    let out_start = out_lines.len().saturating_sub(take_out);
    let err_start = err_lines.len().saturating_sub(take_err);
    let out_joined = out_lines.get(out_start..).unwrap_or_default().join("\n");
    let err_joined = err_lines.get(err_start..).unwrap_or_default().join("\n");

    let char_budget = MAX_OUTPUT_TAIL_CHARS.saturating_sub(OUT_HEADER.len() + ERR_HEADER.len());
    let out_chars = out_joined.chars().count();
    let err_chars = err_joined.chars().count();
    let (out_slice, err_slice) = if out_chars + err_chars <= char_budget {
        (out_joined.as_str(), err_joined.as_str())
    } else {
        let half_chars = char_budget / 2;
        let other_half_chars = char_budget - half_chars;
        let out_budget = out_chars.min(half_chars + other_half_chars.saturating_sub(err_chars));
        let err_budget = err_chars.min(char_budget.saturating_sub(out_budget));
        (
            tail_chars(&out_joined, out_budget),
            tail_chars(&err_joined, err_budget),
        )
    };

    format!("{OUT_HEADER}{out_slice}{ERR_HEADER}{err_slice}")
}

/// Returns the suffix of `text` containing at most `max_chars` characters,
/// cutting at the front on a UTF-8 character boundary.
fn tail_chars(text: &str, max_chars: usize) -> &str {
    let total = text.chars().count();
    if total <= max_chars {
        return text;
    }
    let skip = total - max_chars;
    match text.char_indices().nth(skip) {
        Some((idx, _)) => text.get(idx..).unwrap_or_default(),
        None => "",
    }
}

/// The CPU time and peak memory of one run, added up over its commands. A value
/// is `None` when any part of the run could not be measured, so a recorded value
/// is never too small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunUsage {
    /// CPU time (user plus kernel) of all commands together.
    pub cpu_ms: Option<u64>,
    /// The largest peak of the commands, which run one after another.
    pub peak_memory_bytes: Option<u64>,
}

impl RunUsage {
    /// The usage of a part of the run that phase cannot measure.
    pub const UNKNOWN: Self = Self {
        cpu_ms: None,
        peak_memory_bytes: None,
    };

    /// The usage of one command.
    pub fn of(outcome: &RunOutcome) -> Self {
        Self {
            cpu_ms: outcome.cpu_ms,
            peak_memory_bytes: outcome.peak_memory_bytes,
        }
    }

    /// This usage plus the one of a command that ran before or after it.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        Self {
            cpu_ms: self
                .cpu_ms
                .zip(other.cpu_ms)
                .map(|(a, b)| a.saturating_add(b)),
            peak_memory_bytes: self
                .peak_memory_bytes
                .zip(other.peak_memory_bytes)
                .map(|(a, b)| a.max(b)),
        }
    }

    /// Adds the known values to the JSON object `target`.
    pub(crate) fn add_to(self, target: &mut Value) {
        if let Some(cpu_ms) = self.cpu_ms {
            target["cpu_ms"] = json!(cpu_ms);
        }
        if let Some(bytes) = self.peak_memory_bytes {
            target["peak_memory_bytes"] = json!(bytes);
        }
    }
}

/// The result of one `[[test_stages]]` command (DEC-064).
pub(super) struct StageRun {
    /// The stage's name.
    pub(super) name: String,
    /// The command the stage ran.
    pub(super) cmd: String,
    /// The command's exit code.
    pub(super) exit_code: i32,
    /// How long the command ran.
    pub(super) duration_ms: u64,
    /// The CPU time and peak memory of the command.
    pub(super) usage: RunUsage,
    /// The PHASE-STEP lines the command printed.
    pub(super) steps: Vec<StepResult>,
    /// Tail of the output when the stage failed (T-290).
    pub(super) output_tail: Option<String>,
}

impl StageRun {
    pub(super) fn passed(&self) -> bool {
        self.exit_code == 0
    }

    /// The `stage <name>: passed|failed in <duration>` line.
    pub(super) fn line(&self) -> String {
        format!(
            "stage {}: {} in {}",
            self.name,
            if self.passed() { "passed" } else { "failed" },
            format_duration(self.duration_ms)
        )
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "cmd": self.cmd,
            "passed": self.passed(),
            "exit_code": self.exit_code,
            "seconds": self.duration_ms as f64 / 1000.0,
        })
    }
}

/// A duration for the stage lines: `12.3 s` under a minute, else `4 min 05 s`.
pub(super) fn format_duration(duration_ms: u64) -> String {
    if duration_ms < MS_PER_MINUTE {
        format!("{:.1} s", duration_ms as f64 / 1000.0)
    } else {
        let seconds = duration_ms / 1000;
        format!("{} min {:02} s", seconds / 60, seconds % 60)
    }
}

/// Adds `more` to the steps of a run, as [`steps::parse_steps`] does within one
/// command: a name reported again keeps its last result at the position where
/// it was first reported.
pub(super) fn merge_steps(steps: &mut Vec<StepResult>, more: Vec<StepResult>) {
    for step in more {
        if let Some(known) = steps.iter_mut().find(|known| known.name == step.name) {
            known.status = step.status;
            known.seconds = step.seconds;
        } else {
            steps.push(step);
        }
    }
}

/// Runs the `[[test_stages]]` in order with `options` plus `PHASE_STAGE`
/// (DEC-064), printing a line before each stage starts and one when it ends.
/// Stops after the first stage that fails; that stage is the last of the
/// returned runs.
pub(super) fn run_stages(
    stages: &[TestStage],
    options: &RunOptions,
    ctx: &Ctx,
) -> Result<Vec<StageRun>, PhaseError> {
    let mut runs: Vec<StageRun> = Vec::new();
    for stage in stages {
        let cmd = stage.cmd.trim();
        echo_line(ctx, &format!("Running test stage `{}`: {cmd}", stage.name));
        let stage_options = options.clone().env("PHASE_STAGE", &stage.name);
        let outcome = runner::run_shell(cmd, &stage_options)?;
        let run = StageRun {
            name: stage.name.clone(),
            cmd: cmd.to_owned(),
            exit_code: outcome.exit_code,
            duration_ms: outcome.duration_ms,
            usage: RunUsage::of(&outcome),
            steps: steps::parse_steps(&outcome.stdout, &outcome.stderr),
            output_tail: (!outcome.success())
                .then(|| output_tail(&outcome.stdout, &outcome.stderr))
                .flatten(),
        };
        echo_line(ctx, &run.line());
        let passed = run.passed();
        runs.push(run);
        if !passed {
            break;
        }
    }
    Ok(runs)
}

/// Shared context for running tests in a cycle or as a plain run.
pub(super) struct TestRunContext<'a> {
    pub(super) repo: &'a Repo,
    pub(super) config: &'a CompiledConfig,
    pub(super) store: &'a StateStore,
    pub(super) state: &'a CycleState,
    pub(super) ctx: &'a Ctx,
}

/// Records a `phase run test` that a failing test stage stopped (DEC-064) as a
/// failed run, as a failing `test_cmd` is recorded, and returns its error. The
/// given-back retry, the deferred checks and `test_cmd` did not run.
#[allow(clippy::too_many_arguments)]
fn stage_failure(
    run_ctx: &TestRunContext<'_>,
    test_cmd: &str,
    runs: &[StageRun],
    changed: &[String],
    selection: Option<TestSelection>,
    turn: &Turn,
    permit: Option<&Permit>,
) -> Result<PhaseError, PhaseError> {
    let TestRunContext {
        repo,
        config,
        store,
        state,
        ctx,
    } = *run_ctx;
    let Some(failed) = runs.last() else {
        return Ok(PhaseError::command_failed(
            "a test stage failed; TEST remains open",
        ));
    };
    let mut steps: Vec<StepResult> = Vec::new();
    for run in runs {
        merge_steps(&mut steps, run.steps.clone());
    }
    let duration_ms: u64 = runs.iter().map(|run| run.duration_ms).sum();
    let sha = repo.head_sha()?;
    let at = Utc::now().to_rfc3339();
    let warnings = run_warnings(
        state.runs.test.as_ref(),
        &steps,
        duration_ms,
        config.max_test_minutes(),
    );
    let record = RunRecord {
        sha: sha.clone(),
        at,
        duration_ms,
        exit_code: failed.exit_code,
        outcome: StampOutcome::Fail,
        steps: steps.clone(),
        selection: selection.clone(),
    };
    let fallback_usage = runs
        .iter()
        .map(|run| run.usage)
        .reduce(RunUsage::and)
        .unwrap_or(RunUsage::UNKNOWN);
    let usage = turn.usage(fallback_usage);
    let shared_with = turn.shared_with();
    let mut details = json!({
        "sha": sha,
        "command": test_cmd,
        "exit_code": failed.exit_code,
        "outcome": StampOutcome::Fail,
        "duration_ms": duration_ms,
        "checks_ms": 0,
        "waited_ms": turn.waited_ms,
        "stages": runs.iter().map(StageRun::to_json).collect::<Vec<_>>(),
        "failed_stage": failed.name,
        "passed_only_alone": [],
        "deferred_checks": "not run",
        "steps": steps,
        "warnings": warnings,
        "shared_with": shared_with,
    });
    if let Some(permit) = permit {
        details["all"] = json!(true);
        details["reason"] = json!(permit.reason);
    }
    if !changed.is_empty() {
        details["changed_by_command"] = json!(changed);
    }
    usage.add_to(&mut details);
    turn.add_priority(&mut details);
    if let Some(tail) = &failed.output_tail {
        details["output_tail"] = json!(tail);
    }
    if let Some(selection) = &selection {
        details["selection"] = json!(selection);
    }
    let actor = permit.map_or("orchestrator", |permit| permit.actor);
    let entry = JournalEntry::new(actor, "run_test", details);
    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.runs.record_test(record);
        Ok(())
    })?;

    // A failed run returns an error and no report, so these go to the terminal.
    for warning in &warnings {
        echo_line(ctx, warning);
    }
    if !changed.is_empty() {
        echo_line(
            ctx,
            &format!(
                "The test stages changed or created files: {}.",
                changed.join(", ")
            ),
        );
    }

    let error = PhaseError::command_failed(format!(
        "test stage `{}` failed with exit code {}; the deferred checks and test_cmd did not run; TEST remains open",
        failed.name, failed.exit_code
    ))
    .with_hint(format!(
        "fix what stage `{}` (`{}`) reports, then run `phase run test` again; it starts again with the first stage",
        failed.name, failed.cmd
    ))
    .with_fix("phase run test");
    Ok(attach_shared_failure_hint(error, &shared_with))
}

/// The options of test_cmd and the test stages, with the variables about the run
/// before (`last_run`) and the changed files, and those files. When `all` is
/// true, [`TEST_ALL_VAR`] is set to `"1"` so `phase test-changed` selects every
/// unit.
pub(super) fn test_options(
    run_ctx: &TestRunContext<'_>,
    last_run: Option<&RunRecord>,
    all: bool,
) -> Result<(RunOptions, Option<ChangedFiles>), PhaseError> {
    let TestRunContext {
        repo,
        config,
        store,
        state,
        ctx,
    } = *run_ctx;
    // A phase run inside another phase run (the phase repo's own tests) must
    // not inherit the outer run's variables: only the ones set below apply.
    let mut options = PHASE_RUN_VARS
        .iter()
        .fold(run_options(repo, ctx), |options, var| options.unset(*var));
    if all {
        options = options.env(TEST_ALL_VAR, "1");
    }
    let rerun_steps = last_run
        .map(|last| last.steps.failed_names().join(","))
        .unwrap_or_default();
    if let Some(last) = last_run {
        options = options.env("PHASE_CHANGED_SINCE", &last.sha);
    }
    options = options.env("PHASE_RERUN_STEPS", rerun_steps);

    // T-168: test_cmd receives the changed files, so it need not compute them.
    let changed_files = changed_files_for_run(repo, state, last_run, config.clean_ignore())?;
    if let Some(files) = &changed_files {
        options = changed_files_options(options, store, files)?;
    }
    Ok((options, changed_files))
}

/// Writes both changed-file lists to the run folder and adds their variables to
/// `options` (T-168).
pub(super) fn changed_files_options(
    options: RunOptions,
    store: &StateStore,
    files: &ChangedFiles,
) -> Result<RunOptions, PhaseError> {
    let run_dir = store.phase_dir().join("run");
    let options = changed_list_options(options, &run_dir, &CYCLE_CHANGED, &files.cycle)?;
    changed_list_options(
        options,
        &run_dir,
        &SINCE_LAST_RUN_CHANGED,
        &files.since_last_run,
    )
}

fn run_test<W>(
    run_ctx: &TestRunContext<'_>,
    verifier: &W,
    mut turn: Turn,
    permit: Option<&Permit>,
) -> Result<Report, PhaseError>
where
    W: WaveVerifier + ?Sized,
{
    let TestRunContext {
        repo,
        config,
        store,
        state,
        ctx,
    } = *run_ctx;
    let started_at = crate::select::store::timestamp_now();
    let cmd = test_command(config, state)?;
    let test_rule = cycle_test_rule(repo, config, state)?;

    let all = permit.is_some();
    let (options, changed_files) = test_options(run_ctx, state.runs.test.as_ref(), all)?;

    // DEC-038: `phase run test` checks only the cycle's tasks unless
    // deferred_checks = "all", which checks every task (`None`).
    let scope = match config.deferred_checks() {
        DeferredChecks::Cycle => Some(match verifier.inspector() {
            Some(todo) => cycle_check_ids(state, todo),
            None => state.cycle_task_ids(),
        }),
        DeferredChecks::All => None,
    };

    // DEC-071: the stages and test_cmd get the pending checks of this run and
    // an empty file to report the covered ones. An unreadable todo lists none.
    let mut checks = match scope.as_deref() {
        Some([]) => Vec::new(),
        _ => verifier.pending_checks().unwrap_or_default(),
    };
    if let Some(ids) = &scope {
        checks.retain(|check| has_id(ids, &check.task));
    }
    let run_dir = store.phase_dir().join("run");
    let (check_report, options) = CheckReport::create(&run_dir, &checks, options)?;
    let selection_file = SelectionFile::create(&run_dir)?;
    let options = options.env(SELECTION_PATH_VAR, selection_file.path().as_os_str());
    let head_before = repo.head_sha()?;

    // DEC-064: the test stages run first, in order, with test_cmd's
    // environment plus PHASE_STAGE. The first failing stage stops the run:
    // neither the task checks nor test_cmd run.
    let stages = config.test_stages();
    let stages_before = if stages.is_empty() {
        Vec::new()
    } else {
        repo.dirty_paths().unwrap_or_default()
    };
    let stage_runs = run_stages(stages, &options, ctx)?;
    let stage_changed = if stages.is_empty() {
        Vec::new()
    } else {
        let after = repo.dirty_paths().unwrap_or_default();
        changed_by_command(&stages_before, &after, config.clean_ignore())
    };
    if stage_runs.iter().any(|run| !run.passed()) {
        return Err(stage_failure(
            run_ctx,
            cmd,
            &stage_runs,
            &stage_changed,
            selection_file.read(repo.root()),
            &turn,
            permit,
        )?);
    }
    let stages_json: Vec<Value> = stage_runs.iter().map(StageRun::to_json).collect();
    let stages_ms: u64 = stage_runs.iter().map(|run| run.duration_ms).sum();
    let mut steps: Vec<StepResult> = Vec::new();
    for run in &stage_runs {
        merge_steps(&mut steps, run.steps.clone());
    }

    let tree = config
        .retry_failed_alone()
        .then(|| Tree::read(repo, config.clean_ignore()))
        .transpose()?;
    let before = repo.dirty_paths().unwrap_or_default();
    let outcome = runner::run_shell(cmd, &options)?;
    let after = repo.dirty_paths().unwrap_or_default();
    let mut changed = changed_by_command(&before, &after, config.clean_ignore());
    changed.extend(stage_changed);
    // Read before a second run, whose wait lets other runs replace the file.
    let mut reported_checks = check_report.read();
    // PHASE-STEP lines of the stages and of test_cmd are the steps of one run.
    let cmd_steps = steps::parse_steps(&outcome.stdout, &outcome.stderr);
    let cmd_failed_steps = cmd_steps.failed_names();
    merge_steps(&mut steps, cmd_steps);
    // The run record and the duration warnings count the stages too.
    let run_ms = stages_ms.saturating_add(outcome.duration_ms);

    let sha = repo.head_sha()?;
    let failed_steps = steps.failed_names();
    let accepted_baseline = state
        .baseline
        .as_ref()
        .filter(|baseline| baseline.accepted_at.is_some());
    let proposed_baseline = state
        .baseline
        .as_ref()
        .filter(|baseline| baseline.accepted_at.is_none());

    let excused: &[String] = accepted_baseline.map_or(&[], |baseline| &baseline.failed_steps);
    let (baseline_steps, new_failed_steps): (Vec<String>, Vec<String>) = failed_steps
        .iter()
        .cloned()
        .partition(|name| excused.contains(name));

    // DEC-101: the failed steps of test_cmd that no accepted baseline excuses
    // run once more when the project wants it.
    let retry_steps: Vec<String> = cmd_failed_steps
        .into_iter()
        .filter(|name| !excused.contains(name))
        .collect();
    let retry: Option<Retry> = match &tree {
        Some(tree) if !outcome.success() && !retry_steps.is_empty() => Some(retry_alone::run(
            &FirstRun {
                repo,
                config,
                store,
                state,
                ctx,
                cmd,
                options: &options,
                changed_files: changed_files.as_ref(),
                checks: &checks,
                tree,
                started_at: &started_at,
                failed: &retry_steps,
                excused,
            },
            &mut turn,
        )),
        _ => None,
    };
    // The second run added its marks to the same file.
    let selection = selection_file.read(repo.root());
    let passed_alone = retry.as_ref().is_some_and(Retry::passed);
    if passed_alone {
        let (known, unknown) = check_report.read();
        for id in known {
            if !has_id(&reported_checks.0, &id) {
                reported_checks.0.push(id);
            }
        }
        for id in unknown {
            if !has_id(&reported_checks.1, &id) {
                reported_checks.1.push(id);
            }
        }
    }
    let second_run = retry.as_ref().and_then(|retry| retry.second.as_ref());
    changed.extend(second_run.iter().flat_map(|run| run.changed.clone()));
    changed.sort();
    changed.dedup();
    let at = Utc::now().to_rfc3339();

    // T-174: a non-zero exit passes when an accepted baseline excuses every
    // failed step that did not pass in the second run.
    let baseline_failures = if !outcome.success() && (passed_alone || new_failed_steps.is_empty()) {
        baseline_steps
    } else {
        Vec::new()
    };

    // DEC-071: the task checks run after test_cmd, without the ones it covered.
    let test_result = if outcome.success() {
        TestResult::Passed
    } else if !baseline_failures.is_empty() {
        TestResult::Excused
    } else if passed_alone {
        TestResult::PassedAlone
    } else {
        TestResult::Failed
    };
    // DEC-079: what ran decides, not the text of test_cmd.
    let unselected: Option<String> = test_rule
        .filter(|_| test_result != TestResult::Failed)
        .and_then(|cycle| {
            rule::check_selection(repo.root(), config, Some(cycle), selection.as_ref(), all)
                .unwrap_or_else(|error| {
                    Some(format!(
                        "phase cannot check whether `phase test-changed` chose them: {error}"
                    ))
                })
        });
    let coverage = apply_coverage(
        reported_checks,
        check_report.pending.len(),
        test_result,
        sha != head_before,
        cmd,
        &sha,
        verifier,
    );
    if let Some(line) = &coverage.line {
        echo_line(ctx, line);
    }
    let checks_start = Instant::now();
    let deferred = if test_result == TestResult::Failed {
        Ok(checks_not_run(ctx, &check_report.pending))
    } else if matches!(scope.as_deref(), Some([])) {
        // No task of this cycle to check: neither todo step runs.
        echo_line(ctx, "No cycle tasks to check.");
        Ok(DeferredChecksOutcome {
            value: json!({
                "checked": 0,
                "passed": [],
                "retried": [],
                "given_back": [],
                "without_check": 0,
            }),
            human: "No cycle tasks to check.".to_owned(),
            failures: Vec::new(),
            checks_ms: 0,
            any_ran: false,
        })
    } else {
        // With every task in scope (`None`), todo itself skips the checks
        // that are marked by now.
        let wave_only = scope
            .as_ref()
            .map(|ids| without_ids(ids, &coverage.covered));
        run_deferred_checks(ctx, verifier, scope.as_deref(), wave_only.as_deref())
    };
    // Fallback usage for quiet callers and when no whole-run Job Object was
    // made: todo starts the check commands outside src/runner.rs, so any check
    // makes the sum incomplete.
    let checks_unmeasured = deferred.as_ref().map_or(true, |checks| checks.any_ran);
    let fallback_usage = stage_runs
        .iter()
        .map(|run| run.usage)
        .chain(second_run.map(|run| run.usage))
        .chain(checks_unmeasured.then_some(RunUsage::UNKNOWN))
        .fold(RunUsage::of(&outcome), RunUsage::and);
    // When todo cannot run the checks, the finished test run is still recorded.
    let (deferred_checks, deferred_human, deferred_failures, checks_ms, checks_error) =
        match deferred {
            Ok(outcome) => (
                outcome.value,
                outcome.human,
                outcome.failures,
                outcome.checks_ms,
                None,
            ),
            Err(err) => (
                json!({ "state": "error", "message": err.to_string() }),
                String::new(),
                Vec::new(),
                u64::try_from(checks_start.elapsed().as_millis()).unwrap_or(u64::MAX),
                Some(err),
            ),
        };
    let deferred_checks = with_covered_checks(deferred_checks, &coverage.covered);
    // The human report starts with the stages, then the coverage, then the checks.
    let mut lines: Vec<String> = stage_runs.iter().map(StageRun::line).collect();
    lines.extend(coverage.line);
    lines.push(deferred_human);
    let deferred_human = lines.join("\n");

    // GitHub #19: failed task checks fail the run.
    let test_passed = test_result != TestResult::Failed;
    let passed = test_passed
        && unselected.is_none()
        && deferred_failures.is_empty()
        && checks_error.is_none();
    let stamp_outcome = if passed {
        StampOutcome::Pass
    } else {
        StampOutcome::Fail
    };
    let record = RunRecord {
        sha: sha.clone(),
        at: at.clone(),
        duration_ms: run_ms,
        exit_code: outcome.exit_code,
        outcome: stamp_outcome,
        steps: steps.clone(),
        selection: selection.clone(),
    };
    let mut warnings = run_warnings(
        state.runs.test.as_ref(),
        &steps,
        run_ms,
        config.max_test_minutes(),
    );
    warnings.extend(coverage.warnings);
    warnings.extend(old_cycle_warning(repo, config, state));
    if passed_alone {
        warnings.extend(retry.as_ref().map(Retry::warning));
    }
    let passed_only_alone = retry
        .as_ref()
        .map(|retry| retry.passed_only_alone.clone())
        .unwrap_or_default();
    let retry_json = retry.as_ref().map(Retry::to_json);
    let retry_record = retry.as_ref().and_then(Retry::record);

    if !passed {
        let usage = turn.usage(fallback_usage);
        let shared_with = turn.shared_with();
        let mut details = json!({
            "sha": sha,
            "command": cmd,
            "exit_code": outcome.exit_code,
            "outcome": StampOutcome::Fail,
            "duration_ms": outcome.duration_ms,
            "checks_ms": checks_ms,
            "waited_ms": turn.waited_ms,
            "stages": stages_json,
            "deferred_checks": deferred_checks,
            "steps": steps,
            "passed_only_alone": passed_only_alone,
            "warnings": warnings,
            "shared_with": shared_with,
        });
        usage.add_to(&mut details);
        turn.add_priority(&mut details);
        if let Some(permit) = permit {
            details["all"] = json!(true);
            details["reason"] = json!(permit.reason);
        }
        if let Some(retry) = retry_json {
            details["retry_alone"] = retry;
        }
        if let Some(selection) = &selection {
            details["selection"] = json!(selection);
        }
        if let Some(problem) = &unselected {
            details["unselected"] = json!(problem);
        }
        if (!test_passed || passed_alone)
            && let Some(tail) = output_tail(&outcome.stdout, &outcome.stderr)
        {
            details["output_tail"] = json!(tail);
        }
        let actor = permit.map_or("orchestrator", |permit| permit.actor);
        let entry = JournalEntry::new(actor, "run_test", details);
        store.mutate_locked_with_journal(entry, |cycle| {
            cycle.runs.record_test(record);
            cycle.runs.test_retry = retry_record;
            Ok(())
        })?;
        // The second run already showed what the failed steps do without a
        // neighbour, so nothing is gained by `phase run test --alone`.
        let neighbours = if retry.as_ref().is_some_and(Retry::counts) {
            Vec::new()
        } else {
            shared_with
        };

        // A failed run returns an error and no report, so its warnings go to the terminal.
        for warning in &warnings {
            echo_line(ctx, warning);
        }

        if let Some(problem) = &unselected {
            let note = format!("the tests passed, but {problem}; no stamp is written");
            let error = if let Some(error) = checks_error {
                PhaseError::command_failed(format!(
                    "{note}; the task checks could not run: {error}; TEST remains open"
                ))
                .with_hint("fix what todo reports")
            } else if deferred_failures.is_empty() {
                PhaseError::command_failed(format!("{note}; TEST remains open"))
            } else {
                attach_shared_failure_hint(
                    deferred_checks_failure(&deferred_failures, &note),
                    &neighbours,
                )
            };
            let error = rule::with_cycle_fixes(error);
            let is_rerun_listed = error.fixes().iter().any(|fix| fix == "phase run test");
            return Err(if is_rerun_listed {
                error
            } else {
                error.with_fix("phase run test")
            });
        }

        let mut test_message = if test_passed {
            String::new()
        } else if let Some(baseline) = accepted_baseline {
            let new_failures: Vec<&str> = failed_steps
                .iter()
                .filter(|name| !baseline.failed_steps.iter().any(|b| b == *name))
                .map(String::as_str)
                .collect();
            if new_failures.is_empty() {
                format!(
                    "test command failed with exit code {}; TEST remains open",
                    outcome.exit_code
                )
            } else {
                format!(
                    "test command failed with exit code {} (new failures: {}); TEST remains open",
                    outcome.exit_code,
                    new_failures.join(", ")
                )
            }
        } else if let Some(proposed) = proposed_baseline {
            let new_failures: Vec<&str> = failed_steps
                .iter()
                .filter(|name| !proposed.failed_steps.iter().any(|b| b == *name))
                .map(String::as_str)
                .collect();
            if !new_failures.is_empty() {
                format!(
                    "test command failed with exit code {} (new failures: {}; proposed baseline is not accepted — run `phase baseline accept --reason \"<why>\"`); TEST remains open",
                    outcome.exit_code,
                    new_failures.join(", ")
                )
            } else if !failed_steps.is_empty() {
                format!(
                    "test command failed with exit code {} (proposed baseline is not accepted — run `phase baseline accept --reason \"<why>\"`); TEST remains open",
                    outcome.exit_code
                )
            } else {
                format!(
                    "test command failed with exit code {}; TEST remains open",
                    outcome.exit_code
                )
            }
        } else if !failed_steps.is_empty() {
            format!(
                "test command failed with exit code {} (new failures: {}); TEST remains open",
                outcome.exit_code,
                failed_steps.join(", ")
            )
        } else {
            format!(
                "test command failed with exit code {}; TEST remains open",
                outcome.exit_code
            )
        };

        if !test_passed && let Some(retry) = &retry {
            test_message.push_str("; ");
            test_message.push_str(&retry.failure_text());
        }
        // Task checks fail or cannot run only after a test_cmd that did not
        // fail.
        if let Some(error) = checks_error {
            return Err(attach_shared_failure_hint(error, &neighbours));
        }

        if !deferred_failures.is_empty() {
            let passed_alone_note = format!(
                "test command passed only after a second run of {}, but no stamp is written while task checks fail",
                passed_only_alone.join(", ")
            );
            let test_note = match test_result {
                TestResult::Excused => {
                    "test command passed with its accepted baseline, but no stamp is written while task checks fail"
                }
                TestResult::PassedAlone => passed_alone_note.as_str(),
                TestResult::Passed | TestResult::Failed => {
                    "test command passed (exit 0), but no stamp is written while task checks fail"
                }
            };
            return Err(attach_shared_failure_hint(
                deferred_checks_failure(&deferred_failures, test_note),
                &neighbours,
            ));
        }

        return Err(attach_shared_failure_hint(
            PhaseError::command_failed(test_message)
                .with_hint("fix the failing tests and re-run `phase run test`")
                .with_fix("phase run test"),
            &neighbours,
        ));
    }

    let stamp = Stamp {
        sha: sha.clone(),
        at,
        command: cmd.to_owned(),
        exit_code: outcome.exit_code,
        outcome: StampOutcome::Pass,
    };

    let usage = turn.usage(fallback_usage);
    let shared_with = turn.shared_with();
    let mut journal_details = json!({
        "sha": sha,
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": StampOutcome::Pass,
        "duration_ms": outcome.duration_ms,
        "checks_ms": checks_ms,
        "waited_ms": turn.waited_ms,
        "stages": stages_json,
        "deferred_checks": deferred_checks,
        "steps": steps,
        "passed_only_alone": passed_only_alone,
        "warnings": warnings,
        "shared_with": shared_with,
    });
    usage.add_to(&mut journal_details);
    turn.add_priority(&mut journal_details);
    if let Some(permit) = permit {
        journal_details["all"] = json!(true);
        journal_details["reason"] = json!(permit.reason);
    }
    if let Some(selection) = &selection {
        journal_details["selection"] = json!(selection);
    }
    if !baseline_failures.is_empty() {
        journal_details["baseline_failures"] = json!(baseline_failures);
    }
    if let Some(retry) = &retry_json {
        journal_details["retry_alone"] = retry.clone();
        // It shows why the steps failed when they were not alone.
        if let Some(tail) = output_tail(&outcome.stdout, &outcome.stderr) {
            journal_details["output_tail"] = json!(tail);
        }
    }
    let actor = permit.map_or("orchestrator", |permit| permit.actor);
    let entry = JournalEntry::new(actor, "run_test", journal_details);

    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.test_stamp = Some(stamp.clone());
        cycle.runs.record_test(record);
        cycle.runs.test_retry = retry_record;
        Ok(())
    })?;

    let mut human = if baseline_failures.is_empty() && passed_alone {
        format!(
            "{deferred_human}\nTests passed after the failed steps ran once more.\nStamped HEAD {} (exit {}) in {} ms.",
            short_sha(&stamp.sha),
            outcome.exit_code,
            outcome.duration_ms,
        )
    } else if baseline_failures.is_empty() {
        format!(
            "{deferred_human}\nTests passed (exit 0) in {} ms. Stamped HEAD {}.",
            outcome.duration_ms,
            short_sha(&stamp.sha)
        )
    } else {
        let noun = if baseline_failures.len() == 1 {
            "step"
        } else {
            "steps"
        };
        format!(
            "{deferred_human}\nTests passed except {} {noun} already failing before this cycle: {}\nStamped HEAD {} (exit {}) in {} ms.",
            baseline_failures.len(),
            baseline_failures.join(", "),
            short_sha(&stamp.sha),
            outcome.exit_code,
            outcome.duration_ms,
        )
    };
    if !steps.is_empty() {
        human.push_str(&format!(
            "\nSteps: {} ok, {} failed, {} skipped",
            steps.ok_count(),
            steps.failed_count(),
            steps.skipped_count(),
        ));
    }
    if let Some(selection) = &selection {
        human.push('\n');
        if all {
            human.push_str(&format!("{} (all tests)", selection.line()));
        } else {
            human.push_str(&selection.line());
        }
    } else if all {
        human.push_str("\nAll tests ran (--all).");
    }
    if let Some(retry) = &retry {
        human.push('\n');
        human.push_str(&retry.passed_line());
    }
    for warning in &warnings {
        human.push('\n');
        human.push_str(warning);
    }
    if let Some(permit) = permit {
        human = permit.with_reason_line(human);
    }
    let mut data = json!({
        "target": "test",
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": StampOutcome::Pass,
        "duration_ms": outcome.duration_ms,
        "checks_ms": checks_ms,
        "waited_ms": turn.waited_ms,
        "stamp": stamp,
        "stages": stages_json,
        "deferred_checks": deferred_checks,
        "steps": steps,
        "passed_only_alone": passed_only_alone,
        "warnings": warnings,
        "shared_with": shared_with,
    });
    usage.add_to(&mut data);
    if all {
        data["all"] = json!(true);
    }
    if !baseline_failures.is_empty() {
        data["baseline_failures"] = json!(baseline_failures);
    }
    if let Some(retry) = retry_json {
        data["retry_alone"] = retry;
    }
    if let Some(selection) = &selection {
        data["selection"] = json!(selection);
    }
    if let Some(files) = &changed_files {
        data["changed_files"] = json!(files.cycle.len());
    }
    let mut next = retry.as_ref().map(Retry::todo_commands).unwrap_or_default();
    next.push("phase advance".to_string());
    report_changed_files(&changed, &mut data, &mut human, &mut next);

    Ok(Report::new("run test", data, human).with_next(next))
}

fn run_build(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    state: &CycleState,
    ctx: &Ctx,
    turn: &Turn,
) -> Result<Report, PhaseError> {
    let cmd = build_command(repo, config, state)?;

    let before = repo.dirty_paths().unwrap_or_default();
    let outcome = runner::run_shell(cmd, &run_options(repo, ctx))?;
    let after = repo.dirty_paths().unwrap_or_default();
    let changed = changed_by_command(&before, &after, config.clean_ignore());

    let sha = repo.head_sha()?;
    let at = Utc::now().to_rfc3339();
    let usage = turn.usage(RunUsage::of(&outcome));
    let shared_with = turn.shared_with();

    if !outcome.success() {
        let record = RunRecord {
            sha: sha.clone(),
            at,
            duration_ms: outcome.duration_ms,
            exit_code: outcome.exit_code,
            outcome: StampOutcome::Fail,
            steps: Vec::new(),
            selection: None,
        };
        let mut details = json!({
            "from": PhaseKind::Build,
            "to": PhaseKind::Code,
            "sha": sha,
            "command": cmd,
            "exit_code": outcome.exit_code,
            "duration_ms": outcome.duration_ms,
            "waited_ms": turn.waited_ms,
            "shared_with": shared_with,
        });
        usage.add_to(&mut details);
        turn.add_priority(&mut details);
        if let Some(tail) = output_tail(&outcome.stdout, &outcome.stderr) {
            details["output_tail"] = json!(tail);
        }
        let entry = JournalEntry::new("orchestrator", "build_bounce", details);

        store.mutate_locked_with_journal(entry, |cycle| {
            cycle.runs.record_build(record);
            cycle.phase = PhaseKind::Code;
            cycle.test_stamp = None;
            cycle.build_stamp = None;
            cycle.live_stamp = None;
            Ok(())
        })?;

        return Err(PhaseError::command_failed(format!(
            "build command failed with exit code {}; bounced back to CODE and cleared stamps",
            outcome.exit_code
        ))
        .with_hint("fix the build failure in CODE, then advance to TEST and re-run tests")
        .with_fix("phase status"));
    }

    let stamp = Stamp {
        sha: sha.clone(),
        at: at.clone(),
        command: cmd.to_owned(),
        exit_code: outcome.exit_code,
        outcome: StampOutcome::Pass,
    };
    let record = RunRecord {
        sha: sha.clone(),
        at,
        duration_ms: outcome.duration_ms,
        exit_code: outcome.exit_code,
        outcome: StampOutcome::Pass,
        steps: Vec::new(),
        selection: None,
    };

    let mut journal_details = json!({
        "sha": sha,
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": StampOutcome::Pass,
        "duration_ms": outcome.duration_ms,
        "waited_ms": turn.waited_ms,
        "shared_with": shared_with,
    });
    usage.add_to(&mut journal_details);
    turn.add_priority(&mut journal_details);
    let entry = JournalEntry::new("orchestrator", "run_build", journal_details);

    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.build_stamp = Some(stamp.clone());
        cycle.runs.record_build(record);
        Ok(())
    })?;

    let mut human = format!(
        "Build passed (exit 0) in {} ms. Stamped HEAD {}.",
        outcome.duration_ms,
        short_sha(&stamp.sha)
    );
    let mut data = json!({
        "target": "build",
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": StampOutcome::Pass,
        "duration_ms": outcome.duration_ms,
        "waited_ms": turn.waited_ms,
        "stamp": stamp,
        "shared_with": shared_with,
    });
    usage.add_to(&mut data);
    let mut next = vec!["phase advance".to_string()];
    report_changed_files(&changed, &mut data, &mut human, &mut next);

    Ok(Report::new("run build", data, human).with_next(next))
}

/// Exit code that most commands use for a usage error rather than a failed check.
const USAGE_ERROR_EXIT: i32 = 2;

/// The refusal of a live check whose program does not exist (DEC-034).
pub(super) fn live_check_not_found(cmd: &str, exit_code: i32) -> PhaseError {
    PhaseError::config_error(format!(
        "live_check_cmd (`{cmd}`) could not be started: the program was not found (exit {exit_code}); no live-check stamp was recorded"
    ))
    .with_hint("correct live_check_cmd in phase.toml and run `phase config accept --reason \"<why>\"`")
    .with_fix("phase status")
}

fn run_live_check(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    state: &CycleState,
    ctx: &Ctx,
    turn: Turn,
) -> Result<Report, PhaseError> {
    let cmd = live_check_command(repo, config, state)?;
    if let Some(cycle_id) = state.cycle_id.as_deref() {
        turn.claim_screen(repo.common_dir(), cycle_id)?;
    }
    let before = repo.dirty_paths().unwrap_or_default();
    let outcome = runner::run_shell(cmd, &run_options(repo, ctx).keep_survivors(true));
    // The command lock covers only live_check_cmd; the screen claim stays until LIVE_TEST ends.
    let waited_ms = turn.waited_ms;
    let priority = turn.non_default_priority();
    drop(turn);
    let outcome = outcome?;
    // A command that cannot be found is a misconfiguration, not a failed live
    // run: refuse before any stamp or journal entry (DEC-034).
    if outcome.command_not_found() {
        return Err(live_check_not_found(cmd, outcome.exit_code));
    }
    let after = repo.dirty_paths().unwrap_or_default();
    let changed = changed_by_command(&before, &after, config.clean_ignore());
    let stamp_outcome = if outcome.success() {
        StampOutcome::Pass
    } else {
        StampOutcome::Fail
    };

    let sha = repo.head_sha()?;
    let at = Utc::now().to_rfc3339();
    let stamp = Stamp {
        sha: sha.clone(),
        at: at.clone(),
        command: cmd.to_owned(),
        exit_code: outcome.exit_code,
        outcome: stamp_outcome,
    };
    let record = RunRecord {
        sha: sha.clone(),
        at,
        duration_ms: outcome.duration_ms,
        exit_code: outcome.exit_code,
        outcome: stamp_outcome,
        steps: Vec::new(),
        selection: None,
    };

    let mut warnings = Vec::new();
    if stamp_outcome == StampOutcome::Fail
        && outcome.stdout.trim().is_empty()
        && outcome.stderr.trim().is_empty()
    {
        warnings.push(format!(
            "warning: live_check_cmd failed without printing anything; run `{cmd}` by hand in the repository to see why it exited with code {}",
            outcome.exit_code
        ));
    }

    let tail = (stamp_outcome == StampOutcome::Fail)
        .then(|| output_tail(&outcome.stdout, &outcome.stderr))
        .flatten();

    let mut journal_details = json!({
        "sha": sha,
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": stamp_outcome,
        "duration_ms": outcome.duration_ms,
        "waited_ms": waited_ms,
        "warnings": warnings,
    });
    if let Some(level) = priority {
        journal_details["priority"] = json!(level);
    }
    if let Some(tail) = &tail {
        journal_details["output_tail"] = json!(tail);
    }
    let entry = JournalEntry::new("orchestrator", "run_live_check", journal_details);

    store.mutate_locked_with_journal(entry, |cycle| {
        cycle.live_stamp = Some(stamp.clone());
        cycle.runs.record_live_check(record);
        Ok(())
    })?;

    let (mut human, mut next) = match stamp_outcome {
        StampOutcome::Pass => (
            format!(
                "Live check passed (exit 0) in {} ms. Stamped HEAD {}.",
                outcome.duration_ms,
                short_sha(&stamp.sha)
            ),
            vec!["phase advance".to_string()],
        ),
        StampOutcome::Fail => {
            let mut human = format!(
                "Live check failed (exit {}) in {} ms. Recorded Fail stamp on HEAD {}. File each failure as a todo task before advancing.",
                outcome.exit_code,
                outcome.duration_ms,
                short_sha(&stamp.sha)
            );
            let mut next = Vec::new();
            if outcome.exit_code == USAGE_ERROR_EXIT {
                human.push('\n');
                human.push_str(&format!(
                    "Exit 2 is usually a usage error, not a failed check: run `{cmd}` on its own and check live_check_cmd before filing tasks."
                ));
                next.push(cmd.to_owned());
            }
            next.push("todo add \"<describe live-check failure>\"".to_string());
            next.push("phase advance".to_string());
            (human, next)
        }
    };
    for warning in &warnings {
        human.push('\n');
        human.push_str(warning);
    }

    let mut data = json!({
        "target": "live-check",
        "command": cmd,
        "exit_code": outcome.exit_code,
        "outcome": stamp_outcome,
        "duration_ms": outcome.duration_ms,
        "waited_ms": waited_ms,
        "stamp": stamp,
        "warnings": warnings,
    });
    if let Some(tail) = &tail {
        data["output_tail"] = json!(tail);
    }
    report_changed_files(&changed, &mut data, &mut human, &mut next);

    Ok(Report::new("run live-check", data, human).with_next(next))
}

/// Runs the effective clean command (DEC-024). Only DONE and OFF allow it: in any
/// other phase the LIVE_TEST binary must survive. No stamp is written; the
/// journal records the run.
fn run_clean(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    state: &CycleState,
    ctx: &Ctx,
) -> Result<Report, PhaseError> {
    if !matches!(state.phase, PhaseKind::Done | PhaseKind::Off) {
        return Err(PhaseError::gate_refused(format!(
            "cannot run `phase run clean` in phase {}; expected DONE or OFF",
            state.phase
        ))
        .with_hint(
            "cleaning build output before DONE could delete the LIVE_TEST binary, which must survive until the cycle is done",
        )
        .with_fix("phase status"));
    }

    let Some(cmd) = config.effective_clean_cmd_in(repo.root()) else {
        let human = "No clean command is configured: clean_cmd is not set and no preset has a default. Nothing was run."
            .to_string();
        let data = json!({
            "target": "clean",
            "command": null,
            "ran": false,
        });
        return Ok(Report::new("run clean", data, human).with_next(vec![
            "set clean_cmd in phase.toml, then run `phase run clean` again".to_string(),
        ]));
    };

    let outcome = runner::run_shell(&cmd, &run_options(repo, ctx))?;

    let entry = JournalEntry::new(
        "orchestrator",
        "run_clean",
        json!({
            "command": cmd,
            "exit_code": outcome.exit_code,
            "duration_ms": outcome.duration_ms,
        }),
    );
    store.mutate_locked_with_journal(entry, |_| Ok(()))?;

    if !outcome.success() {
        return Err(PhaseError::command_failed(format!(
            "clean command failed with exit code {}",
            outcome.exit_code
        ))
        .with_hint("fix the clean command (clean_cmd in phase.toml or the preset default) and run it again")
        .with_fix("phase run clean"));
    }

    let human = format!("Clean passed (exit 0) in {} ms.", outcome.duration_ms);
    let data = json!({
        "target": "clean",
        "command": cmd,
        "ran": true,
        "exit_code": outcome.exit_code,
        "duration_ms": outcome.duration_ms,
    });
    Ok(Report::new("run clean", data, human).with_next(vec!["phase status".to_string()]))
}
