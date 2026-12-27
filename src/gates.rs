//! Deterministic transition gate validators for all four phase boundaries
//! (`CODE -> TEST`, `TEST -> BUILD`, `BUILD -> LIVE_TEST`, `LIVE_TEST -> DONE`)
//! (DEC-016, DEC-017, DEC-018, DEC-019).
//!
//! Every gate fails closed:
//! 1. State and journal hash-chain integrity must verify ([`integrity::verify`]).
//! 2. The phase guard hook must be installed for Claude Code, and for
//!    Antigravity whenever `[agents]` lists an Antigravity worker
//!    ([`hookcheck::is_installed`]).
//! 3. All phase-specific conditions for the current boundary must hold.
//!
//! An integrity mismatch returns [`PhaseError::IntegrityError`] (with fix
//! `phase repair`). Every other unmet condition is collected and returned
//! together in a single [`PhaseError::GateRefused`] error along with its fix
//! command.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{CompiledConfig, Runner};
use crate::dossier_cli::DossierCli;
use crate::error::PhaseError;
use crate::git::{Repo, UnmergedWorktree, is_clean_ignored, normalize_path};
use crate::hookcheck::{self, Harness};
use crate::integrity;
use crate::runner::{RunOptions, run_shell};
use crate::state::{CycleState, DispatchRecord, PhaseKind, Stamp, StampOutcome, StateStore};
use crate::todo_cli::{TaskInfo, TodoCli};

/// One unmet condition blocking a phase transition, paired with its fix command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateBlocker {
    /// Human-readable description of the unmet condition.
    pub reason: String,
    /// Exact command that resolves this condition.
    pub fix: String,
}

impl GateBlocker {
    /// Creates a new [`GateBlocker`].
    pub fn new(reason: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            fix: fix.into(),
        }
    }
}

/// Result of evaluating transition gates: blocking conditions and non-blocking notes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateReport {
    /// Unmet conditions that refuse the phase transition.
    pub blockers: Vec<GateBlocker>,
    /// Non-blocking informational notes (for example, unmerged linked worktrees
    /// not started by `phase dispatch`, DEC-026).
    pub notes: Vec<String>,
}

/// Git repository inspection surface required by transition gates.
///
/// Implemented for [`Repo`] in production; tests can supply a fake or a real
/// temporary repository.
pub trait GitInspector {
    /// Absolute path to the working tree root (where `.claude/` and `.agents/` live).
    fn root(&self) -> &Path;

    /// Absolute path to the shared git common directory (where `phase/` state lives).
    fn common_dir(&self) -> &Path;

    /// Currently checked-out branch name, or `None` when HEAD is detached.
    fn current_branch(&self) -> Result<Option<String>, PhaseError>;

    /// Dirty paths relative to the working tree root.
    fn dirty_paths(&self) -> Result<Vec<String>, PhaseError>;

    /// Paths that make a stamp at `stamp_sha` stale: changed since `stamp_sha`
    /// or currently dirty, excluding `clean_ignore` (DEC-019).
    fn stale_paths(
        &self,
        stamp_sha: &str,
        clean_ignore: &[String],
    ) -> Result<Vec<String>, PhaseError>;

    /// Worktrees whose checked-out commit is not an ancestor of `target`.
    fn unmerged_worktree_branches(&self, target: &str)
    -> Result<Vec<UnmergedWorktree>, PhaseError>;
}

impl GitInspector for Repo {
    fn root(&self) -> &Path {
        Repo::root(self)
    }

    fn common_dir(&self) -> &Path {
        Repo::common_dir(self)
    }

    fn current_branch(&self) -> Result<Option<String>, PhaseError> {
        Repo::current_branch(self)
    }

    fn dirty_paths(&self) -> Result<Vec<String>, PhaseError> {
        Repo::dirty_paths(self)
    }

    fn stale_paths(
        &self,
        stamp_sha: &str,
        clean_ignore: &[String],
    ) -> Result<Vec<String>, PhaseError> {
        Repo::stale_paths(self, stamp_sha, clean_ignore)
    }

    fn unmerged_worktree_branches(
        &self,
        target: &str,
    ) -> Result<Vec<UnmergedWorktree>, PhaseError> {
        Repo::unmerged_worktree_branches(self, target)
    }
}

/// Task tracker inspection surface required by transition gates.
///
/// Implemented for [`TodoCli`] in production; tests can supply a fake without
/// requiring a real `todo` binary or `TODO.md`.
pub trait TodoInspector {
    /// Fetches a single task by ID.
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError>;

    /// Lists all active work tasks (`open`, `claimed`, or `blocked`).
    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError>;

    /// Returns the highest numeric task ID across all statuses.
    fn max_task_id(&self) -> Result<u32, PhaseError>;

