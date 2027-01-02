//! The lifecycle commands `start`, `advance`, `back`, `set`, `off` and `log`
//! (DEC-008, DEC-015, DEC-016, DEC-017, DEC-018).
//!
//! `start`, `advance` and `back` are open to the orchestrating agent; `set`
//! and `off` bypass the gates and need a reason or a terminal ([`owner::authorize`]).
//! Every state change goes through [`StateStore::mutate_locked_with_journal`],
//! so it holds the OS lock and extends the journal's hash chain.
//!
//! [`run`] talks to the real `todo` and `dossier` CLIs; [`run_in`] takes any
//! [`TodoInspector`] so tests can supply a fake task tracker, and
//! [`run_in_with_dossier`] also takes any [`DossierInspector`] (DEC-027).

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::accepted::{self, AcceptOutcome, Change};
use crate::cli::{AdvanceArgs, BackArgs, LogArgs, OffArgs, PhaseName, SetArgs, StartArgs};
use crate::cmd::run::take_turn;
use crate::cmd::status::{Bypass, bypass_lines, bypassed};
use crate::cmd::{Ctx, Report};
use crate::config::{CompiledConfig, DEFAULT_CLEAN_IGNORE, TestScope};
use crate::dossier_cli::DossierCli;
use crate::error::PhaseError;
use crate::gates::{self, DossierInspector, TodoInspector};
use crate::git::Repo;
use crate::guard::{shell, whole_suite};
use crate::integrity;
use crate::owner;
use crate::presets::StackPreset;
use crate::queue::{DEFAULT_PRIORITY, Queue, QueueGuard, Request, Target};
use crate::select::rule;
use crate::state::{
    CycleOutcome, CycleState, JournalEntry, PhaseKind, Stamp, StampOutcome, StateStore,
};
use crate::timing::{self, CycleTimes};
use crate::todo_cli::TodoCli;

/// Journal actor for the commands the orchestrating agent runs.
pub const ORCHESTRATOR_ACTOR: &str = "orchestrator";

/// Journal actor for the owner-only commands.
pub const OWNER_ACTOR: &str = "owner";

/// The command that pauses enforcement.
pub const OFF_OWNER_COMMAND: &str = "phase off";

/// One lifecycle command with its parsed arguments.
#[derive(Debug, Clone, Copy)]
pub enum Lifecycle<'a> {
    /// `phase start`.
    Start(&'a StartArgs),
    /// `phase advance`.
    Advance(&'a AdvanceArgs),
    /// `phase back`.
    Back(&'a BackArgs),
    /// `phase set`.
    Set(&'a SetArgs),
    /// `phase off`.
    Off(&'a OffArgs),
    /// `phase log`.
    Log(&'a LogArgs),
}

/// Runs one lifecycle command in the repository at `ctx.dir`, reading tasks
/// from the `todo` CLI and findings from the `dossier` CLI.
pub fn run(command: &Lifecycle<'_>, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let todo = TodoCli::default().with_cwd(repo.root());
    let dossier = DossierCli::default().with_cwd(repo.root());
    run_in_with_ctx(command, &repo, &todo, &dossier, Some(ctx))
}

/// Runs one lifecycle command in `repo`, reading tasks from `todo` and
/// findings from the `dossier` CLI in the repository root.
pub fn run_in<T>(command: &Lifecycle<'_>, repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let dossier = DossierCli::default().with_cwd(repo.root());
    run_in_with_dossier(command, repo, todo, &dossier)
}

/// Runs one lifecycle command in `repo`, reading tasks from `todo` and the
/// findings the `LIVE_TEST -> DONE` gate needs from `dossier` (DEC-027).
///
/// In-process callers have no [`Ctx`], so `advance` and `set` do not queue and
/// claim nothing.
pub fn run_in_with_dossier<T, D>(
    command: &Lifecycle<'_>,
    repo: &Repo,
    todo: &T,
    dossier: &D,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    run_in_with_ctx(command, repo, todo, dossier, None)
}

/// Runs one lifecycle command in `repo` with an optional [`Ctx`]. Without a
/// `Ctx`, or when `ctx.quiet` is true, `advance` and `set` do not queue and
/// claim nothing.
pub fn run_in_with_ctx<T, D>(
    command: &Lifecycle<'_>,
    repo: &Repo,
    todo: &T,
    dossier: &D,
    ctx: Option<&Ctx>,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    match command {
        Lifecycle::Start(args) => start(args, repo, todo),
        Lifecycle::Advance(args) => advance(args, repo, todo, dossier, ctx),
        Lifecycle::Back(args) => back(args, repo),
        Lifecycle::Set(args) => set(args, repo, todo, ctx),
        Lifecycle::Off(args) => off(args, repo),
        Lifecycle::Log(args) => log(args, repo),
    }
}

/// The [`PhaseKind`] a `phase set` argument names.
pub const fn phase_kind(name: PhaseName) -> PhaseKind {
    match name {
        PhaseName::Code => PhaseKind::Code,
        PhaseName::Test => PhaseKind::Test,
        PhaseName::Build => PhaseKind::Build,
        PhaseName::LiveTest => PhaseKind::LiveTest,
        PhaseName::Done => PhaseKind::Done,
    }
}

/// True while a cycle is running: CODE, TEST, BUILD or LIVE_TEST.
pub const fn is_active(phase: PhaseKind) -> bool {
    matches!(
        phase,
        PhaseKind::Code | PhaseKind::Test | PhaseKind::Build | PhaseKind::LiveTest
    )
}

// ---------------------------------------------------------------------------
// start
// ---------------------------------------------------------------------------

/// What `phase start` records and prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StartData {
    /// Always `CODE`.
    pub phase: PhaseKind,
    /// The new cycle's identifier.
    pub cycle_id: String,
    /// RFC 3339 UTC time the cycle started.
    pub started_at: String,
    /// The frozen scope.
    pub scope: ScopeData,
    /// In-scope tasks todo reported open, claimed or blocked at start.
    pub open_at_start: Vec<String>,
    /// Done tasks whose deferred verify check has not run yet (DEC-038). Each
    /// was finished before this cycle, so `phase run test` runs its check only
    /// with `deferred_checks = "all"`.
    pub deferred_checks_pending: Vec<String>,
    /// What happened to phase.toml at start.
    pub config: ConfigAcceptData,
    /// The plain test run that passed on the start commit while no cycle ran.
    /// Information only: it gives no stamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plain_test: Option<PlainTest>,
    /// Warnings about the accepted config, such as a `test_cmd` that runs the
    /// whole suite under `test_scope = "changed"` (T-171). Printed as `warning: <text>`.
    pub warnings: Vec<String>,
}

/// A passed plain test run, as `phase start` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlainTest {
    /// The commit that was tested.
    pub sha: String,
    /// RFC 3339 UTC time the run finished.
    pub at: String,
}

/// The `--only` and `--exclude` lists frozen for the cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopeData {
    /// Only these task or milestone IDs are in scope; empty means all tasks.
    pub only: Vec<String>,
    /// These task or milestone IDs are left out.
    pub exclude: Vec<String>,
}

/// How `phase start` accepted phase.toml (DEC-017).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigAcceptData {
    /// No accepted copy existed before this start.
    pub first_accept: bool,
    /// The accepted copy was written or replaced.
    pub updated: bool,
    /// The stricter or neutral changes accepted with this start.
    pub changes: Vec<Change>,
}

impl From<&AcceptOutcome> for ConfigAcceptData {
    fn from(outcome: &AcceptOutcome) -> Self {
        Self {
            first_accept: outcome.first_accept,
            updated: outcome.updated,
            changes: outcome.changes.clone(),
        }
    }
}

fn start<T>(args: &StartArgs, repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let only = normalize_ids("--only", &args.only)?;
    let exclude = normalize_ids("--exclude", &args.exclude)?;
    if let Some(both) = only
        .iter()
        .find(|id| exclude.iter().any(|other| other.eq_ignore_ascii_case(id)))
    {
        return Err(PhaseError::invalid_args(format!(
            "{both} is listed in both --only and --exclude"
        ))
        .with_hint("name each task in --only or in --exclude, not in both"));
    }

    let store = StateStore::from_repo(repo);
    let previous = store.read_unlocked()?;
    refuse_active_cycle(&previous)?;
    integrity::verify(&store)?;
    for id in &only {
        check_task_exists(todo, id)?;
    }

    // Before the accepted copy is written, so a refused start changes nothing.
    let (_, working) = accepted::load_working_bytes(repo)?;
    let test_rule = rule::check_start(repo.root(), &working)?;
    let accept = accepted::accept_for_start(repo)?;
    let config = accepted::load_accepted(repo)?;
    let warnings = config.as_ref().map_or_else(Vec::new, |config| {
        config_warnings(config, test_rule.is_some())
    });

    let scope_probe = CycleState {
        scope_only: only.clone(),
        scope_exclude: exclude.clone(),
        ..CycleState::default()
    };
    let mut open_at_start: Vec<String> = Vec::new();
    for task in todo.open_tasks()? {
        // A milestone has no check and no worker; only tasks are the cycle's.
        if !task.is_milestone
            && gates::is_in_scope(&task, &scope_probe)
            && !open_at_start
                .iter()
                .any(|seen| seen.eq_ignore_ascii_case(&task.id))
        {
            open_at_start.push(task.id);
        }
    }

    let deferred_checks_pending = todo.pending_deferred_checks().unwrap_or_default();
    // Tasks numbered above this were created during the cycle (T-161). When todo
    // cannot tell, the field stays `None` and the cycle's tasks are as before.
    let start_max_task_id = todo.max_task_id().ok();

    // The cycle's changed files are measured from this commit (T-165).
    let start_sha = repo.head_sha()?;
    let plain_test = previous
        .after_cycle
        .test
        .filter(|run| run.outcome == StampOutcome::Pass && run.sha == start_sha)
        .filter(|run| {
            let clean_ignore = config.as_ref().map_or(&[][..], |c| c.clean_ignore());
            repo.stale_paths(&run.sha, clean_ignore)
                .is_ok_and(|paths| paths.is_empty())
        })
        .map(|run| PlainTest {
            sha: run.sha,
            at: run.at,
        });
    let now = Utc::now();
    let data = StartData {
        phase: PhaseKind::Code,
        cycle_id: format!("cycle-{}", now.format("%Y%m%dT%H%M%SZ")),
        started_at: now.to_rfc3339(),
        scope: ScopeData {
            only: only.clone(),
            exclude: exclude.clone(),
        },
        open_at_start: open_at_start.clone(),
        deferred_checks_pending,
        config: ConfigAcceptData::from(&accept),
        plain_test,
        warnings,
    };

    let agent_levels = accept.config.agent_levels.clone();
    let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "start", to_value(&data)?);
    let cycle_id = data.cycle_id.clone();
    let started_at = data.started_at.clone();
    store.mutate_locked_with_journal(entry, |state| {
        // Re-checked under the lock: another start may have won the race.
        refuse_active_cycle(state)?;
        *state = CycleState {
            phase: PhaseKind::Code,
            cycle_id: Some(cycle_id),
            started_at: Some(started_at),
            scope_only: only,
            scope_exclude: exclude,
            open_at_start,
            start_max_task_id,
            start_sha: Some(start_sha),
            agent_levels,
            test_rule,
            baseline: None,
            ..CycleState::default()
        };
        Ok(())
    })?;

    let human = render_start(&data);
    Ok(Report::new("start", to_value(&data)?, human).with_next(vec!["phase status".to_owned()]))
}

