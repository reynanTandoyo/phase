//! `phase run test|build|live-check` with no cycle running (`DONE` and `OFF`):
//! a plain run. It uses the accepted commands and takes its turn in the
//! machine-wide queue like any other run, but it gives no stamp, opens no gate,
//! runs no task checks and never changes the phase. The result goes to
//! `after_cycle` in the state and to the journal as [`ACTION`]. A test run that
//! breaks the rule about `phase test-changed` (DEC-079) only gets a warning.

use chrono::Utc;
use serde_json::{Value, json};

use crate::accepted;
use crate::cmd::run::{
    CheckReport, RunLength, RunUsage, StageRun, TestRunContext, TurnOptions,
    attach_shared_failure_hint, changed_by_command, configured_command, echo_line,
    live_check_not_found, load_config_and_state, merge_steps, output_tail, run_options, run_stages,
    run_warnings, short_sha, take_turn_for, test_options,
};
use crate::cmd::{Ctx, Report};
use crate::config::CompiledConfig;
use crate::error::PhaseError;
use crate::git::Repo;
use crate::queue::Target;
use crate::runner::{self, RunOutcome};
use crate::select::mark::{SELECTION_PATH_VAR, SelectionFile, TestSelection};
use crate::select::rule;
use crate::state::{JournalEntry, PhaseKind, RunRecord, StampOutcome, StateStore};
use crate::steps::{self, StepList, StepResult};

/// The journal action of a plain run.
pub const ACTION: &str = "plain_run";

/// True in the phases where no cycle runs, so a run is a plain run.
pub(super) fn applies(phase: PhaseKind) -> bool {
    matches!(phase, PhaseKind::Done | PhaseKind::Off)
}

/// What the commands of one plain run did.
struct Ran {
    exit_code: i32,
    /// Time of the command, without the test stages that passed before it.
    command_ms: u64,
    /// Time of all commands together.
    total_ms: u64,
    usage: RunUsage,
    steps: Vec<StepResult>,
    stages: Vec<StageRun>,
    /// What `phase test-changed` picked, when it ran.
    selection: Option<TestSelection>,
    /// The output tail of a failed run.
    tail: Option<String>,
}

impl Ran {
    fn of(outcome: &RunOutcome) -> Self {
        Self {
            exit_code: outcome.exit_code,
            command_ms: outcome.duration_ms,
            total_ms: outcome.duration_ms,
            usage: RunUsage::of(outcome),
            steps: Vec::new(),
            stages: Vec::new(),
            selection: None,
            tail: (!outcome.success())
                .then(|| output_tail(&outcome.stdout, &outcome.stderr))
                .flatten(),
        }
    }

    /// The name of the test stage that stopped the run.
    fn failed_stage(&self) -> Option<&str> {
        self.stages
            .last()
            .filter(|stage| !stage.passed())
            .map(|stage| stage.name.as_str())
    }
}

/// Options for one plain run outside a cycle.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlainOptions {
    pub(super) target: Target,
    pub(super) no_wait: bool,
    pub(super) alone: bool,
    pub(super) all: bool,
    pub(super) priority: Option<u8>,
}