    /// IDs of the done tasks whose deferred verify check has not run yet,
    /// sorted (DEC-030). Defaults to empty when the backend cannot tell.
    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        Ok(Vec::new())
    }

    /// Tasks known to have been finished during the active cycle.
    ///
    /// Defaults to empty when the backend does not expose per-cycle completions;
    /// tasks referenced in `state.dispatches`, `state.scope_only` and
    /// `state.open_at_start` are always queried via [`Self::task`].
    fn finished_this_cycle(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        Ok(Vec::new())
    }
}

impl TodoInspector for TodoCli {
    fn task(&self, id: &str) -> Result<TaskInfo, PhaseError> {
        TodoCli::task(self, id)
    }

    fn open_tasks(&self) -> Result<Vec<TaskInfo>, PhaseError> {
        TodoCli::open_tasks(self)
    }

    fn max_task_id(&self) -> Result<u32, PhaseError> {
        TodoCli::max_task_id(self)
    }

    fn pending_deferred_checks(&self) -> Result<Vec<String>, PhaseError> {
        TodoCli::pending_deferred_checks(self)
    }
}

/// Dossier inspection surface required by the `LIVE_TEST -> DONE` gate (DEC-027).
///
/// Implemented for [`DossierCli`] in production; tests can supply a fake without
/// requiring a real `dossier` binary or `DOSSIER/` folder. There is no default
/// implementation: a backend that cannot answer must return an error so the
/// gate fails closed.
pub trait DossierInspector {
    /// IDs of the dossier findings linked to todo task `id`, of any status
    /// (drafts included).
    fn findings_for_task(&self, id: &str) -> Result<Vec<String>, PhaseError>;
}

impl DossierInspector for DossierCli {
    fn findings_for_task(&self, id: &str) -> Result<Vec<String>, PhaseError> {
        DossierCli::findings_for_task(self, id)
    }
}

/// Returns the next phase in the `CODE -> TEST -> BUILD -> LIVE_TEST -> DONE`
/// delivery cycle, or `None` when no forward transition exists (`OFF` or `DONE`).
pub const fn next_phase(current: PhaseKind) -> Option<PhaseKind> {
    match current {
        PhaseKind::Code => Some(PhaseKind::Test),
        PhaseKind::Test => Some(PhaseKind::Build),
        PhaseKind::Build => Some(PhaseKind::LiveTest),
        PhaseKind::LiveTest => Some(PhaseKind::Done),
        PhaseKind::Off | PhaseKind::Done => None,
    }
}

/// Whether a gate check runs the configured custom gate commands
/// (`unmerged_cmd` and `open_tasks_cmd`).
///
/// `Skip` is for `phase status`, which must stay fast (DEC-032): it does not
/// run the commands and leaves a note naming each one instead. `phase advance`
/// and every other gate use `Run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomCommands {
    /// Run each configured custom command and turn its result into a blocker.
    Run,
    /// Do not run them; add a note per configured command instead.
    Skip,
}

/// Validates whether the active cycle can advance from `state.phase` to the
/// next phase.
///
/// Returns `Ok(next_phase)` when every prerequisite and boundary gate passes,
/// `Err(PhaseError::IntegrityError { .. })` when state/journal integrity fails
/// (with fix `phase repair`), or `Err(PhaseError::GateRefused { .. })` listing
/// every other unmet condition and its fix command.
pub fn validate_advance<G, T, D>(
    state: &CycleState,
    config: &CompiledConfig,
    git: &G,
    todo: &T,
    dossier: &D,
) -> Result<PhaseKind, PhaseError>
where
    G: GitInspector + ?Sized,
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let blockers = check_advance(state, config, git, todo, dossier)?;
    if !blockers.is_empty() {
        return Err(build_refusal_error(state.phase, &blockers));
    }
    match next_phase(state.phase) {
        Some(next) => Ok(next),
        None => Err(build_refusal_error(
            state.phase,
            &[GateBlocker::new(
                format!("no forward transition from {}", state.phase),
                "phase start",
            )],
        )),
    }
}

/// Evaluates all gate conditions for advancing out of `state.phase` and returns
/// every unmet condition as a [`GateBlocker`]. An empty vector means the gate
/// passes.
pub fn check_advance<G, T, D>(
    state: &CycleState,
    config: &CompiledConfig,
    git: &G,
    todo: &T,
    dossier: &D,
) -> Result<Vec<GateBlocker>, PhaseError>
where
    G: GitInspector + ?Sized,
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    Ok(check_advance_report(state, config, git, todo, dossier)?.blockers)
}