/// The IDs `phase run test` checks and `phase status` calls this cycle's: the
/// tasks open at start and dispatched ([`CycleState::cycle_task_ids`], DEC-038)
/// plus every task created during the cycle that is in its scope (T-161) and
/// either has a pending deferred check or is blocked, because a failed check
/// blocks its task (T-483). Tasks that are milestones or deferred
/// ([`gates::is_deferred`]) are left out. Both commands call this, so they agree.
pub fn cycle_check_ids<T>(state: &CycleState, todo: &T) -> Vec<String>
where
    T: TodoInspector + ?Sized,
{
    if state.start_max_task_id.is_none() {
        return state.cycle_task_ids();
    }
    let pending = todo.pending_deferred_checks().unwrap_or_default();
    cycle_check_ids_among(state, todo, &pending)
}

/// [`cycle_check_ids`] for a caller that already holds todo's pending deferred
/// checks. The blocked tasks come from `todo.open_tasks()`; when that fails,
/// none is added.
pub fn cycle_check_ids_among<T>(state: &CycleState, todo: &T, pending: &[String]) -> Vec<String>
where
    T: TodoInspector + ?Sized,
{
    let mut ids = state.cycle_task_ids();
    // Without a start maximum no task counts as created in the cycle.
    if state.start_max_task_id.is_none() {
        return ids;
    }
    // A task whose check failed is blocked, so it is no longer pending: the
    // blocked tasks of todo are candidates too (T-483).
    let blocked = todo
        .open_tasks()
        .unwrap_or_default()
        .into_iter()
        .filter(|task| task.status.eq_ignore_ascii_case("blocked"))
        .map(|task| task.id);
    for id in pending.iter().cloned().chain(blocked) {
        if ids.iter().any(|known| known.eq_ignore_ascii_case(&id))
            || !state.is_created_in_cycle(&id)
            || gates::is_deferred(&id, state)
        {
            continue;
        }
        // A task todo cannot show cannot be placed in the scope: leave it out.
        // A milestone has no check and no worker, so it is left out too.
        if todo
            .task(&id)
            .is_ok_and(|task| !task.is_milestone && gates::is_in_scope(&task, state))
        {
            ids.push(id);
        }
    }
    ids
}