/// Runs `options.target` (`Test`, `Build` or `LiveCheck`) as a plain run.
pub(super) fn run(
    repo: &Repo,
    config: &CompiledConfig,
    store: &StateStore,
    ctx: &Ctx,
    options: PlainOptions,
) -> Result<Report, PhaseError> {
    let PlainOptions {
        target,
        no_wait,
        alone,
        all,
        priority,
    } = options;
    // The cheap refusal comes first, so a refused run never waits.
    command(config, target)?;
    let config_warning = config_warning(repo);
    if let Some(warning) = &config_warning {
        echo_line(ctx, warning);
    }
    let turn_options = TurnOptions {
        target,
        no_wait,
        alone,
        priority,
        length: RunLength::OfTarget { all },
    };
    let turn = take_turn_for(ctx, repo, store, &turn_options)?;

    // Config and state may have changed during the wait: read them again.
    let (config, state) = load_config_and_state(repo, store)?;
    let name = target.as_str();
    if !applies(state.phase) {
        return Err(PhaseError::gate_refused(format!(
            "`phase run {name}` did not run: a cycle started during the wait and is now in phase {}",
            state.phase
        ))
        .with_hint("follow the rules of the phase the cycle is in")
        .with_fix("phase status"));
    }
    let cmd = command(&config, target)?;
    let last_test = state
        .after_cycle
        .test
        .as_ref()
        .or(state.runs.test.as_ref())
        .filter(|_| target == Target::Test);

    let before = repo.dirty_paths().unwrap_or_default();
    let ran = match target {
        Target::Test => {
            let run_ctx = TestRunContext {
                repo,
                config: &config,
                store,
                state: &state,
                ctx,
            };
            run_tests(&run_ctx, cmd, last_test, all)?
        }
        Target::LiveCheck => {
            let outcome = runner::run_shell(cmd, &run_options(repo, ctx).keep_survivors(true))?;
            if outcome.command_not_found() {
                return Err(live_check_not_found(cmd, outcome.exit_code));
            }
            Ran::of(&outcome)
        }
        _ => Ran::of(&runner::run_shell(cmd, &run_options(repo, ctx))?),
    };
    let waited_ms = turn.waited_ms;
    let usage = turn.usage(ran.usage);
    let shared_with = turn.shared_with();
    let priority = turn.non_default_priority();
    // The Live lane is held only while the command runs; a compute run keeps
    // its lane until its journal entry is written.
    let _compute_turn = (target != Target::LiveCheck).then_some(turn);
    let after = repo.dirty_paths().unwrap_or_default();
    let changed = changed_by_command(&before, &after, config.clean_ignore());

    let outcome = if ran.exit_code == 0 {
        StampOutcome::Pass
    } else {
        StampOutcome::Fail
    };
    let sha = repo.head_sha()?;
    let mut warnings = if target == Target::Test {
        run_warnings(
            last_test,
            &ran.steps,
            ran.total_ms,
            config.max_test_minutes(),
        )
    } else {
        Vec::new()
    };
    if target == Target::Test {
        warnings.extend(rule_warning(repo, &config, &ran, all));
    }
    if !changed.is_empty() {
        warnings.push(format!(
            "The command changed or created files: {}.",
            changed.join(", ")
        ));
    }

    let mut details = json!({
        "target": name,
        "sha": sha,
        "command": cmd,
        "exit_code": ran.exit_code,
        "outcome": outcome,
        "duration_ms": ran.command_ms,
        "waited_ms": waited_ms,
        "shared_with": shared_with,
        "warnings": config_warning.iter().chain(&warnings).collect::<Vec<_>>(),
    });
    if target == Target::Test {
        details["stages"] = Value::Array(ran.stages.iter().map(StageRun::to_json).collect());
        details["steps"] = json!(ran.steps);
        if all {
            details["all"] = json!(true);
        }
    }
    if let Some(stage) = ran.failed_stage() {
        details["failed_stage"] = json!(stage);
    }
    if let Some(selection) = &ran.selection {
        details["selection"] = json!(selection);
    }
    if !changed.is_empty() {
        details["changed_by_command"] = json!(changed);
    }
    usage.add_to(&mut details);
    if let Some(level) = priority {
        details["priority"] = json!(level);
    }
    let mut data = details.clone();
    if let Some(tail) = &ran.tail {
        details["output_tail"] = json!(tail);
    }

    let record = RunRecord {
        sha: sha.clone(),
        at: Utc::now().to_rfc3339(),
        duration_ms: ran.total_ms,
        exit_code: ran.exit_code,
        outcome,
        steps: ran.steps.clone(),
        selection: ran.selection.clone(),
    };
    let entry = JournalEntry::new("orchestrator", ACTION, details);
    let recorded = store.mutate_locked_with_journal(entry, |current| {
        // `phase start` does not wait for a plain run; the new cycle must not
        // get a run that began before it.
        if !applies(current.phase) || current.cycle_id != state.cycle_id {
            return Ok(false);
        }
        match target {
            Target::Test => current.after_cycle.record_test(record),
            Target::LiveCheck => current.after_cycle.record_live_check(record),
            _ => current.after_cycle.record_build(record),
        }
        Ok(true)
    })?;
    if !recorded {
        warnings.push(
            "warning: a cycle started during this run, so the run is only in the journal"
                .to_owned(),
        );
    }

    if outcome == StampOutcome::Fail {
        // A failed run returns an error and no report, so its warnings go to the terminal.
        for warning in &warnings {
            echo_line(ctx, warning);
        }
        let what = match ran.failed_stage() {
            Some(stage) => format!("test stage `{stage}`"),
            None => format!("{name} command"),
        };
        let failed_steps = ran.steps.failed_names();
        let steps = if failed_steps.is_empty() {
            String::new()
        } else {
            format!(" (failed steps: {})", failed_steps.join(", "))
        };
        let error = PhaseError::command_failed(format!(
            "{what} failed with exit code {}{steps}; this was a plain run outside a cycle, so no phase and no stamp changed",
            ran.exit_code
        ))
        .with_hint(format!("fix the failure, then run `phase run {name}` again"))
        .with_fix(format!("phase run {name}"));
        return Err(if target == Target::Test {
            attach_shared_failure_hint(error, &shared_with)
        } else {
            error
        });
    }

    let mut lines: Vec<String> = ran.stages.iter().map(StageRun::line).collect();
    lines.push(format!(
        "Plain run of {name} passed (exit 0) in {} ms on HEAD {}. No cycle is running, so it gives no stamp and opens no gate.",
        ran.command_ms,
        short_sha(&sha)
    ));
    if !ran.steps.is_empty() {
        lines.push(format!(
            "Steps: {} ok, {} failed, {} skipped",
            ran.steps.ok_count(),
            ran.steps.failed_count(),
            ran.steps.skipped_count()
        ));
    }
    if let Some(selection) = &ran.selection {
        if all {
            lines.push(format!("{} (all tests)", selection.line()));
        } else {
            lines.push(selection.line());
        }
    } else if all {
        lines.push("All tests ran (--all).".to_owned());
    }
    lines.extend(warnings);
    data["plain"] = json!(true);
    data["recorded"] = json!(recorded);
    Ok(Report::new(&format!("run {name}"), data, lines.join("\n"))
        .with_next(vec!["phase status".to_owned()]))
}