/// Evaluates all gate conditions for advancing out of `state.phase` and returns
/// both blocking conditions and non-blocking notes in a [`GateReport`].
///
/// The configured custom gate commands always run here. See
/// [`check_advance_report_with`] for the variant that can skip them.
pub fn check_advance_report<G, T, D>(
    state: &CycleState,
    config: &CompiledConfig,
    git: &G,
    todo: &T,
    dossier: &D,
) -> Result<GateReport, PhaseError>
where
    G: GitInspector + ?Sized,
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    check_advance_report_with(state, config, git, todo, dossier, CustomCommands::Run)
}

/// Like [`check_advance_report`], but `custom` decides whether the configured
/// custom gate commands (`unmerged_cmd`, `open_tasks_cmd`) run or are only
/// noted (DEC-032). [`CustomCommands::Skip`] is for `phase status`.
pub fn check_advance_report_with<G, T, D>(
    state: &CycleState,
    config: &CompiledConfig,
    git: &G,
    todo: &T,
    dossier: &D,
    custom: CustomCommands,
) -> Result<GateReport, PhaseError>
where
    G: GitInspector + ?Sized,
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let mut report = GateReport::default();

    // 1. Universal prerequisites: integrity hash chain and installed guard hooks (DEC-017).
    check_integrity(git.common_dir())?;
    check_hooks(git.root(), config, &mut report.blockers);

    // 2. Phase-specific transition gates.
    match state.phase {
        PhaseKind::Off => {
            report.blockers.push(GateBlocker::new(
                "no active cycle; current phase is OFF",
                "phase start",
            ));
        }
        PhaseKind::Done => {
            report.blockers.push(GateBlocker::new(
                "cycle is already DONE; cannot advance further",
                "phase start",
            ));
        }
        PhaseKind::Code => {
            check_code_to_test(state, config, git, todo, custom, &mut report)?;
        }
        PhaseKind::Test => {
            check_stamp_gate(
                "test",
                state.test_stamp.as_ref(),
                "phase run test",
                config,
                git,
                &mut report.blockers,
            );
        }
        PhaseKind::Build => {
            check_stamp_gate(
                "build",
                state.build_stamp.as_ref(),
                "phase run build",
                config,
                git,
                &mut report.blockers,
            );
        }
        PhaseKind::LiveTest => {
            check_live_test_to_done(state, config, git, todo, dossier, &mut report.blockers)?;
        }
    }

    Ok(report)
}

/// Checks `state.json` and `journal.jsonl` hash-chain integrity (DEC-017).
///
/// Propagates [`PhaseError::IntegrityError`] directly (with `phase repair` as
/// its fix) so tampered or corrupt state fails closed with `integrity_error`.
fn check_integrity(common_dir: &Path) -> Result<(), PhaseError> {
    let store = StateStore::open(common_dir);
    integrity::verify(&store).map_err(|err| {
        if err
            .fixes()
            .iter()
            .any(|fix| fix == "phase repair --reason \"<why>\"")
        {
            err
        } else {
            err.with_fix("phase repair --reason \"<why>\"")
        }
    })
}

/// Checks that the phase guard hook is installed for Claude Code, and for
/// Antigravity (both workspace and user-level, DEC-022) whenever `[agents]`
/// lists an Antigravity worker (DEC-017).
fn check_hooks(repo_root: &Path, config: &CompiledConfig, blockers: &mut Vec<GateBlocker>) {
    check_one_hook(
        repo_root,
        Harness::Claude,
        "Claude Code (.claude/settings.json)",
        blockers,
    );
    if config_uses_antigravity(config) {
        check_one_hook(
            repo_root,
            Harness::Antigravity,
            "Antigravity (.agents/hooks.json)",
            blockers,
        );
        check_antigravity_user_hook(blockers);
    }
}

fn check_antigravity_user_hook(blockers: &mut Vec<GateBlocker>) {
    const LABEL: &str = "Antigravity (user-level ~/.gemini/config/hooks.json)";
    let Some(path) = hookcheck::antigravity_user_hooks_path() else {
        blockers.push(GateBlocker::new(
            format!("phase guard hook is not installed for {LABEL}"),
            "phase hooks install",
        ));
        return;
    };
    match hookcheck::is_user_level_installed(&path) {
        Ok(true) => {}
        Ok(false) => {
            blockers.push(GateBlocker::new(
                format!("phase guard hook is not installed for {LABEL}"),
                "phase hooks install",
            ));
        }
        Err(err) => {
            blockers.push(GateBlocker::new(
                format!("phase guard hook check failed for {LABEL}: {err}"),
                "phase hooks install",
            ));
        }
    }
}

fn check_one_hook(
    repo_root: &Path,
    harness: Harness,
    label: &str,
    blockers: &mut Vec<GateBlocker>,
) {
    match hookcheck::is_installed(repo_root, harness) {
        Ok(true) => {}
        Ok(false) => {
            blockers.push(GateBlocker::new(
                format!("phase guard hook is not installed for {label}"),
                "phase hooks install",
            ));
        }
        Err(err) => {
            blockers.push(GateBlocker::new(
                format!("phase guard hook check failed for {label}: {err}"),
                "phase hooks install",
            ));
        }
    }
}