/// Trims, drops duplicates (ignoring case) and rejects empty IDs.
fn normalize_ids(flag: &str, ids: &[String]) -> Result<Vec<String>, PhaseError> {
    let mut out: Vec<String> = Vec::new();
    for raw in ids {
        let id = raw.trim();
        if id.is_empty() {
            return Err(PhaseError::invalid_args(format!(
                "{flag} needs a task or milestone ID, got an empty value"
            )));
        }
        if !out.iter().any(|seen| seen.eq_ignore_ascii_case(id)) {
            out.push(id.to_owned());
        }
    }
    Ok(out)
}

/// Refuses while a cycle is active: its scope and config stay frozen until DONE.
fn refuse_active_cycle(state: &CycleState) -> Result<(), PhaseError> {
    if is_active(state.phase) {
        return Err(PhaseError::gate_refused(format!(
            "a cycle is already active in {}; its scope and accepted phase.toml stay frozen until it reaches DONE",
            state.phase
        ))
        .with_hint("finish the cycle with `phase advance`, or stop it with `phase off --reason \"<why>\"`")
        .with_fix("phase status"));
    }
    Ok(())
}

/// An `--only` entry must name a task or milestone todo knows, so a typo
/// cannot leave the cycle with an empty scope.
fn check_task_exists<T>(todo: &T, id: &str) -> Result<(), PhaseError>
where
    T: TodoInspector + ?Sized,
{
    match todo.task(id) {
        Ok(_) => Ok(()),
        Err(PhaseError::GateRefused { .. }) => Err(PhaseError::invalid_args(format!(
            "--only {id} is not a task or milestone in todo"
        ))
        .with_hint("check the ID with `todo list`")
        .with_fix(format!("todo show {id}"))),
        Err(other) => Err(other),
    }
}

fn render_start(data: &StartData) -> String {
    let mut lines = vec![format!(
        "Started cycle {} in {}.",
        data.cycle_id, data.phase
    )];
    lines.push(format!(
        "Scope: {}",
        scope_text(&data.scope.only, &data.scope.exclude)
    ));
    if data.open_at_start.is_empty() {
        lines.push("Open in-scope tasks: none".to_owned());
    } else {
        lines.push(format!(
            "Open in-scope tasks ({}): {}",
            data.open_at_start.len(),
            data.open_at_start.join(", ")
        ));
    }
    if let Some(first) = data.deferred_checks_pending.first() {
        lines.push(format!(
            "Deferred checks pending from tasks finished before this cycle ({}): {}; they are not run by phase run test unless deferred_checks = \"all\" (todo show {first})",
            data.deferred_checks_pending.len(),
            data.deferred_checks_pending.join(", ")
        ));
    }
    let config = &data.config;
    if config.first_accept {
        lines.push("Config: accepted phase.toml for the first time.".to_owned());
    } else if config.changes.is_empty() {
        lines.push("Config: accepted phase.toml is unchanged.".to_owned());
    } else {
        lines.push(format!(
            "Config: accepted {} stricter or neutral change(s):",
            config.changes.len()
        ));
        for change in &config.changes {
            lines.push(format!(
                "  [{}] {}: {}",
                change.kind.as_str(),
                change.key,
                change.summary
            ));
        }
    }
    if let Some(run) = &data.plain_test {
        lines.push(format!(
            "Information: a plain test run passed on this commit ({}) at {}. It gives no stamp.",
            run.sha.get(..7).unwrap_or(&run.sha),
            run.at
        ));
    }
    for warning in &data.warnings {
        lines.push(format!("warning: {warning}"));
    }
    lines.join("\n")
}

/// The human form of a cycle scope.
pub fn scope_text(only: &[String], exclude: &[String]) -> String {
    let base = if only.is_empty() {
        "all tasks".to_owned()
    } else {
        format!("only {}", only.join(", "))
    };
    if exclude.is_empty() {
        base
    } else {
        format!("{base}; excluding {}", exclude.join(", "))
    }
}

/// The variables a `test_cmd` names to test only the changed code (T-171). A
/// `test_cmd` that mentions one of them is not warned about.
const CHANGED_FILE_VARIABLES: [&str; 4] = [
    "PHASE_CHANGED_FILES",
    "PHASE_CHANGED_SINCE_LAST_RUN",
    "PHASE_CHANGED_SINCE",
    "PHASE_RERUN_STEPS",
];

/// Warnings about the config `phase start` and `phase status` read (T-171).
/// Under `test_scope = "changed"`, phase runs `test_cmd` itself, so the guard
/// never sees a `test_cmd` that runs the whole suite; this warns about it.
/// Empty when `test_cmd` is targeted, names a changed-file variable or the
/// scope is `all`. Only a warning: it never refuses.
///
/// Empty too when `rule_applies`: under the rule of DEC-079 ([`rule`]) such a
/// `test_cmd` is refused.
#[must_use]
pub fn config_warnings(config: &CompiledConfig, rule_applies: bool) -> Vec<String> {
    let mut warnings = Vec::new();
    if rule_applies {
        return warnings;
    }
    if let Some(reason) = whole_suite_test_cmd_reason(config) {
        warnings.push(format!(
            "test_cmd runs the whole suite ({reason}); give it PHASE_CHANGED_FILES to test only the changed code (README)"
        ));
    }
    warnings
}

/// Why the configured `test_cmd` runs the whole suite, when it does under
/// `test_scope = "changed"` and names no changed-file variable.
fn whole_suite_test_cmd_reason(config: &CompiledConfig) -> Option<String> {
    let test_cmd = config.raw.test_cmd.as_deref()?;
    if config.test_scope() != TestScope::Changed
        || CHANGED_FILE_VARIABLES
            .iter()
            .any(|name| test_cmd.contains(name))
    {
        return None;
    }
    let presets: Vec<StackPreset> = config
        .raw
        .presets
        .iter()
        .filter_map(|name| StackPreset::from_name(name))
        .collect();
    let starts = shell::command_starts(test_cmd).unwrap_or_else(|| vec![test_cmd.to_owned()]);
    starts
        .iter()
        .find_map(|start| whole_suite::whole_suite_reason(start, &presets))
}

// ---------------------------------------------------------------------------
// advance
// ---------------------------------------------------------------------------

/// What `phase advance` records and prints.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AdvanceData {
    /// The phase the cycle left.
    pub from: PhaseKind,
    /// The phase the cycle entered.
    pub to: PhaseKind,
    /// The highest todo task ID when LIVE_TEST began (set on entering LIVE_TEST).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_start_max_task_id: Option<u32>,
    /// How the cycle ended (set on entering DONE).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<CycleOutcome>,
    /// The finished cycle's time per phase (set on entering DONE).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_time: Option<CycleTimes>,
    /// Milliseconds spent waiting for the screen in the machine-wide queue.
    pub waited_ms: u64,
    /// Priority level in the machine-wide queue when not the default (5), on
    /// entering LIVE_TEST.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<u8>,
    /// The rules of the cycle that were loosened (set on entering DONE).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypassed: Option<Vec<Bypass>>,
}