/// The accepted command of `target`.
fn command(config: &CompiledConfig, target: Target) -> Result<&str, PhaseError> {
    match target {
        Target::LiveCheck => Ok(config.raw.live_check_cmd.trim()),
        Target::Build => configured_command(config.raw.build_cmd.as_deref(), "build_cmd"),
        _ => configured_command(config.raw.test_cmd.as_deref(), "test_cmd"),
    }
}

/// The warning for a `phase.toml` that is not the accepted one.
fn config_warning(repo: &Repo) -> Option<String> {
    let problem = match accepted::diff_working(repo) {
        Ok(diff) if diff.changes.is_empty() => return None,
        Ok(_) => "phase.toml differs from the accepted configuration".to_owned(),
        Err(error) => format!("phase.toml cannot be read ({error})"),
    };
    Some(format!(
        "warning: {problem}; this run uses the accepted commands. `phase start` accepts the new ones."
    ))
}

/// The warning about a test run that `phase run test` would refuse or fail in a
/// cycle, because `phase test-changed` did not choose the tests (DEC-079).
fn rule_warning(repo: &Repo, config: &CompiledConfig, ran: &Ran, all: bool) -> Option<String> {
    let root = repo.root();
    let checked = match rule::check_commands(root, config, None) {
        Ok(None) if ran.exit_code == 0 => {
            rule::check_selection(root, config, None, ran.selection.as_ref(), all)
        }
        checked => checked,
    };
    match checked {
        Ok(problem) => problem.map(|problem| format!("warning: {problem}")),
        Err(error) => Some(format!(
            "warning: cannot check whether `phase test-changed` chose the tests: {error}"
        )),
    }
}

/// Runs the test stages and then `cmd` with the variables of a normal
/// `phase run test`. The list of task checks is empty: a plain run has none.
fn run_tests(
    run_ctx: &TestRunContext<'_>,
    cmd: &str,
    last_run: Option<&RunRecord>,
    all: bool,
) -> Result<Ran, PhaseError> {
    let TestRunContext {
        repo,
        config,
        store,
        ctx,
        ..
    } = *run_ctx;
    let (options, _) = test_options(run_ctx, last_run, all)?;
    let run_dir = store.phase_dir().join("run");
    let (_, options) = CheckReport::create(&run_dir, &[], options)?;
    let selection_file = SelectionFile::create(&run_dir)?;
    let options = options.env(SELECTION_PATH_VAR, selection_file.path().as_os_str());

    let stages = run_stages(config.test_stages(), &options, ctx)?;
    let stages_ms: u64 = stages.iter().map(|stage| stage.duration_ms).sum();
    let mut steps: Vec<StepResult> = Vec::new();
    for stage in &stages {
        merge_steps(&mut steps, stage.steps.clone());
    }
    let stages_usage = stages.iter().map(|stage| stage.usage).reduce(RunUsage::and);

    if let Some(failed) = stages.last().filter(|stage| !stage.passed()) {
        return Ok(Ran {
            exit_code: failed.exit_code,
            command_ms: stages_ms,
            total_ms: stages_ms,
            usage: stages_usage.unwrap_or(RunUsage::UNKNOWN),
            steps,
            selection: selection_file.read(repo.root()),
            tail: failed.output_tail.clone(),
            stages,
        });
    }

    let outcome = runner::run_shell(cmd, &options)?;
    merge_steps(
        &mut steps,
        steps::parse_steps(&outcome.stdout, &outcome.stderr),
    );
    let ran = Ran::of(&outcome);
    Ok(Ran {
        total_ms: stages_ms.saturating_add(ran.command_ms),
        usage: stages_usage.map_or(ran.usage, |usage| usage.and(ran.usage)),
        steps,
        stages,
        selection: selection_file.read(repo.root()),
        ..ran
    })
}