/// Returns true when `[agents.levels]` configures at least one Antigravity worker.
fn config_uses_antigravity(config: &CompiledConfig) -> bool {
    config
        .agent_levels
        .values()
        .flatten()
        .any(|spec| spec.runner == Runner::Antigravity)
}

/// Validates all `CODE -> TEST` boundary conditions (DEC-015, DEC-016, DEC-019, DEC-026).
///
/// With [`CustomCommands::Skip`] the configured custom commands are not run
/// (DEC-032); each one is noted instead, and the built-in check it replaces is
/// not run either.
fn check_code_to_test<G, T>(
    state: &CycleState,
    config: &CompiledConfig,
    git: &G,
    todo: &T,
    custom: CustomCommands,
    report: &mut GateReport,
) -> Result<(), PhaseError>
where
    G: GitInspector + ?Sized,
    T: TodoInspector + ?Sized,
{
    let blockers = &mut report.blockers;
    let target = config.target_branch();

    // 1. Current branch must equal target_branch.
    match git.current_branch()? {
        Some(branch) if branch == target => {}
        Some(branch) => {
            blockers.push(GateBlocker::new(
                format!("current branch is `{branch}`, expected target branch `{target}`"),
                format!("git checkout {target}"),
            ));
        }
        None => {
            blockers.push(GateBlocker::new(
                format!("HEAD is detached, expected target branch `{target}`"),
                format!("git checkout {target}"),
            ));
        }
    }

    // 2. Working tree must have no dirty paths outside clean_ignore.
    let dirty: Vec<String> = git
        .dirty_paths()?
        .into_iter()
        .filter(|path| !is_clean_ignored(path, config.clean_ignore()))
        .collect();
    if !dirty.is_empty() {
        blockers.push(GateBlocker::new(
            format!(
                "working tree has uncommitted changes outside clean_ignore: {}",
                dirty.join(", ")
            ),
            "git status",
        ));
    }

    // 3. No unmerged worktrees (via custom unmerged_cmd or built-in git check, DEC-026).
    if let Some(cmd) = config.raw.unmerged_cmd.as_deref() {
        if custom == CustomCommands::Skip {
            report.notes.push(skipped_custom_note("unmerged_cmd"));
        } else {
            check_custom_command("unmerged_cmd", cmd, git.root(), blockers);
        }
    } else {
        let dispatched_paths: Vec<PathBuf> = state
            .dispatches
            .iter()
            .filter_map(|record| {
                let raw = record.worktree_path.as_deref()?.trim();
                if raw.is_empty() {
                    None
                } else {
                    Some(normalize_path(Path::new(raw)))
                }
            })
            .collect();

        for wt in git.unmerged_worktree_branches(target)? {
            let label = wt.branch.as_deref().unwrap_or_else(|| short_sha(&wt.head));
            let wt_path = normalize_path(&wt.path);
            let is_dispatched = dispatched_paths
                .iter()
                .any(|recorded| same_worktree_path(&wt_path, recorded));
            if is_dispatched {
                blockers.push(GateBlocker::new(
                    format!(
                        "worktree at {} ({label}) has commits not merged into `{target}`",
                        wt.path.display()
                    ),
                    format!("git merge {label}"),
                ));
            } else {
                report.notes.push(format!(
                    "unmerged worktree at {} ({label}) was not started by phase dispatch; ignored",
                    wt.path.display()
                ));
            }
        }
    }

    // 4. No in-scope task open, claimed, or blocked except deferred ones.
    if let Some(cmd) = config.raw.open_tasks_cmd.as_deref() {
        if custom == CustomCommands::Skip {
            report.notes.push(skipped_custom_note("open_tasks_cmd"));
        } else {
            check_custom_command("open_tasks_cmd", cmd, git.root(), blockers);
        }
    } else {
        for task in todo.open_tasks()? {
            // A milestone is never dispatched, so it never blocks the gate.
            if task.is_milestone || !is_in_scope(&task, state) || is_deferred(&task.id, state) {
                continue;
            }
            let mut message = format!(
                "in-scope task {} ({}) is still {}",
                task.id, task.title, task.status
            );
            let awaiting = awaiting_dispatched_worker(&task.id, state);
            let fix = match (task.status.as_str(), task.waiting_on.first(), awaiting) {
                ("blocked", _, _) => format!("phase defer {} --reason \"<why>\"", task.id),
                ("claimed", _, _) => format!(
                    "todo done {} --commit HEAD --defer-verify --agent <agent>",
                    task.id
                ),
                // A task that waits for an unfinished dependency cannot be
                // claimed yet, so dispatching it would start an idle worker.
                ("open", Some(first), _) => {
                    message.push_str(&format!("; it waits for {}", task.waiting_on.join(", ")));
                    format!("todo show {first}")
                }
                // Dispatched but not claimed yet: its worker is on the way, so
                // dispatching it again would start a second worker (T-191).
                ("open", None, Some(record)) => {
                    message.push_str(&format!(
                        "; it waits for its dispatched worker {} (phase dispatch {} --again if it stopped)",
                        record.agent_name, task.id
                    ));
                    format!("todo show {}", task.id)
                }
                _ => format!("phase dispatch {}", task.id),
            };
            blockers.push(GateBlocker::new(message, fix));
        }
    }

    // 5. Every in-scope task finished this cycle has a DispatchRecord and its
    //    done_by matches the record's agent_name (DEC-016).
    if config.agents_enforced() {
        check_dispatched_completions(state, todo, blockers)?;
    }

    Ok(())
}