fn advance<T, D>(
    args: &AdvanceArgs,
    repo: &Repo,
    todo: &T,
    dossier: &D,
    ctx: Option<&Ctx>,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let store = StateStore::from_repo(repo);
    let mut state = store.read_unlocked()?;
    refuse_without_cycle(state.phase)?;
    let mut config = cycle_config(repo)?.with_frozen_levels(&state.agent_levels);

    let mut to = gates::validate_advance(&state, &config, repo, todo, dossier)?;

    // Only BUILD -> LIVE_TEST waits for the screen (DEC-074). Never hold the
    // state lock while waiting, and check the gates again afterwards because
    // the repository or state may have changed during the wait.
    let turn = if to == PhaseKind::LiveTest
        && let Some(ctx) = ctx.filter(|ctx| !ctx.quiet)
    {
        let turn = take_turn(
            ctx,
            repo,
            &store,
            Target::LiveTest,
            args.no_wait,
            args.priority,
        )?;
        state = store.read_unlocked()?;
        refuse_without_cycle(state.phase)?;
        if state.phase != PhaseKind::Build {
            return Err(PhaseError::gate_refused(format!(
                "the phase state changed while waiting for the screen (now {}); nothing was advanced",
                state.phase
            ))
            .with_fix("phase status"));
        }
        config = cycle_config(repo)?.with_frozen_levels(&state.agent_levels);
        to = gates::validate_advance(&state, &config, repo, todo, dossier)?;
        Some(turn)
    } else {
        None
    };

    let live_start_max_task_id = if to == PhaseKind::LiveTest {
        Some(todo.max_task_id()?)
    } else {
        None
    };
    let outcome = if to == PhaseKind::Done {
        live_outcome(&state)
    } else {
        None
    };
    let waited_ms = turn.as_ref().map_or(0, |turn| turn.waited_ms);
    let priority = args
        .priority
        .filter(|&level| to == PhaseKind::LiveTest && level != DEFAULT_PRIORITY);

    let mut data = AdvanceData {
        from: state.phase,
        to,
        live_start_max_task_id,
        outcome,
        cycle_time: None,
        waited_ms,
        priority,
        bypassed: None,
    };
    let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "advance", to_value(&data)?);
    let checked_head = state.journal_head.clone();

    // Write the screen claim while holding the Live lane lock, before the
    // state becomes LIVE_TEST, then release the lane lock only after the state
    // change succeeds (DEC-074).
    let claimed = if to == PhaseKind::LiveTest
        && let Some(turn) = turn.as_ref()
        && let Some(cycle_id) = state.cycle_id.as_deref()
    {
        turn.claim_screen(repo.common_dir(), cycle_id)?
    } else {
        false
    };

    let mutated = store.mutate_locked_with_journal(entry, |current| {
        // The gates ran without the lock; refuse if anything moved since.
        if current.phase != data.from || current.journal_head != checked_head {
            return Err(PhaseError::gate_refused(format!(
                "the phase state changed while the gates were checked (now {}); nothing was advanced",
                current.phase
            ))
            .with_fix("phase advance"));
        }
        current.phase = to;
        if let Some(max) = live_start_max_task_id {
            current.live_start_max_task_id = Some(max);
        }
        if let Some(outcome) = outcome {
            current.outcome = Some(outcome);
        }
        Ok(())
    });
    if mutated.is_err()
        && claimed
        && let Some(turn) = turn.as_ref()
    {
        let _ = turn.unclaim_screen();
    }
    mutated?;
    drop(turn);

    if to == PhaseKind::Done {
        let entries = store.read_journal().ok();
        data.cycle_time = entries
            .as_deref()
            .and_then(|entries| timing::cycle_times(entries, Utc::now()).pop());
        data.bypassed = Some(entries.as_deref().map_or_else(Vec::new, bypassed));
    }

    let mut human = format!("Advanced {} -> {}.", data.from, data.to);
    if let Some(max) = data.live_start_max_task_id {
        human.push_str(&format!(
            "\nRecorded T-{max:03} as the highest todo task at the start of LIVE_TEST."
        ));
    }
    if let Some(outcome) = data.outcome {
        human.push_str(&format!("\nCycle outcome: {outcome}."));
    }
    if let Some(times) = &data.cycle_time {
        human.push_str(&format!("\nCycle time: {}", format_cycle_times(times)));
    }
    for line in bypass_lines(data.bypassed.as_deref().unwrap_or(&[])) {
        human.push('\n');
        human.push_str(&line);
    }
    Ok(Report::new("advance", to_value(&data)?, human).with_next(vec!["phase status".to_owned()]))
}

/// Refuses `advance` when no cycle is running.
fn refuse_without_cycle(phase: PhaseKind) -> Result<(), PhaseError> {
    match phase {
        PhaseKind::Off => Err(
            PhaseError::gate_refused("no active cycle; the phase is OFF")
                .with_hint("start a cycle first")
                .with_fix("phase start"),
        ),
        PhaseKind::Done => Err(PhaseError::gate_refused(
            "the cycle is already DONE; there is no phase after DONE",
        )
        .with_hint("start the next cycle")
        .with_fix("phase start")),
        _ => Ok(()),
    }
}

/// The accepted phase.toml frozen at `phase start` (DEC-017).
fn cycle_config(repo: &Repo) -> Result<CompiledConfig, PhaseError> {
    accepted::load_accepted(repo)?.ok_or_else(|| {
        PhaseError::config_error("no accepted phase.toml; the cycle has no frozen config")
            .with_hint(
                "stop this cycle with `phase off --reason \"<why>\"`, then run `phase start`",
            )
            .with_fix("phase start")
    })
}

/// The DONE outcome the live stamp implies (DEC-018).
fn live_outcome(state: &CycleState) -> Option<CycleOutcome> {
    state.live_stamp.as_ref().map(|stamp| match stamp.outcome {
        StampOutcome::Pass => CycleOutcome::Clean,
        StampOutcome::Fail => CycleOutcome::BugsFiled,
    })
}

// ---------------------------------------------------------------------------
// back
// ---------------------------------------------------------------------------

/// What `phase back` records and prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackData {
    /// The phase the cycle left.
    pub from: PhaseKind,
    /// Always `CODE`.
    pub to: PhaseKind,
    /// Why the cycle went back, when given.
    pub reason: Option<String>,
    /// The stamps that were cleared.
    pub cleared: Vec<String>,
}