/// Most task IDs created after the cycle started that the dispatch-record gate
/// looks up; when more were created, only the highest ones are checked.
const MAX_CREATED_LOOKUPS: u32 = 500;

/// Checks that every in-scope task finished during this cycle has a matching
/// [`crate::state::DispatchRecord`] and was finished by that record's
/// `agent_name` (DEC-016), or landed by the dispatched worker after its dispatch
/// (DEC-057).
fn check_dispatched_completions<T>(
    state: &CycleState,
    todo: &T,
    blockers: &mut Vec<GateBlocker>,
) -> Result<(), PhaseError>
where
    T: TodoInspector + ?Sized,
{
    // Collect candidate tasks finished this cycle from all available sources,
    // keyed by uppercase task ID so each task is evaluated once.
    let mut candidates: BTreeMap<String, TaskInfo> = BTreeMap::new();

    for task in todo.finished_this_cycle()? {
        candidates.insert(task.id.to_ascii_uppercase(), task);
    }

    let mut ids_to_lookup: BTreeSet<String> = BTreeSet::new();
    for record in &state.dispatches {
        ids_to_lookup.insert(record.task_id.clone());
    }
    for scoped_id in &state.scope_only {
        ids_to_lookup.insert(scoped_id.clone());
    }
    // Tasks that were open when the cycle started: without these, a task
    // finished outside `phase dispatch` would go unseen when the scope is all
    // tasks and `scope_only` is empty.
    for open_id in &state.open_at_start {
        ids_to_lookup.insert(open_id.clone());
    }
    // Tasks created after the cycle started (numbers above `start_max_task_id`)
    // and closed by hand are in no list above. A `max_task_id` error must not
    // hide the other blockers, so on error this extra lookup is skipped.
    if let Some(start) = state.start_max_task_id
        && let Ok(max) = todo.max_task_id()
    {
        let first = start
            .saturating_add(1)
            .max(max.saturating_sub(MAX_CREATED_LOOKUPS - 1));
        for number in first..=max {
            ids_to_lookup.insert(format!("T-{number:03}"));
        }
    }

    for id in ids_to_lookup {
        let key = id.to_ascii_uppercase();
        if candidates.contains_key(&key) {
            continue;
        }
        match todo.task(&id) {
            Ok(task) => {
                candidates.insert(key, task);
            }
            Err(PhaseError::GateRefused { .. }) => {
                // Only refuse a missing task if it was explicitly dispatched.
                if state
                    .dispatches
                    .iter()
                    .any(|record| record.task_id.eq_ignore_ascii_case(&id))
                {
                    blockers.push(GateBlocker::new(
                        format!("dispatched task {id} was not found in todo"),
                        format!("todo show {id}"),
                    ));
                }
            }
            Err(err) => return Err(err),
        }
    }

    for task in candidates.values() {
        if !task.status.eq_ignore_ascii_case("done") {
            continue;
        }
        // A milestone is never dispatched, so a finished milestone needs no record.
        if task.is_milestone || !is_in_scope(task, state) || is_deferred(&task.id, state) {
            continue;
        }

        let latest_dispatch = state
            .dispatches
            .iter()
            .rev()
            .find(|record| record.task_id.eq_ignore_ascii_case(&task.id));

        match latest_dispatch {
            None if is_adopted(&task.id, state) => {}
            None => {
                blockers.push(GateBlocker::new(
                    format!(
                        "in-scope task {} ({}) was finished without a phase dispatch record",
                        task.id, task.title
                    ),
                    format!(
                        "phase adopt {} --reason \"<why no worker was needed>\"",
                        task.id
                    ),
                ));
            }
            Some(record) => match task.done_by.as_deref() {
                Some(finisher) if finisher == record.agent_name => {}
                // phase's own given-back retry closes a task again under agent
                // `phase` (GitHub #20). The dispatched worker's landed work still
                // counts, so such a task passes (DEC-057).
                Some(_) if landed_since_dispatch(&task.id, record, state) => {}
                finisher => {
                    let finished = finisher.map_or_else(
                        || "without a recorded agent".to_owned(),
                        |finisher| format!("by `{finisher}`"),
                    );
                    let problem = format!(
                        "in-scope task {} ({}) was finished {finished}, expected dispatched agent `{}`",
                        task.id, task.title, record.agent_name
                    );
                    // Without a land since the dispatch, the work may have been
                    // put on the target by hand (T-306, GitHub #33).
                    let blocker = if landed_since_dispatch(&task.id, record, state) {
                        GateBlocker::new(problem, format!("phase dispatch {}", task.id))
                    } else {
                        GateBlocker::new(
                            format!(
                                "{problem}; if its work is already on the target branch, record that commit with phase land, else start the task again with phase dispatch {} --again",
                                task.id
                            ),
                            format!("phase land {} --already-landed <commit>", task.id),
                        )
                    };
                    blockers.push(blocker);
                }
            },
        }
    }

    Ok(())
}

/// Does `state` hold a [`crate::state::LandRecord`] for `task_id` made no earlier
/// than `record`'s dispatch (DEC-057)? Both times must parse as RFC 3339; a time
/// that cannot be read never passes, so the gate stays closed.
fn landed_since_dispatch(task_id: &str, record: &DispatchRecord, state: &CycleState) -> bool {
    let Ok(dispatched) = chrono::DateTime::parse_from_rfc3339(&record.at) else {
        return false;
    };
    state.lands.iter().any(|land| {
        land.task_id.eq_ignore_ascii_case(task_id)
            && chrono::DateTime::parse_from_rfc3339(&land.at)
                .is_ok_and(|landed| landed >= dispatched)
    })
}

/// Validates `TEST -> BUILD` or `BUILD -> LIVE_TEST`: the stamp must exist,
/// have passed, and be fresh (DEC-019).
fn check_stamp_gate<G>(
    label: &str,
    stamp: Option<&Stamp>,
    fix: &str,
    config: &CompiledConfig,
    git: &G,
    blockers: &mut Vec<GateBlocker>,
) where
    G: GitInspector + ?Sized,
{
    let Some(stamp) = stamp else {
        blockers.push(GateBlocker::new(
            format!("no {label} stamp recorded for this cycle"),
            fix,
        ));
        return;
    };

    if stamp.outcome != StampOutcome::Pass {
        blockers.push(GateBlocker::new(
            format!(
                "latest {label} run failed (exit code {}) at {}",
                stamp.exit_code,
                short_sha(&stamp.sha)
            ),
            fix,
        ));
    }

    check_stamp_freshness(label, stamp, fix, config, git, blockers);
}

/// Validates `LIVE_TEST -> DONE`: live_stamp must exist and be fresh; if its
/// outcome is `Fail`, `todo.max_task_id()` must exceed
/// `state.live_start_max_task_id` (DEC-018); and every open task filed since
/// LIVE_TEST started must have a linked dossier finding (DEC-027).
fn check_live_test_to_done<G, T, D>(
    state: &CycleState,
    config: &CompiledConfig,
    git: &G,
    todo: &T,
    dossier: &D,
    blockers: &mut Vec<GateBlocker>,
) -> Result<(), PhaseError>
where
    G: GitInspector + ?Sized,
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let Some(stamp) = state.live_stamp.as_ref() else {
        blockers.push(GateBlocker::new(
            "no live-check stamp recorded for this cycle",
            "phase run live-check",
        ));
        return check_live_test_findings(state, todo, dossier, blockers);
    };

    check_stamp_freshness(
        "live-check",
        stamp,
        "phase run live-check",
        config,
        git,
        blockers,
    );

    if stamp.outcome == StampOutcome::Fail {
        let current_max = todo.max_task_id()?;
        match state.live_start_max_task_id {
            Some(baseline) if current_max > baseline => {}
            Some(baseline) => {
                blockers.push(GateBlocker::new(
                    format!(
                        "live-check failed (exit code {}) and no new todo task was filed since LIVE_TEST started (max task ID is T-{current_max:03}, baseline T-{baseline:03})",
                        stamp.exit_code
                    ),
                    "todo add \"<bug description>\"",
                ));
            }
            None => {
                blockers.push(GateBlocker::new(
                    format!(
                        "live-check failed (exit code {}) and live_start_max_task_id was not recorded when LIVE_TEST started",
                        stamp.exit_code
                    ),
                    "todo add \"<bug description>\"",
                ));
            }
        }
    }

    check_live_test_findings(state, todo, dossier, blockers)
}