fn back(args: &BackArgs, repo: &Repo) -> Result<Report, PhaseError> {
    let reason = clean_reason(args.reason.as_deref());
    let store = StateStore::from_repo(repo);
    let state = store.read_unlocked()?;
    refuse_back_from(state.phase)?;

    let data = BackData {
        from: state.phase,
        to: PhaseKind::Code,
        reason,
        cleared: present_stamps(&state),
    };
    let entry = JournalEntry::new(ORCHESTRATOR_ACTOR, "back", to_value(&data)?);
    store.mutate_locked_with_journal(entry, |current| {
        if current.phase != data.from {
            refuse_back_from(current.phase)?;
        }
        current.phase = PhaseKind::Code;
        clear_stamps(current);
        Ok(())
    })?;

    let mut human = format!("Back from {} to CODE.", data.from);
    if let Some(reason) = &data.reason {
        human.push_str(&format!("\nReason: {reason}"));
    }
    if data.cleared.is_empty() {
        human.push_str("\nNo stamps to clear.");
    } else {
        human.push_str(&format!("\nCleared stamps: {}", data.cleared.join(", ")));
    }
    Ok(Report::new("back", to_value(&data)?, human).with_next(vec!["phase status".to_owned()]))
}

/// `back` is for TEST, BUILD and LIVE_TEST.
fn refuse_back_from(phase: PhaseKind) -> Result<(), PhaseError> {
    match phase {
        PhaseKind::Test | PhaseKind::Build | PhaseKind::LiveTest => Ok(()),
        PhaseKind::Code => {
            Err(PhaseError::gate_refused("the cycle is already in CODE").with_fix("phase status"))
        }
        PhaseKind::Off => Err(
            PhaseError::gate_refused("no active cycle; the phase is OFF").with_fix("phase start"),
        ),
        PhaseKind::Done => Err(PhaseError::gate_refused(
            "the cycle is DONE and cannot go back; start a new cycle instead",
        )
        .with_fix("phase start")),
    }
}

/// The names of the stamps set in `state`.
fn present_stamps(state: &CycleState) -> Vec<String> {
    [
        ("test", state.test_stamp.is_some()),
        ("build", state.build_stamp.is_some()),
        ("live-check", state.live_stamp.is_some()),
    ]
    .into_iter()
    .filter(|(_, present)| *present)
    .map(|(name, _)| name.to_owned())
    .collect()
}

/// Clears every stamp and what depends on them.
fn clear_stamps(state: &mut CycleState) {
    state.test_stamp = None;
    state.build_stamp = None;
    state.live_stamp = None;
    state.live_start_max_task_id = None;
    state.outcome = None;
}

/// A trimmed, non-empty reason.
fn clean_reason(reason: Option<&str>) -> Option<String> {
    reason
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

// ---------------------------------------------------------------------------
// set (owner only)
// ---------------------------------------------------------------------------

/// What `phase set` records and prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SetData {
    /// The phase before the override.
    pub from: PhaseKind,
    /// The forced phase.
    pub to: PhaseKind,
    /// The owner's reason.
    pub reason: String,
    /// Always true: the gates were skipped.
    pub forced: bool,
    /// Notes for the owner — missing stamps the forced phase still needs
    /// (GitHub #22) and whether another project already has the screen
    /// (DEC-074) — one report line each.
    pub warnings: Vec<String>,
    /// The highest todo task ID recorded on entering LIVE_TEST.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_start_max_task_id: Option<u32>,
    /// The outcome recorded on entering DONE, when a live stamp exists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<CycleOutcome>,
}

/// Result of trying to claim the screen without waiting for
/// `phase set live-test --force` (DEC-074).
#[derive(Debug)]
pub struct ForcedScreenClaim {
    /// Held Live lane guard when the lane was free; drop after the state change.
    guard: Option<QueueGuard>,
    /// True when this call wrote or confirmed a screen claim.
    claimed: bool,
    /// One-line note naming the project that has the screen when it was not free.
    pub note: Option<String>,
}

impl ForcedScreenClaim {
    /// True when this call wrote or confirmed a screen claim.
    pub fn claimed(&self) -> bool {
        self.claimed
    }

    /// Takes back a newly written claim if the state change failed.
    fn unclaim(&self) {
        if self.claimed
            && let Some(guard) = &self.guard
        {
            let _ = guard.unclaim_screen();
        }
    }
}

/// Tries to claim the screen on `queue` without waiting, for
/// `phase set live-test --force` (DEC-074). When the Live lane is free, it
/// claims the screen for `cycle_id` (if any) and returns the held guard so the
/// caller can update the state before releasing the lane. Otherwise it returns
/// one note naming the project that holds the screen.
pub fn claim_screen_for_forced_live_test(
    queue: &Queue,
    repo: &Repo,
    cycle_id: Option<&str>,
) -> Result<ForcedScreenClaim, PhaseError> {
    let request = Request {
        target: Target::LiveTest,
        repo_root: repo.root().to_path_buf(),
        expected_ms: None,
        alone: false,
        expected_peak_bytes: None,
    };
    match queue.acquire(&request, false, |_| {}) {
        Ok(guard) => {
            let claimed = match cycle_id {
                Some(cycle_id) => guard.claim_screen(repo.common_dir(), cycle_id)?,
                None => false,
            };
            Ok(ForcedScreenClaim {
                guard: Some(guard),
                claimed,
                note: None,
            })
        }
        Err(PhaseError::LockBusy { .. }) => {
            let live = queue.snapshot().live;
            if live
                .claim
                .as_ref()
                .is_some_and(|claim| claim.repo_root == repo.root())
            {
                return Ok(ForcedScreenClaim {
                    guard: None,
                    claimed: false,
                    note: None,
                });
            }
            let holder = live
                .claim
                .as_ref()
                .or(live.holder.as_ref())
                .or(live.waiting.first());
            let note = match holder {
                Some(entry) => format!(
                    "note: {} has the screen; this project did not claim it.",
                    entry.project
                ),
                None => "note: another project has the screen; this project did not claim it."
                    .to_owned(),
            };
            Ok(ForcedScreenClaim {
                guard: None,
                claimed: false,
                note: Some(note),
            })
        }
        Err(other) => Err(other),
    }
}

/// The exact command for `args`.
pub fn set_owner_command(args: &SetArgs) -> String {
    let phase = match args.phase {
        PhaseName::Code => "code",
        PhaseName::Test => "test",
        PhaseName::Build => "build",
        PhaseName::LiveTest => "live-test",
        PhaseName::Done => "done",
    };
    let reason = clean_reason(args.reason.as_deref())
        .map_or_else(|| "<why>".to_owned(), |text| text.replace('"', "'"));
    format!("phase set {phase} --force --reason \"{reason}\"")
}

fn set<T>(args: &SetArgs, repo: &Repo, todo: &T, ctx: Option<&Ctx>) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let owner_command = set_owner_command(args);
    if !args.force {
        return Err(
            PhaseError::invalid_args("phase set skips the gates and needs --force")
                .with_hint("to move forward through the gates, run `phase advance`")
                .with_fix(owner_command),
        );
    }
    let reason = clean_reason(args.reason.as_deref());
    // A worker is refused first; a missing reason is refused below, at a
    // terminal too.
    let given = reason.as_deref().unwrap_or("none");
    let permit = owner::authorize("set", &owner_command, repo.root(), Some(given))?;
    let Some(reason) = reason else {
        return Err(
            PhaseError::invalid_args("phase set needs --reason <why>").with_fix(owner_command)
        );
    };

    apply_set(
        phase_kind(args.phase),
        reason,
        repo,
        todo,
        ctx.filter(|ctx| !ctx.quiet).map(|_| Queue::from_env()),
        permit.actor,
    )
}