/// Requires a linked dossier finding for every open task filed since LIVE_TEST
/// started, i.e. whose numeric ID exceeds `state.live_start_max_task_id`
/// (DEC-027). The dossier is queried only for such tasks; a failing query
/// propagates as an error so the gate fails closed.
fn check_live_test_findings<T, D>(
    state: &CycleState,
    todo: &T,
    dossier: &D,
    blockers: &mut Vec<GateBlocker>,
) -> Result<(), PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let Some(baseline) = state.live_start_max_task_id else {
        return Ok(());
    };

    let mut filed: Vec<(u32, TaskInfo)> = todo
        .open_tasks()?
        .into_iter()
        .filter_map(|task| {
            parse_task_number(&task.id)
                .filter(|number| *number > baseline)
                .map(|number| (number, task))
        })
        .collect();
    filed.sort_by_key(|(number, _)| *number);

    for (_, task) in filed {
        if dossier.findings_for_task(&task.id)?.is_empty() {
            blockers.push(GateBlocker::new(
                format!(
                    "task {} ({}) was filed during LIVE_TEST but has no dossier finding (DEC-027)",
                    task.id, task.title
                ),
                format!(
                    "dossier found \"<what was seen>\" --task {} --topic <topic> --evidence \"<how it was seen>\"",
                    task.id
                ),
            ));
        }
    }

    Ok(())
}

/// Parses the number of a `T-NNN` task ID, or `None` for any other ID.
fn parse_task_number(id: &str) -> Option<u32> {
    let trimmed = id.trim();
    let digits = trimmed
        .strip_prefix("T-")
        .or_else(|| trimmed.strip_prefix("t-"))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

/// Verifies that `stamp` is still fresh relative to HEAD and `clean_ignore`
/// (DEC-019). Fails closed if git cannot verify freshness.
fn check_stamp_freshness<G>(
    label: &str,
    stamp: &Stamp,
    fix: &str,
    config: &CompiledConfig,
    git: &G,
    blockers: &mut Vec<GateBlocker>,
) where
    G: GitInspector + ?Sized,
{
    match git.stale_paths(&stamp.sha, config.clean_ignore()) {
        Ok(paths) if paths.is_empty() => {}
        Ok(paths) => {
            blockers.push(GateBlocker::new(
                format!(
                    "{label} stamp at {} is stale; changed/dirty paths outside clean_ignore: {}",
                    short_sha(&stamp.sha),
                    paths.join(", ")
                ),
                fix,
            ));
        }
        Err(err) => {
            blockers.push(GateBlocker::new(
                format!(
                    "{label} stamp at {} could not be verified as fresh: {err}",
                    short_sha(&stamp.sha)
                ),
                fix,
            ));
        }
    }
}

/// The note that stands in for a custom gate command `phase status` does not
/// run (DEC-032). It names the command that runs it.
fn skipped_custom_note(name: &str) -> String {
    format!("{name}: not run (it runs at `phase advance`; `phase status --gates` runs it now)")
}

/// Runs a configured check command (`unmerged_cmd` or `open_tasks_cmd`) and
/// pushes a blocker unless it passes (DEC-031).
///
/// The check passes only when the command exits 0 with empty trimmed stdout.
/// Before the run, the command is announced on stderr. Every blocker's fix is
/// the command text itself, so the refusal can be re-run as it stands.
fn check_custom_command(name: &str, command: &str, cwd: &Path, blockers: &mut Vec<GateBlocker>) {
    let _ = writeln!(std::io::stderr().lock(), "Running {name} (`{command}`)...");
    match run_shell(command, &RunOptions::new().cwd(cwd)) {
        Ok(outcome) if outcome.success() && outcome.stdout.trim().is_empty() => {}
        Ok(outcome) if outcome.success() => {
            let printed = outcome
                .stdout
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count();
            blockers.push(GateBlocker::new(
                format!(
                    "{name} (`{command}`) exited 0 but printed {printed} line(s) on stdout; a passing check prints nothing on stdout (write summaries to stderr): {}",
                    summarize_output(&outcome.stdout)
                ),
                command,
            ));
        }
        Ok(outcome) => {
            let base = format!(
                "{name} (`{command}`) failed with exit code {}",
                outcome.exit_code
            );
            // Name the stdout when it has text, otherwise the stderr.
            let text = if outcome.stdout.trim().is_empty() {
                &outcome.stderr
            } else {
                &outcome.stdout
            };
            let reason = if text.trim().is_empty() {
                base
            } else {
                format!("{base}: {}", summarize_output(text))
            };
            blockers.push(GateBlocker::new(reason, command));
        }
        Err(err) => {
            blockers.push(GateBlocker::new(
                format!("{name} (`{command}`) failed to run: {err}"),
                command,
            ));
        }
    }
}

/// Returns true when `task` falls within the cycle's `--only`/`--exclude` scope.
///
/// An entry matches the task itself, its direct milestone, or any milestone
/// above it at any depth (`task.ancestors`), compared case-insensitively.
pub fn is_in_scope(task: &TaskInfo, state: &CycleState) -> bool {
    let matches_entry = |entry: &str| {
        task.id.eq_ignore_ascii_case(entry)
            || task
                .milestone
                .as_deref()
                .is_some_and(|ms| ms.eq_ignore_ascii_case(entry))
            || task
                .ancestors
                .iter()
                .any(|ancestor| ancestor.eq_ignore_ascii_case(entry))
    };

    if !state.scope_only.is_empty() && !state.scope_only.iter().any(|s| matches_entry(s)) {
        return false;
    }
    if state.scope_exclude.iter().any(|s| matches_entry(s)) {
        return false;
    }
    true
}

/// Returns true when `task_id` is listed in `state.deferred`.
pub fn is_deferred(task_id: &str, state: &CycleState) -> bool {
    state
        .deferred
        .iter()
        .any(|deferral| deferral.task_id.eq_ignore_ascii_case(task_id))
}

/// Returns true when `task_id` is listed in `state.adopted` (DEC-062).
pub fn is_adopted(task_id: &str, state: &CycleState) -> bool {
    state
        .adopted
        .iter()
        .any(|adoption| adoption.task_id.eq_ignore_ascii_case(task_id))
}

/// The last dispatch of `task_id` in this cycle, when no land record exists for
/// it yet: its worker was started but has not landed the task (T-191). `None`
/// when the task was never dispatched or its dispatched worker landed it.
pub fn awaiting_dispatched_worker<'a>(
    task_id: &str,
    state: &'a CycleState,
) -> Option<&'a DispatchRecord> {
    if state.land_for(task_id).is_some() {
        return None;
    }
    state
        .dispatches
        .iter()
        .rev()
        .find(|record| record.task_id.eq_ignore_ascii_case(task_id))
}

fn short_sha(sha: &str) -> &str {
    sha.get(..8).unwrap_or(sha)
}

/// Compares two normalized worktree paths, case-insensitively on Windows (DEC-026).
fn same_worktree_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        let key = |path: &Path| {
            path.to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_lowercase()
        };
        key(a) == key(b)
    } else {
        a == b
    }
}

/// Summarizes command output on one line: all non-empty lines when there are
/// five or fewer; otherwise the first two, a `... (K more)` marker and the last
/// three, where K is the number of lines left out.
fn summarize_output(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() <= 5 {
        return lines.join("; ");
    }
    let mut parts: Vec<String> = lines
        .iter()
        .take(2)
        .map(|line| (*line).to_owned())
        .collect();
    parts.push(format!("... ({} more)", lines.len() - 5));
    parts.extend(
        lines
            .iter()
            .skip(lines.len() - 3)
            .map(|line| (*line).to_owned()),
    );
    parts.join("; ")
}

fn build_refusal_error(current: PhaseKind, blockers: &[GateBlocker]) -> PhaseError {
    let mut message = match next_phase(current) {
        Some(next) => format!("cannot advance from {current} to {next}:"),
        None => format!("cannot advance from {current}:"),
    };
    for blocker in blockers {
        message.push_str("\n  - ");
        message.push_str(&blocker.reason);
        message.push_str(" (fix: ");
        message.push_str(&blocker.fix);
        message.push(')');
    }

    let mut error = PhaseError::gate_refused(message)
        .with_hint("resolve every unmet condition above and re-run `phase advance`");

    let mut seen_fixes: BTreeSet<&str> = BTreeSet::new();
    for blocker in blockers {
        if seen_fixes.insert(blocker.fix.as_str()) {
            error = error.with_fix(blocker.fix.clone());
        }
    }
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_output_keeps_all_lines_when_there_are_three() {
        assert_eq!(summarize_output("a\nb\nc"), "a; b; c");
    }

    #[test]
    fn summarize_output_keeps_first_two_and_last_three_of_twenty_lines() {
        let text: String = (1..=20).map(|n| format!("l{n}\n")).collect();
        assert_eq!(
            summarize_output(&text),
            "l1; l2; ... (15 more); l18; l19; l20"
        );
    }

    #[test]
    fn summarize_output_skips_blank_and_whitespace_only_lines() {
        assert_eq!(summarize_output("  a  \n\n   \nb\n\t\nc\n"), "a; b; c");
        assert_eq!(
            summarize_output("1\n\n2\n \n3\n4\n\n5\n6\n\n"),
            "1; 2; ... (1 more); 4; 5; 6"
        );
    }
}