fn apply_set<T>(
    to: PhaseKind,
    reason: String,
    repo: &Repo,
    todo: &T,
    queue: Option<Queue>,
    actor: &str,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let store = StateStore::from_repo(repo);
    let state = store.read_unlocked()?;
    let live_start_max_task_id = if to == PhaseKind::LiveTest && state.phase != PhaseKind::LiveTest
    {
        Some(todo.max_task_id()?)
    } else {
        None
    };
    let outcome = if to == PhaseKind::Done {
        live_outcome(&state)
    } else {
        None
    };

    let screen = match (to == PhaseKind::LiveTest, queue.as_ref()) {
        (true, Some(queue)) => Some(claim_screen_for_forced_live_test(
            queue,
            repo,
            state.cycle_id.as_deref(),
        )?),
        _ => None,
    };

    let mut warnings = forced_set_notes(repo, &state, to);
    if let Some(note) = screen.as_ref().and_then(|claim| claim.note.clone()) {
        warnings.push(note);
    }

    let data = SetData {
        from: state.phase,
        to,
        reason,
        forced: true,
        warnings,
        live_start_max_task_id,
        outcome,
    };
    let entry = JournalEntry::new(actor, "set", to_value(&data)?);
    let mutated = store.mutate_locked_with_journal(entry, |current| {
        current.phase = to;
        if to == PhaseKind::Code {
            clear_stamps(current);
        }
        if let Some(max) = live_start_max_task_id {
            current.live_start_max_task_id = Some(max);
        }
        if to == PhaseKind::Done {
            current.outcome = outcome;
        }
        Ok(())
    });
    if mutated.is_err()
        && state.phase != PhaseKind::LiveTest
        && let Some(claim) = &screen
    {
        claim.unclaim();
    }
    mutated?;
    drop(screen);

    let mut human = format!(
        "Forced {} -> {}.\nReason: {}",
        data.from, data.to, data.reason
    );
    for note in &data.warnings {
        human.push('\n');
        human.push_str(note);
    }
    Ok(Report::new("set", to_value(&data)?, human).with_next(vec!["phase status".to_owned()]))
}

/// The line that says BUILD lacks a fresh passing test stamp (GitHub #22).
const TEST_NOTE: &str =
    "note: there is no fresh passing test stamp; phase run build refuses without one.";

/// How to get a fresh passing test stamp.
const TEST_FIX: &str = "to get one: phase set test --force --reason \"<why>\", then phase run test (green), then phase advance";

/// The line that says LIVE_TEST or DONE lacks a fresh passing build stamp.
const BUILD_NOTE: &str =
    "note: there is no fresh passing build stamp; phase run live-check refuses without one.";

/// How to get a fresh passing build stamp.
const BUILD_FIX: &str = "to get one: phase set build --force --reason \"<why>\", then phase run build (green), then phase advance";

/// The notes `phase set --force` prints for the stamps the forced phase still
/// needs (GitHub #22), so the owner learns why the next `run` refuses. BUILD
/// needs a fresh passing test stamp (`run build`); LIVE_TEST and DONE also need
/// a fresh passing build stamp (`run live-check`). Each entry is one report
/// line. Read-only, and empty when nothing is missing.
#[must_use]
pub fn forced_set_notes(repo: &Repo, state: &CycleState, to: PhaseKind) -> Vec<String> {
    let needs_test = matches!(to, PhaseKind::Build | PhaseKind::LiveTest | PhaseKind::Done);
    let needs_build = matches!(to, PhaseKind::LiveTest | PhaseKind::Done);
    let clean_ignore = clean_ignore_for(repo);
    let mut notes = Vec::new();
    if needs_test && !has_fresh_pass(repo, state.test_stamp.as_ref(), &clean_ignore) {
        notes.push(TEST_NOTE.to_owned());
        notes.push(TEST_FIX.to_owned());
    }
    if needs_build && !has_fresh_pass(repo, state.build_stamp.as_ref(), &clean_ignore) {
        notes.push(BUILD_NOTE.to_owned());
        notes.push(BUILD_FIX.to_owned());
    }
    notes
}

/// True when `stamp` passed and is still fresh (DEC-019). This is the test the
/// `run build` and `run live-check` refusals apply, so the note appears exactly
/// when the next run would refuse.
fn has_fresh_pass(repo: &Repo, stamp: Option<&Stamp>, clean_ignore: &[String]) -> bool {
    stamp.is_some_and(|stamp| {
        stamp.outcome == StampOutcome::Pass && repo.is_fresh(&stamp.sha, clean_ignore)
    })
}

/// The `clean_ignore` paths of the accepted phase.toml, or the defaults when no
/// accepted copy can be read: the owner's override must still run.
fn clean_ignore_for(repo: &Repo) -> Vec<String> {
    accepted::load_accepted(repo)
        .ok()
        .flatten()
        .map(|config| config.clean_ignore().to_vec())
        .unwrap_or_else(|| {
            DEFAULT_CLEAN_IGNORE
                .iter()
                .map(|path| (*path).to_owned())
                .collect()
        })
}

// ---------------------------------------------------------------------------
// off (owner only)
// ---------------------------------------------------------------------------

/// What `phase off` records and prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OffData {
    /// The phase before enforcement was paused.
    pub from: PhaseKind,
    /// Always `OFF`.
    pub to: PhaseKind,
    /// False when enforcement was already off and nothing changed.
    pub changed: bool,
}

fn off(args: &OffArgs, repo: &Repo) -> Result<Report, PhaseError> {
    let permit = owner::authorize(
        "off",
        OFF_OWNER_COMMAND,
        repo.root(),
        args.reason.as_deref(),
    )?;
    let store = StateStore::from_repo(repo);
    let state = store.read_unlocked()?;
    if state.phase == PhaseKind::Off {
        let data = OffData {
            from: PhaseKind::Off,
            to: PhaseKind::Off,
            changed: false,
        };
        return Ok(Report::new(
            "off",
            to_value(&data)?,
            "Enforcement is already off.",
        ));
    }

    let data = OffData {
        from: state.phase,
        to: PhaseKind::Off,
        changed: true,
    };
    let mut details = to_value(&data)?;
    details["reason"] = serde_json::json!(permit.reason);
    let entry = JournalEntry::new(permit.actor, "off", details);
    store.mutate_locked_with_journal(entry, |current| {
        current.phase = PhaseKind::Off;
        Ok(())
    })?;

    let human = permit.with_reason_line(format!("Enforcement is off (was {}).", data.from));
    Ok(Report::new("off", to_value(&data)?, human).with_next(vec!["phase start".to_owned()]))
}

// ---------------------------------------------------------------------------
// log
// ---------------------------------------------------------------------------

/// What `phase log` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogData {
    /// Number of entries in the journal.
    pub total: usize,
    /// The `--limit` that was applied.
    pub limit: usize,
    /// The newest entries, oldest first.
    pub entries: Vec<JournalEntry>,
    /// Whether state and journal verify against the hash chain.
    pub integrity_ok: bool,
    /// Every integrity mismatch found.
    pub mismatches: Vec<String>,
}

/// What `phase log --cycles` prints.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogCyclesData {
    /// Number of cycles in the journal.
    pub total: usize,
    /// The `--limit` that was applied.
    pub limit: usize,
    /// The newest cycles, oldest first.
    pub cycles: Vec<CycleTimes>,
    /// Whether state and journal verify against the hash chain.
    pub integrity_ok: bool,
    /// Every integrity mismatch found.
    pub mismatches: Vec<String>,
}

fn log(args: &LogArgs, repo: &Repo) -> Result<Report, PhaseError> {
    let store = StateStore::from_repo(repo);
    let mut entries = store.read_journal()?;
    let mismatches = integrity::diagnose(&store)?;
    if args.cycles {
        let mut cycles = timing::cycle_times(&entries, Utc::now());
        let total = cycles.len();
        let cycles = cycles.split_off(total.saturating_sub(args.limit));
        let data = LogCyclesData {
            total,
            limit: args.limit,
            integrity_ok: mismatches.is_empty(),
            mismatches,
            cycles,
        };
        let human = render_log_cycles(&data, &entries);
        let mut report = Report::new("log", to_value(&data)?, human);
        if !data.integrity_ok {
            report = report.with_next(vec!["phase repair --reason \"<why>\"".to_owned()]);
        }
        return Ok(report);
    }

    let total = entries.len();
    let entries = entries.split_off(total.saturating_sub(args.limit));

    let data = LogData {
        total,
        limit: args.limit,
        integrity_ok: mismatches.is_empty(),
        mismatches,
        entries,
    };
    let human = render_log(&data);
    let mut report = Report::new("log", to_value(&data)?, human);
    if !data.integrity_ok {
        report = report.with_next(vec!["phase repair --reason \"<why>\"".to_owned()]);
    }
    Ok(report)
}

/// Formats one cycle's four phase durations and total; marks `current` with
/// `(now)` while the cycle is still running, and adds `waited <time>` only
/// when queue wait time is above 0.
pub fn format_cycle_times(times: &CycleTimes) -> String {
    let part = |phase: PhaseKind, seconds: f64| {
        let dur = timing::format_duration(seconds);
        if times.current == Some(phase) {
            format!("{phase} {dur} (now)")
        } else {
            format!("{phase} {dur}")
        }
    };
    let mut text = format!(
        "{} · {} · {} · {} · total {}",
        part(PhaseKind::Code, times.code_seconds),
        part(PhaseKind::Test, times.test_seconds),
        part(PhaseKind::Build, times.build_seconds),
        part(PhaseKind::LiveTest, times.live_test_seconds),
        timing::format_duration(times.total_seconds),
    );
    if times.waited_seconds > 0.0 {
        text.push_str(&format!(
            " · waited {}",
            timing::format_duration(times.waited_seconds)
        ));
    }
    text
}

fn render_log_cycles(data: &LogCyclesData, entries: &[JournalEntry]) -> String {
    let mut lines: Vec<String> = Vec::new();
    if data.cycles.is_empty() {
        lines.push("No cycles in the journal.".to_owned());
    } else {
        lines.push(format!(
            "Cycles: newest {} of {} cycles",
            data.cycles.len(),
            data.total
        ));
        for cycle in &data.cycles {
            let started = format_utc_minutes(&cycle.started_at);
            let mut phases = format!(
                "CODE {} · TEST {} · BUILD {} · LIVE_TEST {} · total {}",
                timing::format_duration(cycle.code_seconds),
                timing::format_duration(cycle.test_seconds),
                timing::format_duration(cycle.build_seconds),
                timing::format_duration(cycle.live_test_seconds),
                timing::format_duration(cycle.total_seconds),
            );
            if cycle.waited_seconds > 0.0 {
                phases.push_str(&format!(
                    " · waited {}",
                    timing::format_duration(cycle.waited_seconds)
                ));
            }
            let runs = format!(
                "tests {}, builds {}, live {}",
                cycle.test_runs, cycle.build_runs, cycle.live_check_runs
            );
            let suffix = if let Some(phase) = cycle.current {
                format!("  (running, in {phase})")
            } else if cycle
                .ended_at
                .as_deref()
                .is_some_and(|at| ended_by_off(entries, at))
            {
                "  (off)".to_owned()
            } else {
                String::new()
            };
            lines.push(format!("  {started}  {phases}  {runs}{suffix}"));
        }
    }
    if data.integrity_ok {
        lines.push("Integrity: ok".to_owned());
    } else {
        lines.push(format!(
            "Integrity: {} mismatch(es); run `phase repair --reason \"<why>\"`:",
            data.mismatches.len()
        ));
        for mismatch in &data.mismatches {
            lines.push(format!("  - {mismatch}"));
        }
    }
    lines.join("\n")
}

fn format_utc_minutes(rfc3339: &str) -> String {
    DateTime::parse_from_rfc3339(rfc3339).map_or_else(
        |_| rfc3339.to_owned(),
        |time| {
            time.with_timezone(&Utc)
                .format("%Y-%m-%d %H:%M UTC")
                .to_string()
        },
    )
}

fn ended_by_off(entries: &[JournalEntry], ended_at: &str) -> bool {
    let target = DateTime::parse_from_rfc3339(ended_at)
        .ok()
        .map(|time| time.with_timezone(&Utc));
    entries.iter().any(|entry| {
        let same_time = match target {
            Some(at) => DateTime::parse_from_rfc3339(&entry.at)
                .ok()
                .is_some_and(|entry_at| entry_at.with_timezone(&Utc) == at),
            None => entry.at == ended_at,
        };
        same_time
            && (entry.action == "off"
                || entry.details.get("to").and_then(Value::as_str) == Some("OFF"))
    })
}

fn render_log(data: &LogData) -> String {
    let mut lines: Vec<String> = Vec::new();
    if data.entries.is_empty() {
        lines.push("The journal is empty.".to_owned());
    } else {
        lines.push(format!(
            "Journal: newest {} of {} entries",
            data.entries.len(),
            data.total
        ));
        for entry in &data.entries {
            let mut line = format!("  {}  {}  {}", entry.at, entry.agent, entry.action);
            let details = details_text(&entry.details);
            if !details.is_empty() {
                line.push_str("  ");
                line.push_str(&details);
            }
            lines.push(line);
        }
    }
    if data.integrity_ok {
        lines.push("Integrity: ok".to_owned());
    } else {
        lines.push(format!(
            "Integrity: {} mismatch(es); run `phase repair --reason \"<why>\"`:",
            data.mismatches.len()
        ));
        for mismatch in &data.mismatches {
            lines.push(format!("  - {mismatch}"));
        }
    }
    lines.join("\n")
}

/// Compact one-line JSON of a journal payload; empty for null or `{}`.
fn details_text(details: &Value) -> String {
    match details {
        Value::Null => String::new(),
        Value::Object(map) if map.is_empty() => String::new(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Serializes report or journal data.
fn to_value<S: Serialize>(data: &S) -> Result<Value, PhaseError> {
    serde_json::to_value(data)
        .map_err(|err| PhaseError::command_failed(format!("cannot encode the report: {err}")))
}

/// The unique fix commands of a list, in order.
pub fn unique(commands: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    commands
        .into_iter()
        .filter(|command| seen.insert(command.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn phase_names_map_to_phase_kinds() {
        assert_eq!(phase_kind(PhaseName::Code), PhaseKind::Code);
        assert_eq!(phase_kind(PhaseName::Test), PhaseKind::Test);
        assert_eq!(phase_kind(PhaseName::Build), PhaseKind::Build);
        assert_eq!(phase_kind(PhaseName::LiveTest), PhaseKind::LiveTest);
        assert_eq!(phase_kind(PhaseName::Done), PhaseKind::Done);
    }

    #[test]
    fn ids_are_trimmed_and_deduplicated_ignoring_case() {
        let ids = vec![" T-001 ".to_owned(), "t-001".to_owned(), "T-002".to_owned()];
        assert_eq!(
            normalize_ids("--only", &ids).ok(),
            Some(vec!["T-001".to_owned(), "T-002".to_owned()])
        );
        let empty = vec!["  ".to_owned()];
        assert_eq!(
            normalize_ids("--only", &empty).err().map(|err| err.code()),
            Some("invalid_args")
        );
    }

    #[test]
    fn owner_command_for_set_quotes_the_reason() {
        let args = SetArgs {
            phase: PhaseName::LiveTest,
            force: true,
            reason: Some("ship \"now\"".to_owned()),
        };
        assert_eq!(
            set_owner_command(&args),
            "phase set live-test --force --reason \"ship 'now'\""
        );
        let bare = SetArgs {
            phase: PhaseName::Code,
            force: false,
            reason: None,
        };
        assert_eq!(
            set_owner_command(&bare),
            "phase set code --force --reason \"<why>\""
        );
    }

    #[test]
    fn scope_text_names_only_and_exclude() {
        assert_eq!(scope_text(&[], &[]), "all tasks");
        assert_eq!(
            scope_text(&["T-1".to_owned()], &["T-2".to_owned()]),
            "only T-1; excluding T-2"
        );
    }

    #[test]
    fn details_text_skips_empty_payloads() {
        assert_eq!(details_text(&Value::Null), "");
        assert_eq!(details_text(&json!({})), "");
        assert_eq!(details_text(&json!({"a": 1})), "{\"a\":1}");
    }

    #[test]
    fn unique_keeps_first_occurrence_order() {
        let out = unique(vec!["b".to_owned(), "a".to_owned(), "b".to_owned()]);
        assert_eq!(out, vec!["b".to_owned(), "a".to_owned()]);
    }

    struct EmptyTodo;

    impl TodoInspector for EmptyTodo {
        fn task(&self, id: &str) -> Result<crate::todo_cli::TaskInfo, PhaseError> {
            Err(PhaseError::gate_refused(format!("unknown {id}")))
        }

        fn open_tasks(&self) -> Result<Vec<crate::todo_cli::TaskInfo>, PhaseError> {
            Ok(Vec::new())
        }

        fn max_task_id(&self) -> Result<u32, PhaseError> {
            Ok(4)
        }
    }

    fn init_temp_repo(dir: &std::path::Path, name: &str) -> Repo {
        let root = dir.join(name);
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(root.join("phase.toml"), "live_check_cmd = \"echo ok\"\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "init"]);
        Repo::discover(&root).unwrap()
    }

    #[test]
    fn apply_set_live_test_claims_free_screen_and_notes_taken_screen() {
        let tmp = tempfile::tempdir().unwrap();
        let queue = Queue::at(tmp.path().join("queue"));
        let alpha = init_temp_repo(tmp.path(), "alpha");
        let beta = init_temp_repo(tmp.path(), "beta");

        for (repo, cycle_id) in [(&alpha, "c-alpha"), (&beta, "c-beta")] {
            let store = StateStore::from_repo(repo);
            let head = repo.head_sha().unwrap();
            let pass = Stamp {
                sha: head,
                at: Utc::now().to_rfc3339(),
                command: "ok".to_owned(),
                exit_code: 0,
                outcome: StampOutcome::Pass,
            };
            store
                .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |s| {
                    s.phase = PhaseKind::Build;
                    s.cycle_id = Some(cycle_id.to_owned());
                    s.test_stamp = Some(pass.clone());
                    s.build_stamp = Some(pass);
                    Ok(())
                })
                .unwrap();
        }

        // Free screen: alpha claims it and prints no screen note.
        let alpha_report = apply_set(
            PhaseKind::LiveTest,
            "manual live check".to_owned(),
            &alpha,
            &EmptyTodo,
            Some(queue.clone()),
            "owner",
        )
        .unwrap();
        assert_eq!(alpha_report.data["warnings"], json!([]));
        assert!(!alpha_report.human.contains("has the screen"));
        let claim = queue.snapshot().live.claim.unwrap();
        assert_eq!(claim.project, "alpha");

        // Taken screen: beta never waits, prints one note naming alpha, keeps alpha's claim.
        let beta_report = apply_set(
            PhaseKind::LiveTest,
            "check alongside".to_owned(),
            &beta,
            &EmptyTodo,
            Some(queue.clone()),
            "owner",
        )
        .unwrap();
        assert_eq!(
            beta_report.data["warnings"],
            json!(["note: alpha has the screen; this project did not claim it."])
        );
        assert!(
            beta_report
                .human
                .contains("note: alpha has the screen; this project did not claim it."),
            "{}",
            beta_report.human
        );
        assert_eq!(
            StateStore::from_repo(&beta).read_unlocked().unwrap().phase,
            PhaseKind::LiveTest
        );
        assert_eq!(queue.snapshot().live.claim.unwrap().project, "alpha");

        // Quiet / no-queue caller claims nothing even when the screen is free.
        queue.remove_screen_claim().unwrap();
        let gamma = init_temp_repo(tmp.path(), "gamma");
        StateStore::from_repo(&gamma)
            .mutate_locked_with_journal(JournalEntry::new("test", "setup", json!({})), |s| {
                s.phase = PhaseKind::Build;
                s.cycle_id = Some("c-gamma".to_owned());
                Ok(())
            })
            .unwrap();
        apply_set(
            PhaseKind::LiveTest,
            "quiet override".to_owned(),
            &gamma,
            &EmptyTodo,
            None,
            "owner",
        )
        .unwrap();
        assert_eq!(queue.snapshot().live.claim, None);
    }
}
