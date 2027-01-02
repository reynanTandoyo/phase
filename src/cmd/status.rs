//! `phase status`: the orchestrator's single source of truth (DEC-015).
//!
//! It shows the phase, every stamp and whether it is still fresh (DEC-019),
//! the last run of each target with its duration and steps (T-169), the
//! baseline failures of the start commit (T-175), the gate
//! blockers for the next transition with their fix commands, the
//! in-scope tasks with their level, dispatch record (DEC-016) and whether they
//! landed and left (DEC-037), the deferred tasks with their reasons, the
//! deferred verify checks still pending (DEC-038), and how the working
//! phase.toml differs from the accepted copy (DEC-017).
//!
//! Status never changes state. Problems reading todo, the gates or the config
//! are reported inside [`StatusData`] instead of failing the command, so the
//! orchestrator always gets an answer. [`collect`] returns the structured
//! data so next-step logic can build on it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::accepted::{self, ACCEPT_COMMAND, Change, ChangeKind};
use crate::build_cache::{build_cache_status, format_bytes, format_gb};
use crate::cli::StatusArgs;
use crate::cmd::land::checking_tasks;
use crate::cmd::lifecycle::{
    config_warnings, cycle_check_ids_among, format_cycle_times, is_active, scope_text,
};
use crate::cmd::queue::{self as queue_cmd, LaneView, QueueData};
use crate::cmd::{Ctx, Report};
use crate::config::{
    self, AgentSpec, CompiledConfig, DEFAULT_CLEAN_IGNORE, DeferredChecks, ExceptionEnd,
    PhaseConfig,
};
use crate::dossier_cli::DossierCli;
use crate::error::PhaseError;
use crate::gates::{self, CustomCommands, DossierInspector, GateBlocker, TodoInspector};
use crate::git::Repo;
use crate::guard::{shell, whole_suite};
use crate::integrity;
use crate::levels;
use crate::next;
use crate::queue::{
    self, LandCheckLine, LandLine, LandSnapshot, Lane, Snapshot, Target, spoken_duration,
};
use crate::select::Stack;
use crate::select::mark::{LastAudit, TestSelection};
use crate::select::rule;
use crate::select::store::{STORE_DIR, STORE_FILE};
use crate::state::{
    Adoption, Baseline, CycleOutcome, CycleState, Deferral, DispatchRecord, JournalEntry,
    PhaseKind, RetryRecord, RunRecord, RunRecords, Stamp, StampOutcome, StateStore,
};
use crate::steps::{StepList, StepResult};
use crate::timing::{self, CycleTimes};
use crate::todo_cli::{TaskInfo, TodoCli};

/// `BuildCacheStatus` lives in `build_cache`; this path stays for existing callers.
pub use crate::build_cache::BuildCacheStatus;

/// Finished cycles since the last audit (or without one) before `phase status`
/// hints to run `phase test-changed --audit` in DONE or OFF (DEC-079).
pub const AUDIT_HINT_CYCLES: usize = 10;

/// How long an unconfirmed dispatch record on an open task waits before
/// `phase status` suggests `phase dispatch <id> --again` (GitHub #82).
pub const UNCONFIRMED_RETRY_AFTER: chrono::Duration = chrono::Duration::minutes(5);

/// What `phase test-changed` picked in the latest test run (DEC-079).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestSelectionStatus {
    /// Total test units found across all stacks.
    pub units: usize,
    /// Total test units picked across all stacks.
    pub picked: usize,
    /// Total test units skipped across all stacks.
    pub skipped: usize,
    /// The recorded selection per stack.
    #[serde(flatten)]
    pub selection: TestSelection,
}

impl TestSelectionStatus {
    fn from_selection(selection: &TestSelection) -> Self {
        let total = selection.total();
        Self {
            units: total.units,
            picked: total.picked,
            skipped: total.skipped,
            selection: selection.clone(),
        }
    }
}

/// One open `[[test_select.exception]]` as `phase status` reports it (DEC-079).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TestExceptionStatus {
    /// The stack the exception is for.
    pub stack: Stack,
    /// Why the stack cannot use `phase test-changed`.
    pub reason: String,
    /// The phase version or date from which on the exception no longer holds.
    pub until: ExceptionEnd,
    /// True when `until` has been reached for this phase version or today's date.
    pub expired: bool,
}

/// The last `phase test-changed --audit`, with how many cycles finished after it (DEC-079).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LastAuditStatus {
    /// The recorded audit from `last-audit.json`.
    #[serde(flatten)]
    pub audit: LastAudit,
    /// Number of cycles finished after [`LastAudit::at`].
    pub cycles_since: usize,
}

/// Everything `phase status` reports.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusData {
    /// The current phase.
    pub phase: PhaseKind,
    /// The active cycle's identifier, if any.
    pub cycle_id: Option<String>,
    /// When the cycle started, if it did.
    pub started_at: Option<String>,
    /// The current cycle's time per phase from the journal; `None` in OFF or
    /// when the journal cannot be read.
    pub time: Option<CycleTimes>,
    /// How the cycle ended, once DONE.
    pub outcome: Option<CycleOutcome>,
    /// The frozen `--only` and `--exclude` scope.
    pub scope: ScopeStatus,
    /// In-scope tasks todo reported open, claimed or blocked at start.
    pub open_at_start: Vec<String>,
    /// The test, build and live-check stamps with their freshness.
    pub stamps: StampsStatus,
    /// The plain runs made after the cycle, in DONE and OFF. `None` when there
    /// are none.
    pub after_cycle: Option<AfterCycleStatus>,
    /// The last run of each target with its duration and steps (T-169). Empty
    /// when nothing ran this cycle.
    pub runs: RunRecords,
    /// What `phase test-changed` picked in the latest test run, if any (DEC-079).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_selection: Option<TestSelectionStatus>,
    /// Open `[[test_select.exception]]` entries in the active config (DEC-079).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub test_exceptions: Vec<TestExceptionStatus>,
    /// The last `phase test-changed --audit`, if `last-audit.json` exists (DEC-079).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_audit: Option<LastAuditStatus>,
    /// Hint to run `phase test-changed --audit` in DONE or OFF when ten or more
    /// cycles finished since the last audit (or without one) (DEC-079).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audit_hint: Option<String>,
    /// The failures already present on the cycle's start commit (T-172): proposed
    /// until they are accepted (T-173). `None` when none was recorded.
    pub baseline: Option<Baseline>,
    /// The highest todo task ID when LIVE_TEST began.
    pub live_start_max_task_id: Option<u32>,
    /// The gates for the next transition.
    pub gates: GateStatus,
    /// In-scope tasks: open now, open at start, or dispatched this cycle.
    pub tasks: Vec<TaskStatus>,
    /// Why the task list could not be read, if it could not.
    pub tasks_error: Option<String>,
    /// Tasks deferred out of the cycle, with their reasons. In LIVE_TEST each
    /// carries the command that closes it after the hand check.
    pub deferred: Vec<DeferralStatus>,
    /// Hand-closed tasks adopted into the cycle, with their reasons (DEC-062).
    pub adopted: Vec<Adoption>,
    /// The deferred verify checks still pending (DEC-038). `None` when there are
    /// none, when the phase is OFF, or when todo cannot tell.
    pub deferred_checks: Option<DeferredChecksStatus>,
    /// How the working phase.toml compares with the accepted copy.
    pub config: ConfigStatus,
    /// Warnings about the config, such as a `test_cmd` that runs the whole
    /// suite under `test_scope = "changed"` (T-171), or, with no cycle running,
    /// what the next `phase start` would refuse (DEC-079). Printed as
    /// `warning: <text>`.
    pub warnings: Vec<String>,
    /// Build-cache disk usage across the repository and its linked worktrees (DEC-024).
    pub build_cache: BuildCacheStatus,
    /// Machine-wide queue state (DEC-074).
    pub queue: StatusQueueData,
    /// Who lands in this repository and who waits, in order (DEC-070).
    pub land: LandSnapshot,
    /// Whose land check runs and who waits for one, in order (DEC-099).
    pub land_check_line: LandSnapshot,
    /// Whether state and journal verify against the hash chain.
    pub integrity: IntegrityStatus,
    /// The rules of the current cycle that were loosened, oldest first.
    pub bypassed: Vec<Bypass>,
}

/// One rule that was loosened, as the journal records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Bypass {
    /// The command, such as `set --force` or `config accept`.
    pub action: String,
    /// When it ran.
    pub at: String,
    /// Who ran it.
    pub agent: String,
    /// The reason given; `None` when the entry has none.
    pub reason: Option<String>,
    /// The changed `phase.toml` keys of `config accept`, or the `FROM -> TO`
    /// of `set --force`; empty for the other commands.
    pub changes: Vec<String>,
}

/// The loosened rules of the current cycle: every such entry from the last
/// `start` on, and each `config accept` made after the cycle before had ended.
pub fn bypassed(entries: &[JournalEntry]) -> Vec<Bypass> {
    let start = entries.iter().rposition(|entry| entry.action == "start");
    let start = start.unwrap_or(0);
    let before = &entries[..start];
    let previous_start = before.iter().rposition(|entry| entry.action == "start");
    let previous_end = before
        .iter()
        .rposition(ends_cycle)
        .filter(|end| previous_start.is_none_or(|previous| *end > previous));
    // A cycle that a new `start` replaced never ended: nothing lies between.
    let between = match (previous_start, previous_end) {
        (_, Some(end)) => &before[end + 1..],
        (None, None) => before,
        (Some(_), None) => &[],
    };
    between
        .iter()
        .filter(|entry| entry.action == "config_accept")
        .chain(&entries[start..])
        .filter_map(bypass_of)
        .collect()
}

fn ends_cycle(entry: &JournalEntry) -> bool {
    matches!(entry.action.as_str(), "advance" | "set" | "off")
        && matches!(
            phase_in(&entry.details, "to"),
            Some(PhaseKind::Done | PhaseKind::Off)
        )
}

fn phase_in(details: &serde_json::Value, key: &str) -> Option<PhaseKind> {
    details
        .get(key)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn bypass_of(entry: &JournalEntry) -> Option<Bypass> {
    let details = &entry.details;
    let mut changes: Vec<String> = Vec::new();
    let action = match entry.action.as_str() {
        "off" => "off",
        "set" => {
            let phase = |key: &str| {
                phase_in(details, key).map_or_else(|| "?".to_owned(), |phase| phase.to_string())
            };
            changes.push(format!("{} -> {}", phase("from"), phase("to")));
            "set --force"
        }
        "repair" => "repair",
        "config_accept" => {
            let listed = details.get("changes").and_then(|value| value.as_array());
            for change in listed.into_iter().flatten() {
                if let Some(key) = change.get("key").and_then(|key| key.as_str())
                    && !changes.iter().any(|known| known == key)
                {
                    changes.push(key.to_owned());
                }
            }
            "config accept"
        }
        "baseline_accept" => "baseline accept",
        "hooks_uninstall" => "hooks uninstall",
        "run_test" if details.get("all").and_then(|all| all.as_bool()) == Some(true) => {
            "run test --all"
        }
        _ => return None,
    };
    Some(Bypass {
        action: action.to_owned(),
        at: entry.at.clone(),
        agent: entry.agent.clone(),
        reason: details
            .get("reason")
            .and_then(|reason| reason.as_str())
            .filter(|reason| !reason.trim().is_empty())
            .map(str::to_owned),
        changes,
    })
}

/// One report line for each loosened rule.
pub fn bypass_lines(bypassed: &[Bypass]) -> Vec<String> {
    bypassed
        .iter()
        .map(|bypass| {
            let changes = bypass.changes.join(", ");
            let mut line = match bypass.action.as_str() {
                "config accept" if changes.is_empty() => {
                    "Accepted phase.toml: no changes".to_owned()
                }
                "config accept" => format!("Accepted phase.toml: {changes}"),
                action if changes.is_empty() => format!("Bypassed: {action}"),
                action => format!("Bypassed: {action} {changes}"),
            };
            if let Some(reason) = &bypass.reason {
                line.push_str(&format!(" ({reason})"));
            }
            line
        })
        .collect()
}

/// Machine-wide queue state included in `phase status` (DEC-074).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusQueueData {
    /// The lane this repository needs in its current phase (`compute` in TEST
    /// and BUILD, `live` in LIVE_TEST, `None` otherwise).
    pub needed_lane: Option<Lane>,
    /// True when this repository runs, waits or has the screen, when another
    /// project holds `needed_lane`, in BUILD with a passing build stamp when
    /// another project has the screen, and in LIVE_TEST without the screen.
    pub relevant: bool,
    /// True when this repository has the screen claim.
    pub has_screen: bool,
    /// One-line summary printed after `Queue: ` when `relevant` is true.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Snapshot of both lanes.
    #[serde(flatten)]
    pub lanes: QueueData,
}

/// One task deferred out of the cycle, as `phase status` shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeferralStatus {
    /// The deferral as recorded in the cycle state.
    #[serde(flatten)]
    pub deferral: Deferral,
    /// In LIVE_TEST, the command that closes the task after the hand check
    /// (GitHub #13). `None` in every other phase, and when the task is already
    /// finished or todo cannot tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close_command: Option<String>,
}

/// The command that closes a deferred live-check task once the hand check is
/// done. `blocked` adds `--from-blocked`: `todo done` refuses a blocked task
/// without it. `--no-verify --force` skips the manual verify of the check.
fn close_command(task_id: &str, blocked: bool) -> String {
    let from_blocked = if blocked { " --from-blocked" } else { "" };
    format!(
        "todo done {task_id}{from_blocked} --no-verify --force --commit HEAD --note \"<what the hand check showed>\" --agent <agent>"
    )
}

/// The deferred tasks with their close commands. Only LIVE_TEST names one, and
/// only for a task todo still shows as open, claimed or blocked.
fn deferral_statuses<T>(state: &CycleState, tasks: &[TaskStatus], todo: &T) -> Vec<DeferralStatus>
where
    T: TodoInspector + ?Sized,
{
    state
        .deferred
        .iter()
        .map(|deferral| {
            let close_command = if state.phase == PhaseKind::LiveTest {
                let status = tasks
                    .iter()
                    .find(|task| task.id.eq_ignore_ascii_case(&deferral.task_id))
                    .map(|task| task.status.clone())
                    .or_else(|| todo.task(&deferral.task_id).ok().map(|task| task.status));
                status.and_then(|status| {
                    let blocked = status.eq_ignore_ascii_case("blocked");
                    let unfinished = blocked
                        || status.eq_ignore_ascii_case("open")
                        || status.eq_ignore_ascii_case("claimed");
                    unfinished.then(|| close_command(&deferral.task_id, blocked))
                })
            } else {
                None
            };
            DeferralStatus {
                deferral: deferral.clone(),
                close_command,
            }
        })
        .collect()
}

/// The deferred verify checks still pending (DEC-038): done tasks whose check
/// `phase run test` has not run yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeferredChecksStatus {
    /// Every task ID with a pending deferred check, sorted.
    pub pending: Vec<String>,
    /// Which checks `phase run test` runs: the cycle's tasks, or all of them
    /// (`deferred_checks` in phase.toml).
    pub mode: DeferredChecks,
    /// The tasks of this cycle (`CycleState::cycle_task_ids`), first-seen order.
    pub cycle_tasks: Vec<String>,
    /// The pending IDs of tasks finished before this cycle: not open at its
    /// start and not dispatched during it.
    pub before_cycle: Vec<String>,
    /// The commands that mark exactly the `before_cycle` checks verified
    /// (`todo verify --mark-verified --only <ids> --note "..."`), at most
    /// [`CLEAR_IDS_PER_COMMAND`] IDs each. Empty when `phase run test` runs every
    /// pending check (`deferred_checks = "all"`) or nothing is from before the cycle.
    pub clear_commands: Vec<String>,
}

/// The most task IDs one clear command names, so the command line stays short.
pub const CLEAR_IDS_PER_COMMAND: usize = 100;

/// The commands that clear `before_cycle` without touching any cycle task:
/// `--only` names exactly those IDs, never `--before`.
fn clear_commands(before_cycle: &[String]) -> Vec<String> {
    before_cycle
        .chunks(CLEAR_IDS_PER_COMMAND)
        .map(|ids| {
            format!(
                "todo verify --mark-verified --only {} --note \"...\"",
                ids.join(",")
            )
        })
        .collect()
}

/// The frozen cycle scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScopeStatus {
    /// Only these task or milestone IDs are in scope; empty means all tasks.
    pub only: Vec<String>,
    /// These task or milestone IDs are left out.
    pub exclude: Vec<String>,
}

/// The three stamps of a cycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StampsStatus {
    /// The latest `phase run test` stamp.
    pub test: Option<StampStatus>,
    /// The latest `phase run build` stamp.
    pub build: Option<StampStatus>,
    /// The latest `phase run live-check` stamp.
    pub live: Option<StampStatus>,
}

/// One stamp and whether it is still fresh (DEC-019).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StampStatus {
    /// The HEAD SHA the command ran on.
    pub sha: String,
    /// When the stamp was recorded.
    pub at: String,
    /// The command that ran.
    pub command: String,
    /// Its exit code.
    pub exit_code: i32,
    /// Pass or fail.
    pub outcome: StampOutcome,
    /// True when no path outside clean_ignore changed since `sha` or is dirty.
    pub fresh: bool,
    /// The paths that make the stamp stale.
    pub stale_paths: Vec<String>,
    /// Why freshness could not be checked, if it could not (counts as stale).
    pub error: Option<String>,
}

/// The last plain run of each target since the cycle ended.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AfterCycleStatus {
    /// The last plain test run.
    pub test: Option<AfterRunStatus>,
    /// The last plain build run.
    pub build: Option<AfterRunStatus>,
    /// The last plain live check.
    pub live_check: Option<AfterRunStatus>,
}

/// One plain run and whether its result still holds.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AfterRunStatus {
    /// The run as recorded in the cycle state.
    #[serde(flatten)]
    pub run: RunRecord,
    /// True when no path outside clean_ignore changed since the run or is dirty.
    pub fresh: bool,
    /// The paths that changed since the run.
    pub stale_paths: Vec<String>,
    /// Why freshness could not be checked, if it could not (counts as stale).
    pub error: Option<String>,
}

/// The gates for the next transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GateStatus {
    /// True when the gates were evaluated (a cycle is active and config loaded).
    pub checked: bool,
    /// The phase `phase advance` would enter.
    pub next_phase: Option<PhaseKind>,
    /// True when the gates were checked and nothing blocks.
    pub can_advance: bool,
    /// Every unmet condition with its fix command.
    pub blockers: Vec<GateBlocker>,
    /// Non-blocking notes from the gates, such as a custom gate command that
    /// `phase status` did not run (DEC-032). Empty when the gates were not checked.
    pub notes: Vec<String>,
    /// Why the gates could not be evaluated, if they could not.
    pub error: Option<String>,
}

/// One in-scope task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskStatus {
    /// Task ID.
    pub id: String,
    /// Task title.
    pub title: String,
    /// todo status: open, claimed, blocked, done, ...
    pub status: String,
    /// todo difficulty level, which picks the worker (DEC-016).
    pub level: Option<u8>,
    /// Parent milestone, if any.
    pub milestone: Option<String>,
    /// True when the task was open, claimed or blocked at cycle start.
    pub open_at_start: bool,
    /// True when the task was deferred out of the cycle.
    pub deferred: bool,
    /// The latest dispatch record for the task this cycle.
    pub dispatch: Option<DispatchRecord>,
    /// The todo dependencies that are not finished yet; such a task is not
    /// dispatched until they are.
    pub waiting_on: Vec<String>,
    /// The commit `phase land` fast-forwarded the target branch to for this
    /// task, from its last land record this cycle (DEC-037). `None` when the
    /// task has not landed.
    pub landed: Option<String>,
    /// True when `phase leave` removed the worktree and branch of the task's
    /// last land this cycle (DEC-037).
    pub left: bool,
}

/// Where the config shown and used by the gates came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigSource {
    /// The accepted copy frozen at `phase start`.
    Accepted,
    /// The working phase.toml (no accepted copy yet).
    Working,
    /// Neither exists.
    None,
}

/// How the working phase.toml compares with the accepted copy (DEC-017).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigStatus {
    /// The config the gates and stamp freshness used.
    pub source: ConfigSource,
    /// An accepted copy exists.
    pub has_accepted: bool,
    /// A working phase.toml exists.
    pub has_working: bool,
    /// Some change loosens the rules and needs `phase config accept`.
    pub has_loosening: bool,
    /// Every classified change from accepted to working.
    pub changes: Vec<Change>,
    /// The workers in force per level: the running cycle's, else those the next
    /// `phase start` would freeze (DEC-067).
    pub agent_levels: BTreeMap<u8, Vec<AgentSpec>>,
    /// The levels whose workers phase.toml sets itself.
    pub overridden_levels: Vec<u8>,
    /// The levels where phase.toml still holds the defaults an older `phase init`
    /// wrote; they are ignored.
    pub ignored_levels: Vec<u8>,
    /// Why a config could not be read, if one could not.
    pub error: Option<String>,
}

/// State and journal integrity (DEC-017).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IntegrityStatus {
    /// True when the hash chain verifies.
    pub ok: bool,
    /// Every mismatch found.
    pub mismatches: Vec<String>,
}

/// Runs `phase status` in the repository at `ctx.dir`, reading tasks from the
/// `todo` CLI.
///
/// `--refresh-cache`, or the environment variable [`REFRESH_CACHE_ENV`] set to
/// anything but an empty value or `0`, forces a new build-cache walk.
pub fn run(args: &StatusArgs, ctx: &Ctx) -> Result<Report, PhaseError> {
    let repo = Repo::discover(&ctx.dir)?;
    let todo = TodoCli::default().with_cwd(repo.root());
    let dossier = DossierCli::default().with_cwd(repo.root());
    let mut effective = args.clone();
    effective.refresh_cache = args.refresh_cache
        || std::env::var_os(REFRESH_CACHE_ENV).is_some_and(|v| !v.is_empty() && v != "0");
    run_in_args(&repo, &todo, &dossier, &effective)
}

/// The status data plus what the next-step hints need: the frozen cycle state,
/// the config the gates used, and the in-scope tasks todo reports open.
struct Gathered {
    data: StatusData,
    state: CycleState,
    config: Option<CompiledConfig>,
    ready: Vec<TaskInfo>,
}

/// Runs `phase status` in `repo`, reading tasks from `todo` and findings from
/// the `dossier` CLI in the repository root.
pub fn run_in<T>(repo: &Repo, todo: &T) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    run_in_with(repo, todo, false)
}

/// Like [`run_in`]. With `refresh_cache` the build-cache size is walked again
/// even when a recent measurement is stored (T-063).
pub fn run_in_with<T>(repo: &Repo, todo: &T, refresh_cache: bool) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let dossier = DossierCli::default().with_cwd(repo.root());
    run_in_with_dossier(repo, todo, &dossier, refresh_cache)
}

/// Like [`run_in_with`], reading the findings the `LIVE_TEST -> DONE` gate
/// needs from `dossier` (DEC-027). The custom gate commands are not run
/// (DEC-032); see [`run_in_with_options`].
pub fn run_in_with_dossier<T, D>(
    repo: &Repo,
    todo: &T,
    dossier: &D,
    refresh_cache: bool,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    run_in_with_options(repo, todo, dossier, refresh_cache, CustomCommands::Skip)
}

/// Like [`run_in_with_dossier`], with `custom` deciding whether the configured
/// custom gate commands run or are only noted (DEC-032). `phase status --gates`
/// passes [`CustomCommands::Run`].
pub fn run_in_with_options<T, D>(
    repo: &Repo,
    todo: &T,
    dossier: &D,
    refresh_cache: bool,
    custom: CustomCommands,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    run_in_listing(repo, todo, dossier, refresh_cache, custom, false)
}

/// Like [`run_in`], applying every flag in `args` and reading findings from the
/// `dossier` CLI in the repository root.
pub fn run_in_with_args<T>(repo: &Repo, todo: &T, args: &StatusArgs) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let dossier = DossierCli::default().with_cwd(repo.root());
    run_in_args(repo, todo, &dossier, args)
}

/// Like [`run_in_with_options`]. With `list_deferred` (`phase status
/// --deferred`) the human report lists the pending deferred checks by task ID
/// and prints the commands that clear the ones from earlier tasks.
pub fn run_in_listing<T, D>(
    repo: &Repo,
    todo: &T,
    dossier: &D,
    refresh_cache: bool,
    custom: CustomCommands,
    list_deferred: bool,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let args = StatusArgs {
        refresh_cache,
        gates: custom == CustomCommands::Run,
        deferred: list_deferred,
        full: false,
    };
    run_in_args(repo, todo, dossier, &args)
}

/// Runs `phase status` in `repo` with the given `args`, `todo` and `dossier`.
pub fn run_in_args<T, D>(
    repo: &Repo,
    todo: &T,
    dossier: &D,
    args: &StatusArgs,
) -> Result<Report, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let custom = if args.gates {
        CustomCommands::Run
    } else {
        CustomCommands::Skip
    };
    let gathered = gather(repo, todo, dossier, args.refresh_cache, custom)?;
    let next = next_for(&gathered);
    let human = render_human_full(&gathered.data, args.deferred, args.full);
    let value = serde_json::to_value(&gathered.data)
        .map_err(|err| PhaseError::command_failed(format!("cannot encode the report: {err}")))?;
    Ok(Report::new("status", value, human).with_next(next))
}

/// Gathers the status of `repo`, reading findings from the `dossier` CLI in
/// the repository root. Fails only when the state file cannot be read.
pub fn collect<T>(repo: &Repo, todo: &T) -> Result<StatusData, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let dossier = DossierCli::default().with_cwd(repo.root());
    collect_with_dossier(repo, todo, &dossier)
}

/// Like [`collect`], reading findings from `dossier` (DEC-027).
pub fn collect_with_dossier<T, D>(
    repo: &Repo,
    todo: &T,
    dossier: &D,
) -> Result<StatusData, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    gather(repo, todo, dossier, false, CustomCommands::Skip).map(|gathered| gathered.data)
}

fn gather<T, D>(
    repo: &Repo,
    todo: &T,
    dossier: &D,
    refresh_cache: bool,
    custom: CustomCommands,
) -> Result<Gathered, PhaseError>
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let store = StateStore::from_repo(repo);
    let state = store.read_unlocked()?;

    let (config_status, config, working) = config_status(repo, &state);
    let clean_ignore: Vec<String> = config.as_ref().map_or_else(
        || {
            DEFAULT_CLEAN_IGNORE
                .iter()
                .map(|p| (*p).to_owned())
                .collect()
        },
        |config| config.clean_ignore().to_vec(),
    );

    let stamps = StampsStatus {
        test: state
            .test_stamp
            .as_ref()
            .map(|stamp| stamp_status(repo, stamp, &clean_ignore)),
        build: state
            .build_stamp
            .as_ref()
            .map(|stamp| stamp_status(repo, stamp, &clean_ignore)),
        live: state
            .live_stamp
            .as_ref()
            .map(|stamp| stamp_status(repo, stamp, &clean_ignore)),
    };

    let after_cycle = (!is_active(state.phase) && !state.after_cycle.is_empty()).then(|| {
        let of = |run: &Option<RunRecord>| {
            run.as_ref()
                .map(|run| after_run_status(repo, run, &clean_ignore))
        };
        AfterCycleStatus {
            test: of(&state.after_cycle.test),
            build: of(&state.after_cycle.build),
            live_check: of(&state.after_cycle.live_check),
        }
    });

    let gates = gate_status(&state, config.as_ref(), repo, todo, dossier, custom);
    let (tasks, tasks_error, ready) = if state.phase == PhaseKind::Off {
        (Vec::new(), None, Vec::new())
    } else {
        match in_scope_tasks(&state, todo) {
            Ok(in_scope) => {
                let ready: Vec<TaskInfo> = in_scope
                    .iter()
                    .filter(|task| task.status.eq_ignore_ascii_case("open"))
                    .filter(|task| task.waiting_on.is_empty())
                    .cloned()
                    .collect();
                (task_statuses(&state, in_scope), None, ready)
            }
            Err(err) => (Vec::new(), Some(err.to_string()), Vec::new()),
        }
    };

    let deferred = deferral_statuses(&state, &tasks, todo);
    let deferred_checks = if state.phase == PhaseKind::Off {
        None
    } else {
        let mode = config
            .as_ref()
            .map_or(DeferredChecks::default(), |config| config.deferred_checks());
        deferred_checks_status(&state, todo, mode)
    };

    let build_cache = build_cache_status(repo, config.as_ref(), refresh_cache);

    let integrity = match integrity::diagnose(&store) {
        Ok(mismatches) => IntegrityStatus {
            ok: mismatches.is_empty(),
            mismatches,
        },
        Err(err) => IntegrityStatus {
            ok: false,
            mismatches: vec![err.to_string()],
        },
    };

    let warnings = warnings(repo, &state, config.as_ref(), working.as_ref());
    let now = Utc::now();
    let journal_entries = store.read_journal().ok();
    let cycle_list = journal_entries
        .as_deref()
        .map(|entries| timing::cycle_times(entries, now));
    let time = if state.phase == PhaseKind::Off {
        None
    } else {
        cycle_list
            .as_ref()
            .and_then(|cycles| cycles.last().cloned())
    };
    let latest_test = if is_active(state.phase) {
        state.runs.test.as_ref()
    } else {
        state.after_cycle.test.as_ref().or(state.runs.test.as_ref())
    };
    let test_selection = latest_test
        .and_then(|run| run.selection.as_ref())
        .map(TestSelectionStatus::from_selection);
    let test_exceptions = config
        .as_ref()
        .map(open_test_exceptions)
        .unwrap_or_default();
    let cycles_slice = cycle_list.as_deref().unwrap_or(&[]);
    let raw_audit = read_last_audit(store.phase_dir());
    let last_audit = raw_audit.as_ref().map(|audit| LastAuditStatus {
        audit: audit.clone(),
        cycles_since: finished_cycles_since(cycles_slice, Some(&audit.at)),
    });
    let uses_selection = uses_test_selection(
        store.phase_dir(),
        config.as_ref(),
        working.as_ref(),
        test_selection.as_ref(),
        last_audit.as_ref(),
        journal_entries.as_deref(),
    );
    let audit_hint = audit_hint(
        state.phase,
        uses_selection,
        last_audit.as_ref(),
        cycles_slice,
    );
    let bypassed = journal_entries.as_deref().map_or_else(Vec::new, bypassed);
    let build_passed = stamps
        .build
        .as_ref()
        .is_some_and(|stamp| stamp.fresh && stamp.outcome == StampOutcome::Pass);
    let queue = queue_status(
        &queue::snapshot(),
        repo.root(),
        state.phase,
        build_passed,
        now,
        queue_folder_usable(),
    );

    let data = StatusData {
        phase: state.phase,
        cycle_id: state.cycle_id.clone(),
        started_at: state.started_at.clone(),
        time,
        outcome: state.outcome,
        scope: ScopeStatus {
            only: state.scope_only.clone(),
            exclude: state.scope_exclude.clone(),
        },
        open_at_start: state.open_at_start.clone(),
        stamps,
        after_cycle,
        runs: state.runs.clone(),
        test_selection,
        test_exceptions,
        last_audit,
        audit_hint,
        baseline: state.baseline.clone(),
        live_start_max_task_id: state.live_start_max_task_id,
        gates,
        tasks,
        tasks_error,
        deferred,
        adopted: state.adopted.clone(),
        deferred_checks,
        config: config_status,
        warnings,
        build_cache,
        queue,
        land: LandLine::at(repo.phase_dir()).snapshot(),
        land_check_line: LandCheckLine::at(repo.phase_dir()).snapshot(),
        integrity,
        bypassed,
    };
    Ok(Gathered {
        data,
        state,
        config,
        ready,
    })
}

/// The config warnings of `phase status`. A cycle that an older phase started
/// keeps the warnings it had. With no cycle running, `phase start` reads the
/// working phase.toml next, so that one is judged for the rule of DEC-079.
fn warnings(
    repo: &Repo,
    state: &CycleState,
    config: Option<&CompiledConfig>,
    working: Option<&CompiledConfig>,
) -> Vec<String> {
    let active = is_active(state.phase);
    let mut warnings = config.map_or_else(Vec::new, |config| {
        let rule_applies =
            config.test_select_enforced() && (!active || state.active_test_rule().is_some());
        config_warnings(config, rule_applies)
    });
    if !active && let Some(working) = working {
        warnings.extend(rule::waiting_refusals(repo.root(), working));
    }
    warnings
}

/// The `[[test_select.exception]]` entries of `config`, each marked with
/// whether its `until` has passed (DEC-079).
fn open_test_exceptions(config: &CompiledConfig) -> Vec<TestExceptionStatus> {
    config
        .raw
        .test_select
        .exception
        .iter()
        .map(|exception| TestExceptionStatus {
            stack: exception.stack,
            reason: exception.reason.clone(),
            until: exception.until,
            expired: rule::is_expired(exception),
        })
        .collect()
}

/// Reads `<phase_dir>/test-select/last-audit.json`; `None` when absent or unreadable.
fn read_last_audit(phase_dir: &Path) -> Option<LastAudit> {
    let raw = fs::read_to_string(LastAudit::path_in(phase_dir)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn parse_rfc3339(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

/// Number of finished cycles (those with `ended_at`). With `since` set, counts
/// only cycles finished strictly after that timestamp; without it, counts all
/// finished cycles.
fn finished_cycles_since(cycles: &[CycleTimes], since: Option<&str>) -> usize {
    match since {
        None => cycles
            .iter()
            .filter(|cycle| cycle.ended_at.is_some())
            .count(),
        Some(since) => {
            let Some(cutoff) = parse_rfc3339(since) else {
                return 0;
            };
            cycles
                .iter()
                .filter_map(|cycle| cycle.ended_at.as_deref())
                .filter_map(parse_rfc3339)
                .filter(|ended| *ended > cutoff)
                .count()
        }
    }
}

/// True when `test_cmd` or a `[[test_stages]]` command runs `phase test-changed`
/// to select tests (excluding `--all` and `--audit`).
fn config_uses_test_changed(config: &CompiledConfig) -> bool {
    config
        .test_stages()
        .iter()
        .map(|stage| stage.cmd.as_str())
        .chain(config.raw.test_cmd.as_deref())
        .any(command_runs_test_changed)
}

fn command_runs_test_changed(command: &str) -> bool {
    let Some(starts) = shell::command_starts(command) else {
        return false;
    };
    starts.iter().any(|start| {
        whole_suite::test_changed_args(start).is_some_and(|args| {
            whole_suite::test_changed_runs(&args)
                && !args.contains(&"--all")
                && !args.contains(&"--audit")
        })
    })
}

/// True when the project uses `phase test-changed`: either its latest test run,
/// pass store, last audit, journal or configured commands use it.
fn uses_test_selection(
    phase_dir: &Path,
    config: Option<&CompiledConfig>,
    working: Option<&CompiledConfig>,
    test_selection: Option<&TestSelectionStatus>,
    last_audit: Option<&LastAuditStatus>,
    journal: Option<&[JournalEntry]>,
) -> bool {
    if test_selection.is_some() || last_audit.is_some() {
        return true;
    }
    if config.is_some_and(config_uses_test_changed) || working.is_some_and(config_uses_test_changed)
    {
        return true;
    }
    if phase_dir.join(STORE_DIR).join(STORE_FILE).is_file() {
        return true;
    }
    journal.is_some_and(|entries| {
        entries.iter().any(|entry| {
            matches!(entry.action.as_str(), "run_test" | "plain_run")
                && entry.details.get("selection").is_some_and(Value::is_object)
        })
    })
}

/// Hint to run `phase test-changed --audit` in DONE or OFF when the project uses
/// `phase test-changed` and at least [`AUDIT_HINT_CYCLES`] cycles finished since
/// the last audit (or in total when there was no audit).
fn audit_hint(
    phase: PhaseKind,
    uses_selection: bool,
    last_audit: Option<&LastAuditStatus>,
    cycles: &[CycleTimes],
) -> Option<String> {
    if is_active(phase) || !uses_selection {
        return None;
    }
    match last_audit {
        Some(audit) if audit.cycles_since >= AUDIT_HINT_CYCLES => Some(format!(
            "{} cycles finished since the last audit; run `phase test-changed --audit` in DONE",
            audit.cycles_since
        )),
        Some(_) => None,
        None => {
            let finished = finished_cycles_since(cycles, None);
            (finished >= AUDIT_HINT_CYCLES).then(|| {
                format!(
                    "{finished} cycles finished without an audit; run `phase test-changed --audit` in DONE"
                )
            })
        }
    }
}

/// The next commands for a gathered status. With a config the next-step rules
/// (DEC-015) decide; without one they cannot run, so a plain fallback answers.
/// When the build cache exceeds `max_build_cache_gb` (DEC-024), `phase finish`
/// (in DONE) or `phase run clean` (in OFF) is placed first in `next`.
fn next_for(gathered: &Gathered) -> Vec<String> {
    let mut next = match &gathered.config {
        Some(config) => next::next_steps(
            &gathered.state,
            config,
            &gathered.data.gates.blockers,
            &gathered.ready,
        ),
        None => fallback_next(&gathered.data),
    };
    next.extend(baseline_next(gathered.data.baseline.as_ref()));
    next.extend(
        gathered
            .data
            .deferred
            .iter()
            .filter_map(|deferral| deferral.close_command.clone()),
    );
    let now = Utc::now();
    for task in &gathered.data.tasks {
        if !task.deferred
            && task.status.eq_ignore_ascii_case("open")
            && let Some(record) = &task.dispatch
            && is_stale_unconfirmed(record, now)
        {
            let cmd = format!("phase dispatch {} --again", task.id);
            if !next.contains(&cmd) {
                next.push(cmd);
            }
        }
    }
    if gathered.data.build_cache.over {
        let cleanup = match gathered.state.phase {
            PhaseKind::Done => Some("phase finish"),
            PhaseKind::Off => Some("phase run clean"),
            _ => None,
        };
        if let Some(cmd) = cleanup {
            next.retain(|item| item != cmd);
            next.insert(0, cmd.to_owned());
        }
    }
    next
}

/// The baseline next commands (T-175): `phase baseline accept` while the baseline
/// is proposed, then one `todo add` per failing step so the failures get filed.
fn baseline_next(baseline: Option<&Baseline>) -> Vec<String> {
    let Some(baseline) = baseline else {
        return Vec::new();
    };
    let mut next = Vec::new();
    if baseline.accepted_at.is_none() {
        next.push("phase baseline accept --reason \"<why>\"".to_owned());
    }
    for step in &baseline.failed_steps {
        next.push(format!("todo add --title \"Fix {step}\" ..."));
    }
    next
}

/// Loads the accepted and the working config, classifies the differences and
/// returns the config to use (accepted copy, else working file) plus the
/// working config itself.
fn config_status(
    repo: &Repo,
    state: &CycleState,
) -> (ConfigStatus, Option<CompiledConfig>, Option<CompiledConfig>) {
    let mut errors: Vec<String> = Vec::new();
    let accepted = accepted::load_accepted(repo).unwrap_or_else(|err| {
        errors.push(format!("accepted copy: {err}"));
        None
    });
    let working = config::load_discovered(repo.root()).unwrap_or_else(|err| {
        errors.push(format!("phase.toml: {err}"));
        None
    });

    let changes = match (&accepted, &working) {
        (Some(acc), Some(work)) => accepted::classify(&acc.raw, &work.raw),
        _ => Vec::new(),
    };
    let has_loosening = changes
        .iter()
        .any(|change| change.kind == ChangeKind::Loosening);
    let has_accepted = accepted.is_some();
    let has_working = working.is_some();
    // The hint to delete old defaults is about the file, not the accepted copy.
    let ignored_levels: Vec<u8> = working
        .iter()
        .flat_map(|config| old_default_levels(&config.raw))
        .collect();
    let (source, chosen) = match (accepted, working.clone()) {
        (Some(acc), _) => (ConfigSource::Accepted, Some(acc)),
        (None, Some(work)) => (ConfigSource::Working, Some(work)),
        (None, None) => (ConfigSource::None, None),
    };
    let chosen = chosen.map(|config| {
        if matches!(state.phase, PhaseKind::Off | PhaseKind::Done) {
            config
        } else {
            config.with_frozen_levels(&state.agent_levels)
        }
    });
    let overridden_levels: Vec<u8> = chosen
        .iter()
        .flat_map(|config| {
            let old = old_default_levels(&config.raw);
            config
                .raw
                .agents
                .levels
                .keys()
                .filter_map(|key| key.parse::<u8>().ok())
                .filter(move |level| !old.contains(level))
        })
        .collect();

    let status = ConfigStatus {
        source,
        has_accepted,
        has_working,
        has_loosening,
        changes,
        agent_levels: chosen
            .as_ref()
            .map(|config| config.agent_levels.clone())
            .unwrap_or_default(),
        overridden_levels,
        ignored_levels,
        error: if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    };
    (status, chosen, working)
}

/// The levels where `config` holds the defaults an older `phase init` wrote.
fn old_default_levels(config: &PhaseConfig) -> Vec<u8> {
    config
        .agents
        .levels
        .iter()
        .filter_map(|(key, specs)| Some((key.parse::<u8>().ok()?, specs)))
        .filter(|(level, specs)| levels::is_old_default(*level, specs))
        .map(|(level, _)| level)
        .collect()
}

/// A stamp and its freshness. Fails closed: an error counts as stale.
fn stamp_status(repo: &Repo, stamp: &Stamp, clean_ignore: &[String]) -> StampStatus {
    let (fresh, stale_paths, error) = match repo.stale_paths(&stamp.sha, clean_ignore) {
        Ok(paths) => (paths.is_empty(), paths, None),
        Err(err) => (false, Vec::new(), Some(err.to_string())),
    };
    StampStatus {
        sha: stamp.sha.clone(),
        at: stamp.at.clone(),
        command: stamp.command.clone(),
        exit_code: stamp.exit_code,
        outcome: stamp.outcome,
        fresh,
        stale_paths,
        error,
    }
}

/// A plain run and its freshness. Fails closed like [`stamp_status`].
fn after_run_status(repo: &Repo, run: &RunRecord, clean_ignore: &[String]) -> AfterRunStatus {
    let (fresh, stale_paths, error) = match repo.stale_paths(&run.sha, clean_ignore) {
        Ok(paths) => (paths.is_empty(), paths, None),
        Err(err) => (false, Vec::new(), Some(err.to_string())),
    };
    AfterRunStatus {
        run: run.clone(),
        fresh,
        stale_paths,
        error,
    }
}

/// `Since the cycle: test pass, build pass at 3a8ad50.` The commit is named
/// once when all runs checked the same one.
fn after_cycle_line(after: &AfterCycleStatus) -> Option<String> {
    let runs: Vec<(&str, &AfterRunStatus)> = [
        ("test", after.test.as_ref()),
        ("build", after.build.as_ref()),
        ("live-check", after.live_check.as_ref()),
    ]
    .into_iter()
    .filter_map(|(label, run)| run.map(|run| (label, run)))
    .collect();
    let first = runs.first()?.1.run.sha.as_str();
    let same = runs.iter().all(|(_, status)| status.run.sha == first);
    let short = |sha: &str| sha.get(..7).unwrap_or(sha).to_owned();
    let parts: Vec<String> = runs
        .iter()
        .map(|(label, status)| {
            let mut text = format!("{label} {}", status.run.outcome);
            if !status.fresh {
                text.push_str(" (stale)");
            }
            if !same {
                text.push_str(&format!(" at {}", short(&status.run.sha)));
            }
            text
        })
        .collect();
    let commit = if same {
        format!(" at {}", short(first))
    } else {
        String::new()
    };
    Some(format!("Since the cycle: {}{commit}.", parts.join(", ")))
}

/// Evaluates the gates for the next transition while a cycle is active. With
/// `custom` set to [`CustomCommands::Skip`] the custom gate commands are noted,
/// not run (DEC-032).
fn gate_status<T, D>(
    state: &CycleState,
    config: Option<&CompiledConfig>,
    repo: &Repo,
    todo: &T,
    dossier: &D,
    custom: CustomCommands,
) -> GateStatus
where
    T: TodoInspector + ?Sized,
    D: DossierInspector + ?Sized,
{
    let next_phase = gates::next_phase(state.phase);
    let unchecked = |error: Option<String>| GateStatus {
        checked: false,
        next_phase,
        can_advance: false,
        blockers: Vec::new(),
        notes: Vec::new(),
        error,
    };
    if !is_active(state.phase) {
        return unchecked(None);
    }
    let Some(config) = config else {
        return unchecked(Some(
            "no phase.toml is available, so the gates cannot be checked".to_owned(),
        ));
    };
    match gates::check_advance_report_with(state, config, repo, todo, dossier, custom) {
        Ok(report) => GateStatus {
            checked: true,
            next_phase,
            can_advance: report.blockers.is_empty(),
            blockers: report.blockers,
            notes: report.notes,
            error: None,
        },
        Err(err) => unchecked(Some(err.to_string())),
    }
}

/// The deferred verify checks todo reports as pending (DEC-038), split into the
/// ones from tasks finished before this cycle. `None` when todo cannot tell or
/// none are pending.
fn deferred_checks_status<T>(
    state: &CycleState,
    todo: &T,
    mode: DeferredChecks,
) -> Option<DeferredChecksStatus>
where
    T: TodoInspector + ?Sized,
{
    let pending = todo
        .pending_deferred_checks()
        .ok()
        .filter(|ids| !ids.is_empty())?;
    let cycle_tasks = cycle_check_ids_among(state, todo, &pending);
    let before_cycle: Vec<String> = pending
        .iter()
        .filter(|id| !cycle_tasks.iter().any(|task| task.eq_ignore_ascii_case(id)))
        .cloned()
        .collect();
    let clear_commands = match mode {
        DeferredChecks::Cycle => clear_commands(&before_cycle),
        DeferredChecks::All => Vec::new(),
    };
    Some(DeferredChecksStatus {
        pending,
        mode,
        cycle_tasks,
        before_cycle,
        clear_commands,
    })
}

/// The in-scope tasks, sorted by ID: open now, open at cycle start, or dispatched this cycle.
fn in_scope_tasks<T>(state: &CycleState, todo: &T) -> Result<Vec<TaskInfo>, PhaseError>
where
    T: TodoInspector + ?Sized,
{
    let mut tasks: Vec<TaskInfo> = todo
        .open_tasks()?
        .into_iter()
        .filter(|task| gates::is_in_scope(task, state))
        .collect();

    let extra_ids = state
        .open_at_start
        .iter()
        .chain(state.dispatches.iter().map(|record| &record.task_id));
    for id in extra_ids {
        if tasks.iter().any(|task| task.id.eq_ignore_ascii_case(id)) {
            continue;
        }
        match todo.task(id) {
            Ok(task) if gates::is_in_scope(&task, state) => tasks.push(task),
            Ok(_) | Err(PhaseError::GateRefused { .. }) => {}
            Err(err) => return Err(err),
        }
    }
    tasks.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(tasks)
}

/// The status rows for the in-scope tasks from [`in_scope_tasks`].
fn task_statuses(state: &CycleState, tasks: Vec<TaskInfo>) -> Vec<TaskStatus> {
    tasks
        .into_iter()
        .map(|task| {
            let dispatch = state
                .dispatches
                .iter()
                .rev()
                .find(|record| record.task_id.eq_ignore_ascii_case(&task.id))
                .cloned();
            let land = state.land_for(&task.id);
            TaskStatus {
                open_at_start: state
                    .open_at_start
                    .iter()
                    .any(|id| id.eq_ignore_ascii_case(&task.id)),
                deferred: gates::is_deferred(&task.id, state),
                level: task.difficulty,
                dispatch,
                landed: land.map(|land| land.sha.clone()),
                left: land.is_some_and(|land| land.left_at.is_some()),
                waiting_on: task.waiting_on,
                id: task.id,
                title: task.title,
                status: task.status,
                milestone: task.milestone,
            }
        })
        .collect()
}

/// The next commands when no config is loaded, so the next-step rules cannot
/// run. The gates are not checked without a config, so there are no gate fixes
/// to name: `phase start` outside a cycle, `phase init` when no phase.toml
/// exists, and otherwise `phase status`, which shows why the config is unreadable.
fn fallback_next(data: &StatusData) -> Vec<String> {
    if !is_active(data.phase) {
        return vec!["phase start".to_owned()];
    }
    let missing = !data.config.has_accepted && !data.config.has_working;
    let command = if missing {
        "phase init"
    } else {
        "phase status"
    };
    vec![command.to_owned()]
}

/// The human report of [`StatusData`].
pub fn render_human(data: &StatusData) -> String {
    render_human_with(data, false)
}

/// The deferred-check lines (DEC-038): one count line, and with `list_ids`
/// (`phase status --deferred`) the task IDs and the commands that clear the
/// checks from earlier tasks. The clear commands name those IDs with `--only`
/// and never `--before`, which would also cover cycle tasks.
fn deferred_check_lines(checks: &DeferredChecksStatus, list_ids: bool) -> Vec<String> {
    let total = checks.pending.len();
    let mut lines = Vec::new();
    match checks.mode {
        DeferredChecks::All => {
            lines.push(format!(
                "Deferred checks pending: {total} (phase run test runs them all; phase status --deferred lists them)"
            ));
            if list_ids {
                lines.push(format!("  pending: {}", checks.pending.join(", ")));
            }
        }
        DeferredChecks::Cycle => {
            let earlier = checks.before_cycle.len();
            let from_cycle = total.saturating_sub(earlier);
            let earlier_text = if earlier == 0 {
                String::new()
            } else {
                format!("; {earlier} from earlier tasks, not run by phase run test")
            };
            lines.push(format!(
                "Deferred checks pending: {total} ({from_cycle} from this cycle, run by phase run test{earlier_text}; phase status --deferred lists them)"
            ));
            if list_ids {
                // `cycle_tasks` is the whole cycle scope, so a task with no pending
                // check (a blocked one, say) is left out: only the pending ones count.
                let listed: Vec<&str> = checks
                    .cycle_tasks
                    .iter()
                    .filter(|id| {
                        checks
                            .pending
                            .iter()
                            .any(|pending| pending.eq_ignore_ascii_case(id.as_str()))
                    })
                    .map(String::as_str)
                    .collect();
                if !listed.is_empty() {
                    lines.push(format!(
                        "  from this cycle (phase run test runs them): {}",
                        listed.join(", ")
                    ));
                }
                if earlier > 0 {
                    lines.push(format!(
                        "  from earlier tasks (not run by phase run test): {}",
                        checks.before_cycle.join(", ")
                    ));
                    lines.push("  clear the earlier ones:".to_owned());
                    for command in &checks.clear_commands {
                        lines.push(format!("    {command}"));
                    }
                }
            }
        }
    }
    lines
}

/// Like [`render_human`]. With `list_deferred` (`phase status --deferred`) the
/// pending deferred checks are listed by task ID instead of only counted.
pub fn render_human_with(data: &StatusData, list_deferred: bool) -> String {
    render_human_full(data, list_deferred, false)
}

/// Like [`render_human_with`]. With `full` (`phase status --full`) DONE and OFF
/// print the full report and stale stamps list their changed files once per
/// distinct file list.
pub fn render_human_full(data: &StatusData, list_deferred: bool, full: bool) -> String {
    if !full && !is_active(data.phase) {
        return render_short_human(data, list_deferred);
    }

    let mut lines: Vec<String> = Vec::new();
    lines.extend(header_lines(data));

    lines.push("Stamps:".to_owned());
    for (label, stamp) in [
        ("test", &data.stamps.test),
        ("build", &data.stamps.build),
        ("live-check", &data.stamps.live),
    ] {
        lines.push(format!("  {label}: {}", stamp_text(stamp.as_ref())));
    }
    if full {
        lines.extend(full_stale_file_lines(&data.stamps));
    }
    lines.extend(run_lines(&data.runs));
    lines.extend(selection_lines(data.test_selection.as_ref()));
    lines.extend(baseline_lines(data.baseline.as_ref()));
    if let Some(max) = data.live_start_max_task_id {
        lines.push(format!("LIVE_TEST began at task T-{max:03}"));
    }

    lines.extend(gate_lines(data));
    lines.extend(task_lines(data));

    lines.extend(deferred_lines(&data.deferred));
    lines.extend(adopted_lines(&data.adopted));

    if let Some(checks) = &data.deferred_checks {
        lines.extend(deferred_check_lines(checks, list_deferred));
    }

    lines.extend(config_lines(&data.config));
    lines.extend(test_exception_lines(&data.test_exceptions));
    lines.extend(last_audit_line(data.last_audit.as_ref()));
    if let Some(hint) = &data.audit_hint {
        lines.push(format!("hint: {hint}"));
    }
    for warning in &data.warnings {
        lines.push(format!("warning: {warning}"));
    }
    lines.extend(build_cache_lines(&data.build_cache));
    lines.extend(integrity_lines(&data.integrity));

    lines.join("\n")
}

/// The short human report for DONE and OFF (GitHub #37).
fn render_short_human(data: &StatusData, list_deferred: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.extend(header_lines(data));
    lines.push(short_stamps_line(&data.stamps));
    lines.extend(selection_lines(data.test_selection.as_ref()));
    lines.extend(short_task_lines(data));

    let pending_deferred: Vec<DeferralStatus> = data
        .deferred
        .iter()
        .filter(|d| d.close_command.is_some() || !task_is_done(&data.tasks, &d.deferral.task_id))
        .cloned()
        .collect();
    lines.extend(deferred_lines(&pending_deferred));

    let pending_adopted: Vec<Adoption> = data
        .adopted
        .iter()
        .filter(|a| !task_is_done(&data.tasks, &a.task_id))
        .cloned()
        .collect();
    lines.extend(adopted_lines(&pending_adopted));

    if let Some(checks) = &data.deferred_checks {
        lines.extend(deferred_check_lines(checks, list_deferred));
    }

    lines.extend(short_config_lines(&data.config));
    lines.extend(test_exception_lines(&data.test_exceptions));
    lines.extend(last_audit_line(data.last_audit.as_ref()));
    if let Some(hint) = &data.audit_hint {
        lines.push(format!("hint: {hint}"));
    }
    for warning in &data.warnings {
        lines.push(format!("warning: {warning}"));
    }
    if data.build_cache.over {
        lines.extend(build_cache_lines(&data.build_cache));
    }
    lines.extend(integrity_lines(&data.integrity));
    lines.push("Run `phase status --full` for the full report.".to_owned());

    lines.join("\n")
}

fn header_lines(data: &StatusData) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut head = format!("Phase: {}", data.phase);
    if let Some(cycle_id) = &data.cycle_id {
        head.push_str(&format!(" (cycle {cycle_id}"));
        if let Some(started_at) = &data.started_at {
            head.push_str(&format!(", started {started_at}"));
        }
        head.push(')');
    }
    lines.push(head);
    if let Some(outcome) = data.outcome {
        lines.push(format!("Outcome: {outcome}"));
    }
    lines.extend(data.after_cycle.as_ref().and_then(after_cycle_line));
    if data.phase != PhaseKind::Off {
        lines.push(format!(
            "Scope: {}",
            scope_text(&data.scope.only, &data.scope.exclude)
        ));
    }
    if let Some(times) = &data.time {
        lines.push(format!("Time: {}", format_cycle_times(times)));
    }
    if let Some(summary) = &data.queue.summary {
        lines.push(format!("Queue: {summary}"));
        if data.queue.needed_lane == Some(Lane::Compute) || summary.contains("compute lane") {
            for holder in &data.queue.lanes.compute.holders {
                for slow in &holder.slow {
                    lines.push(format!("  {}", queue_cmd::format_slow_test(slow)));
                }
            }
        }
    }
    lines.extend(land_line(&data.land, Utc::now()));
    lines.extend(checking_line(&data.land_check_line, Utc::now()));
    lines.extend(bypass_lines(&data.bypassed));
    lines
}

fn task_is_done(tasks: &[TaskStatus], task_id: &str) -> bool {
    tasks
        .iter()
        .find(|task| task.id.eq_ignore_ascii_case(task_id))
        .is_some_and(|task| task.status.eq_ignore_ascii_case("done"))
}

fn short_stamps_line(stamps: &StampsStatus) -> String {
    if stamps.test.is_none() && stamps.build.is_none() && stamps.live.is_none() {
        return "Stamps: none".to_owned();
    }
    let parts: Vec<String> = [
        ("test", &stamps.test),
        ("build", &stamps.build),
        ("live-check", &stamps.live),
    ]
    .into_iter()
    .map(|(label, stamp)| format!("{label} {}", stamp_text(stamp.as_ref())))
    .collect();
    format!("Stamps: {}", parts.join(" · "))
}

fn short_task_lines(data: &StatusData) -> Vec<String> {
    if data.phase == PhaseKind::Off {
        return Vec::new();
    }
    if let Some(error) = &data.tasks_error {
        return vec![format!("Tasks: could not read todo: {error}")];
    }
    if data.tasks.is_empty() {
        return Vec::new();
    }
    let finished = data
        .tasks
        .iter()
        .filter(|task| task.status.eq_ignore_ascii_case("done"))
        .count();
    let unfinished = data.tasks.len() - finished;
    if unfinished == 0 {
        vec![format!("Tasks: {finished} finished")]
    } else {
        vec![format!(
            "Tasks: {finished} finished, {unfinished} unfinished"
        )]
    }
}

/// `tests: 21 of 161 picked, 140 skipped`, followed by one line per stack when
/// several stacks ran (DEC-079).
fn selection_lines(status: Option<&TestSelectionStatus>) -> Vec<String> {
    let Some(status) = status else {
        return Vec::new();
    };
    let sel = &status.selection;
    let whole_run = if sel.stacks.is_empty() || sel.whole.is_empty() {
        sel.all || sel.audit
    } else {
        sel.stacks.keys().all(|name| sel.whole.contains(name))
    };
    let suffix = if !whole_run {
        ""
    } else if sel.audit {
        " (all tests, audit)"
    } else {
        " (all tests)"
    };
    let mut lines = vec![format!(
        "tests: {} of {} picked, {} skipped{suffix}",
        status.picked, status.units, status.skipped
    )];
    if sel.stacks.len() > 1 {
        for (stack, counts) in &sel.stacks {
            let stack_suffix = if !whole_run && sel.whole.contains(stack) {
                " (all tests)"
            } else {
                ""
            };
            lines.push(format!(
                "  {stack}: {} of {} picked, {} skipped{stack_suffix}",
                counts.picked, counts.units, counts.skipped
            ));
        }
    }
    lines
}

/// The open `[[test_select.exception]]` block, empty when there are none (DEC-079).
fn test_exception_lines(exceptions: &[TestExceptionStatus]) -> Vec<String> {
    if exceptions.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("Test exceptions ({}):", exceptions.len())];
    for exception in exceptions {
        let state = if exception.expired { ", expired" } else { "" };
        lines.push(format!(
            "  {}: {} (until {}{state})",
            exception.stack, exception.reason, exception.until
        ));
    }
    lines
}

/// Most missed unit names named on the one-line `Last audit:` summary.
const LAST_AUDIT_MISSED_SHOWN: usize = 5;

/// One line about the last `phase test-changed --audit`, or `None` when none ran.
fn last_audit_line(status: Option<&LastAuditStatus>) -> Option<String> {
    let status = status?;
    let audit = &status.audit;
    let when = parse_rfc3339(&audit.at).map_or_else(
        || audit.at.clone(),
        |time| time.format("%Y-%m-%d %H:%M UTC").to_string(),
    );
    let commit = if audit.commit.trim().is_empty() {
        String::new()
    } else {
        let short = audit.commit.get(..8).unwrap_or(&audit.commit);
        format!(" at {short}")
    };
    let unit_noun = if audit.units == 1 { "unit" } else { "units" };
    let missed = if audit.missed.is_empty() {
        "0 missed".to_owned()
    } else {
        let shown = audit.missed.len().min(LAST_AUDIT_MISSED_SHOWN);
        let mut names = audit.missed[..shown].join(", ");
        if audit.missed.len() > shown {
            names.push_str(&format!(", and {} more", audit.missed.len() - shown));
        }
        format!("{} missed: {names}", audit.missed.len())
    };
    let cycle_noun = if status.cycles_since == 1 {
        "cycle"
    } else {
        "cycles"
    };
    Some(format!(
        "Last audit: {when}{commit} ({} {unit_noun}, {missed}; {} {cycle_noun} since)",
        audit.units, status.cycles_since
    ))
}

fn deferred_lines(deferred: &[DeferralStatus]) -> Vec<String> {
    if deferred.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("Deferred ({}):", deferred.len())];
    for deferral in deferred {
        lines.push(format!(
            "  {}: {}",
            deferral.deferral.task_id, deferral.deferral.reason
        ));
        if let Some(command) = &deferral.close_command {
            lines.push(format!("  close after the hand check: {command}"));
        }
    }
    lines
}

fn adopted_lines(adopted: &[Adoption]) -> Vec<String> {
    if adopted.is_empty() {
        return Vec::new();
    }
    let mut lines = vec![format!("Adopted ({}):", adopted.len())];
    for adoption in adopted {
        lines.push(format!("  {}: {}", adoption.task_id, adoption.reason));
    }
    lines
}

fn integrity_lines(integrity: &IntegrityStatus) -> Vec<String> {
    if integrity.ok {
        return vec!["Integrity: ok".to_owned()];
    }
    let mut lines = vec![format!(
        "Integrity: {} mismatch(es); run `phase repair --reason \"<why>\"`",
        integrity.mismatches.len()
    )];
    for mismatch in &integrity.mismatches {
        lines.push(format!("  - {mismatch}"));
    }
    lines
}

/// Lists the stale files of stamps with more than one stale file (`phase status
/// --full`). Stamps with the exact same list share one line naming them all.
fn full_stale_file_lines(stamps: &StampsStatus) -> Vec<String> {
    let mut groups: Vec<(Vec<&'static str>, &[String])> = Vec::new();
    for (label, stamp) in [
        ("test", stamps.test.as_ref()),
        ("build", stamps.build.as_ref()),
        ("live-check", stamps.live.as_ref()),
    ] {
        let Some(stamp) = stamp else {
            continue;
        };
        if stamp.fresh || stamp.error.is_some() || stamp.stale_paths.len() <= 1 {
            continue;
        }
        let paths = stamp.stale_paths.as_slice();
        if let Some((labels, _)) = groups.iter_mut().find(|(_, existing)| *existing == paths) {
            labels.push(label);
        } else {
            groups.push((vec![label], paths));
        }
    }
    groups
        .into_iter()
        .map(|(labels, paths)| {
            format!(
                "  stale files ({}): {}",
                labels.join(", "),
                paths.join(", ")
            )
        })
        .collect()
}

/// The `Land:` line, only while somebody lands or waits.
fn land_line(land: &LandSnapshot, now: DateTime<Utc>) -> Option<String> {
    if !land.busy && land.waiting.is_empty() {
        return None;
    }
    let mut line = match &land.holder {
        Some(holder) => match holder.reason.as_deref().filter(|reason| !reason.is_empty()) {
            Some(reason) => format!("Land: {} {reason}", holder.task),
            None => format!(
                "Land: {} for {}",
                holder.task,
                spoken_duration(holder.elapsed_ms(now))
            ),
        },
        None if land.busy => "Land: another phase process".to_owned(),
        None => "Land: nobody yet".to_owned(),
    };
    if !land.waiting.is_empty() {
        let tasks: Vec<&str> = land.waiting.iter().map(|w| w.task.as_str()).collect();
        line.push_str(&format!("; waiting: {}", tasks.join(", ")));
    }
    Some(line)
}

/// The `Checking:` line, only while a shared land check runs or somebody waits
/// for one (DEC-099). Tasks that are part of the running check do not wait.
fn checking_line(line: &LandSnapshot, now: DateTime<Utc>) -> Option<String> {
    if !line.busy && line.waiting.is_empty() {
        return None;
    }
    let mut checked: Vec<&str> = Vec::new();
    let mut text = match &line.holder {
        Some(holder) => {
            checked = checking_tasks(holder.reason.as_deref())
                .unwrap_or_else(|| vec![holder.task.as_str()]);
            let together = if checked.len() > 1 { " together" } else { "" };
            format!(
                "Checking: {}{together} for {}",
                checked.join(", "),
                spoken_duration(holder.elapsed_ms(now))
            )
        }
        None if line.busy => "Checking: another phase process".to_owned(),
        None => "Checking: nobody yet".to_owned(),
    };
    let waiting: Vec<&str> = line
        .waiting
        .iter()
        .map(|waiter| waiter.task.as_str())
        .filter(|task| !checked.contains(task))
        .collect();
    if !waiting.is_empty() {
        text.push_str(&format!("; waiting: {}", waiting.join(", ")));
    }
    Some(text)
}

fn stamp_text(stamp: Option<&StampStatus>) -> String {
    let Some(stamp) = stamp else {
        return "none".to_owned();
    };
    let sha = stamp.sha.get(..8).unwrap_or(&stamp.sha);
    let freshness = if stamp.fresh {
        "fresh".to_owned()
    } else if let Some(error) = &stamp.error {
        format!("stale: {error}")
    } else {
        match stamp.stale_paths.as_slice() {
            [] => "stale".to_owned(),
            [only] => format!("stale: {only}"),
            paths => format!("stale: {} files changed since", paths.len()),
        }
    };
    format!("{} at {sha} ({freshness})", stamp.outcome)
}

/// The `Runs:` block (T-169): the last run of each target that ran, in test,
/// build, live-check order. Empty when no target has run, so the block is left out.
fn run_lines(runs: &RunRecords) -> Vec<String> {
    let recorded: Vec<(&str, &RunRecord, Option<&RetryRecord>)> = [
        ("test", runs.test.as_ref(), runs.test_retry.as_ref()),
        ("build", runs.build.as_ref(), None),
        ("live-check", runs.live_check.as_ref(), None),
    ]
    .into_iter()
    .filter_map(|(label, run, retry)| run.map(|run| (label, run, retry)))
    .collect();
    if recorded.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["Runs:".to_owned()];
    for (label, run, retry) in recorded {
        lines.push(format!("  {label}: {}", run_text(run, retry)));
    }
    lines
}

/// The most failing step names the baseline lines name before `and N more` (T-175).
const BASELINE_STEPS_SHOWN: usize = 10;

/// The baseline lines (T-175): the start commit it was recorded on, whether the
/// owner accepted it, and the failing steps. Empty when no baseline was recorded.
fn baseline_lines(baseline: Option<&Baseline>) -> Vec<String> {
    let Some(baseline) = baseline else {
        return Vec::new();
    };
    let short = baseline.sha.get(..8).unwrap_or(&baseline.sha);
    let verdict = if baseline.accepted_at.is_some() {
        "accepted"
    } else {
        "not accepted (accept it with: phase baseline accept --reason \"<why>\")"
    };
    vec![
        format!("Baseline at {short}: {verdict}"),
        failing_steps_text(&baseline.failed_steps),
    ]
}

/// `N failing steps: a, b, ...`, naming at most [`BASELINE_STEPS_SHOWN`] steps and
/// then `and N more`. Without failures it reads `0 failing steps`.
fn failing_steps_text(steps: &[String]) -> String {
    let count = steps.len();
    if count == 0 {
        return "0 failing steps".to_owned();
    }
    let noun = if count == 1 { "step" } else { "steps" };
    let shown = count.min(BASELINE_STEPS_SHOWN);
    let mut names = steps[..shown].join(", ");
    if count > shown {
        names.push_str(&format!(", and {} more", count - shown));
    }
    format!("{count} failing {noun}: {names}")
}

/// One run: its outcome, duration, short SHA and, when it reported any, its steps.
/// When a test run had steps that passed only when repeated (DEC-101), names how many
/// and how long the second run took.
fn run_text(run: &RunRecord, retry: Option<&RetryRecord>) -> String {
    let outcome = match run.outcome {
        StampOutcome::Pass => "passed",
        StampOutcome::Fail => "failed",
    };
    let sha = run.sha.get(..8).unwrap_or(&run.sha);
    let duration = duration_text(run.duration_ms as f64 / 1000.0);
    let mut text = format!("{outcome} in {duration} at {sha}");
    if !run.steps.is_empty() {
        text.push_str(&format!(" (steps: {})", steps_text(&run.steps)));
    }
    if let Some(retry) = retry
        && !retry.passed_only_alone.is_empty()
    {
        let count = retry.passed_only_alone.len();
        let noun = if count == 1 { "step" } else { "steps" };
        let retry_duration = duration_text(retry.duration_ms as f64 / 1000.0);
        text.push_str(&format!(
            "; {count} {noun} passed only alone (retry alone {retry_duration})"
        ));
    }
    text
}

/// The step summary of a run: the counts of passed, failed and skipped steps,
/// the names of the failed steps and the slowest step.
fn steps_text(steps: &[StepResult]) -> String {
    let mut parts = vec![format!("{} ok", steps.ok_count())];
    if steps.failed_count() > 0 {
        parts.push(format!(
            "{} failed: {}",
            steps.failed_count(),
            steps.failed_names().join(", ")
        ));
    }
    if steps.skipped_count() > 0 {
        parts.push(format!("{} skipped", steps.skipped_count()));
    }
    let mut text = parts.join(", ");
    if let Some(slowest) = slowest_step(steps) {
        text.push_str(&format!(
            "; slowest: {} {}",
            slowest.name,
            duration_text(slowest.seconds)
        ));
    }
    text
}

/// The step that took longest; the first one of equal duration. `None` for no steps.
fn slowest_step(steps: &[StepResult]) -> Option<&StepResult> {
    let mut slowest: Option<&StepResult> = None;
    for step in steps {
        if slowest.is_none_or(|known| step.seconds > known.seconds) {
            slowest = Some(step);
        }
    }
    slowest
}

/// A duration given in seconds: one decimal in seconds under a minute, in
/// minutes after that (`4.1 min`).
fn duration_text(seconds: f64) -> String {
    if seconds < 60.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{:.1} min", seconds / 60.0)
    }
}

fn gate_lines(data: &StatusData) -> Vec<String> {
    let gates = &data.gates;
    let label = match gates.next_phase {
        Some(next) => format!("Gates ({} -> {next})", data.phase),
        None => "Gates".to_owned(),
    };
    if !gates.checked {
        return match &gates.error {
            Some(error) => vec![format!("{label}: not checked: {error}")],
            None if is_active(data.phase) => vec![format!("{label}: not checked")],
            None => Vec::new(),
        };
    }
    let mut lines = if gates.can_advance {
        vec![format!("{label}: ready")]
    } else {
        let mut lines = vec![format!("{label}: {} blocker(s)", gates.blockers.len())];
        for blocker in &gates.blockers {
            lines.push(format!("  - {}", blocker.reason));
            lines.push(format!("    fix: {}", blocker.fix));
        }
        lines
    };
    for note in &gates.notes {
        lines.push(format!("  note: {note}"));
    }
    lines
}

/// True when `record` is unconfirmed and older than [`UNCONFIRMED_RETRY_AFTER`]
/// at `now`.
fn is_stale_unconfirmed(record: &DispatchRecord, now: DateTime<Utc>) -> bool {
    record.unconfirmed
        && parse_rfc3339(&record.at)
            .is_some_and(|at| now.signed_duration_since(at) > UNCONFIRMED_RETRY_AFTER)
}

fn task_lines(data: &StatusData) -> Vec<String> {
    if data.phase == PhaseKind::Off {
        return Vec::new();
    }
    if let Some(error) = &data.tasks_error {
        return vec![format!("Tasks: could not read todo: {error}")];
    }
    if data.tasks.is_empty() {
        return vec!["Tasks in scope: none".to_owned()];
    }
    let now = Utc::now();
    let mut lines = vec![format!("Tasks in scope ({}):", data.tasks.len())];
    for task in &data.tasks {
        let level = task
            .level
            .map_or_else(|| "level ?".to_owned(), |level| format!("level {level}"));
        let assignment = if task.deferred {
            "deferred".to_owned()
        } else {
            match &task.dispatch {
                Some(record) if record.unconfirmed => format!(
                    "start not confirmed: {} {} as {}",
                    record.runner, record.model, record.agent_name
                ),
                Some(record) => {
                    let effort = if record.effort.trim().is_empty() {
                        "default"
                    } else {
                        record.effort.as_str()
                    };
                    format!(
                        "dispatched: {} {} ({effort}) as {}",
                        record.runner, record.model, record.agent_name
                    )
                }
                None if !task.waiting_on.is_empty() => {
                    format!("waiting for {}", task.waiting_on.join(", "))
                }
                None => "not dispatched".to_owned(),
            }
        };
        let mut line = format!(
            "  {} [{}] {level} · {} · {assignment}",
            task.id, task.status, task.title
        );
        if let Some(sha) = &task.landed {
            let short = sha.get(..8).unwrap_or(sha);
            line.push_str(&format!(" · landed {short}"));
        }
        if task.left {
            line.push_str(" · left");
        }
        lines.push(line);
        if !task.deferred
            && task.status.eq_ignore_ascii_case("open")
            && let Some(record) = &task.dispatch
            && is_stale_unconfirmed(record, now)
        {
            lines.push(format!("    fix: phase dispatch {} --again", task.id));
        }
    }
    lines
}

/// Only configuration problems for the short DONE/OFF report, without `Models:`.
fn short_config_lines(config: &ConfigStatus) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    match (config.has_accepted, config.has_working) {
        (false, false) => lines.push("Config: no phase.toml; run `phase init`".to_owned()),
        (true, false) => {
            lines
                .push("Config: phase.toml is missing; the accepted copy stays in force".to_owned());
        }
        (true, true) if !config.changes.is_empty() => {
            let mut head = format!(
                "Config: phase.toml differs from the accepted copy ({} change(s))",
                config.changes.len()
            );
            if config.has_loosening {
                head.push_str(&format!("; loosening changes need `{ACCEPT_COMMAND}`"));
            }
            lines.push(head);
            for change in &config.changes {
                lines.push(format!(
                    "  [{}] {}: {}",
                    change.kind.as_str(),
                    change.key,
                    change.summary
                ));
            }
        }
        _ => {}
    }
    if let Some(error) = &config.error {
        if lines.is_empty() {
            lines.push(format!("Config error: {error}"));
        } else {
            lines.push(format!("  config error: {error}"));
        }
    }
    lines
}

fn config_lines(config: &ConfigStatus) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    match (config.has_accepted, config.has_working) {
        (false, false) => lines.push("Config: no phase.toml; run `phase init`".to_owned()),
        (false, true) => lines
            .push("Config: phase.toml is not accepted yet; `phase start` accepts it".to_owned()),
        (true, false) => {
            lines
                .push("Config: phase.toml is missing; the accepted copy stays in force".to_owned());
        }
        (true, true) if config.changes.is_empty() => {
            lines.push("Config: phase.toml matches the accepted copy".to_owned());
        }
        (true, true) => {
            let mut head = format!(
                "Config: phase.toml differs from the accepted copy ({} change(s))",
                config.changes.len()
            );
            if config.has_loosening {
                head.push_str(&format!("; loosening changes need `{ACCEPT_COMMAND}`"));
            }
            lines.push(head);
            for change in &config.changes {
                lines.push(format!(
                    "  [{}] {}: {}",
                    change.kind.as_str(),
                    change.key,
                    change.summary
                ));
            }
        }
    }
    if let Some(error) = &config.error {
        lines.push(format!("  config error: {error}"));
    }
    lines.extend(model_lines(config));
    lines
}

/// The worker models in force, one line per level (DEC-067).
fn model_lines(config: &ConfigStatus) -> Vec<String> {
    if config.agent_levels.is_empty() {
        return Vec::new();
    }
    let mut lines = vec!["Models:".to_owned()];
    for (level, specs) in &config.agent_levels {
        let workers = if specs.is_empty() {
            "no worker allowed".to_owned()
        } else {
            specs
                .iter()
                .map(|spec| {
                    let effort = spec
                        .effort
                        .map(|effort| format!(" ({})", effort.as_str()))
                        .unwrap_or_default();
                    format!("{} {}{effort}", spec.runner, spec.model)
                })
                .collect::<Vec<_>>()
                .join(" or ")
        };
        let origin = if config.overridden_levels.contains(level) {
            " [set in phase.toml]"
        } else {
            ""
        };
        lines.push(format!("  level {level}: {workers}{origin}"));
    }
    if !config.ignored_levels.is_empty() {
        let levels = config
            .ignored_levels
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!(
            "  phase.toml still lists the old default models of level {levels}; they are ignored and can be deleted"
        ));
    }
    lines
}

/// Environment variable that forces `phase status` to walk the build-cache
/// folders again instead of reusing a recent measurement.
pub const REFRESH_CACHE_ENV: &str = "PHASE_REFRESH_CACHE";

fn build_cache_lines(cache: &BuildCacheStatus) -> Vec<String> {
    let size = format_bytes(cache.bytes);
    let mut lines = if cache.limit_gb <= 0.0 {
        vec![format!("Build cache: {size} (check off)")]
    } else {
        vec![format!(
            "Build cache: {size} (limit {} GB)",
            format_gb(cache.limit_gb)
        )]
    };
    if cache.over {
        lines.push(format!(
            "Warning: build cache ({size}) exceeds max_build_cache_gb ({} GB); run `phase finish` in DONE or `phase run clean` in OFF",
            format_gb(cache.limit_gb)
        ));
    }
    lines
}

/// The lane a repository needs in `phase`, if any (DEC-074).
fn needed_lane(phase: PhaseKind) -> Option<Lane> {
    match phase {
        PhaseKind::Test | PhaseKind::Build => Some(Lane::Compute),
        PhaseKind::LiveTest => Some(Lane::Live),
        PhaseKind::Code | PhaseKind::Done | PhaseKind::Off => None,
    }
}

/// False when no queue folder is configured, or a file is in its way. A folder
/// that does not exist yet can be used. It creates nothing.
fn queue_folder_usable() -> bool {
    let non_empty = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let dir = non_empty(queue::QUEUE_DIR_ENV)
        .map(PathBuf::from)
        .or_else(|| {
            non_empty("LOCALAPPDATA").map(|base| PathBuf::from(base).join("phase").join("queue"))
        });
    dir.is_some_and(|dir| {
        dir.ancestors()
            .find_map(|path| fs::metadata(path).ok())
            .is_none_or(|meta| meta.is_dir())
    })
}

/// Builds [`StatusQueueData`] for `repo_root` in `phase` from `snapshot` at `now`.
/// `build_passed` says whether the build stamp is fresh and passing. The queue
/// folder counts as usable.
pub fn queue_status_from_snapshot(
    snapshot: &Snapshot,
    repo_root: &Path,
    phase: PhaseKind,
    build_passed: bool,
    now: DateTime<Utc>,
) -> StatusQueueData {
    queue_status(snapshot, repo_root, phase, build_passed, now, true)
}

fn queue_status(
    snapshot: &Snapshot,
    repo_root: &Path,
    phase: PhaseKind,
    build_passed: bool,
    now: DateTime<Utc>,
    usable: bool,
) -> StatusQueueData {
    let lanes = QueueData::from_snapshot(snapshot, now);
    let needed = needed_lane(phase);
    let has_screen = lanes
        .live
        .claim
        .as_ref()
        .is_some_and(|claim| same_project(&claim.entry.repo_root, repo_root));
    // A run or a wait of this repository on the Live lane has its own text.
    let in_live_lane = lanes
        .live
        .holder
        .iter()
        .map(|entry| entry.entry.repo_root.as_path())
        .chain(
            lanes
                .live
                .waiting
                .iter()
                .map(|entry| entry.entry.repo_root.as_path()),
        )
        .any(|root| same_repo(root, repo_root));
    let lacks_screen = usable && phase == PhaseKind::LiveTest && !has_screen && !in_live_lane;
    let mut parts = Vec::new();
    for (lane, view) in [(Lane::Compute, &lanes.compute), (Lane::Live, &lanes.live)] {
        // The next `phase advance` of a built repository takes the screen.
        let wants_screen = lane == Lane::Live && phase == PhaseKind::Build && build_passed;
        let part = if lane == Lane::Live && lacks_screen {
            Some(no_screen_summary(view))
        } else {
            lane_summary_for_repo(lane, view, repo_root, needed, wants_screen)
        };
        if let Some(part) = part {
            parts.push(part);
        }
    }
    let relevant = !parts.is_empty();
    let summary = relevant.then(|| parts.join("; "));
    StatusQueueData {
        needed_lane: needed,
        relevant,
        has_screen,
        summary,
        lanes,
    }
}

/// What LIVE_TEST says without the screen. The project that has it is the one
/// with the claim, else the one whose run holds the Live lane.
fn no_screen_summary(view: &LaneView) -> String {
    let owner = view
        .claim
        .as_ref()
        .map(|claim| {
            format!(
                "{} (for {})",
                claim.entry.project,
                spoken_duration(claim.elapsed_ms)
            )
        })
        .or_else(|| view.holder.as_ref().map(queue_cmd::format_holder));
    let owner = owner.map_or_else(String::new, |owner| format!(", {owner} has it"));
    format!(
        "this repository does not have the screen{owner}; do not test by hand; phase run live-check takes the screen when it is free"
    )
}

fn lane_summary_for_repo(
    lane: Lane,
    view: &LaneView,
    repo_root: &Path,
    needed: Option<Lane>,
    wants_screen: bool,
) -> Option<String> {
    let own_claim = view
        .claim
        .as_ref()
        .filter(|claim| same_project(&claim.entry.repo_root, repo_root));
    if let Some(claim) = own_claim {
        let check = view
            .holder
            .as_ref()
            .filter(|holder| holder.entry.target == Target::LiveCheck)
            .map_or_else(String::new, |holder| {
                format!(
                    ", running live-check ({})",
                    queue_cmd::format_running_time(holder)
                )
            });
        return Some(format!(
            "this repository has the screen for {}{check}",
            spoken_duration(claim.elapsed_ms)
        ));
    }
    let claimed_by = view.claim.as_ref().map(|claim| {
        format!(
            "{} (for {})",
            claim.entry.project,
            spoken_duration(claim.elapsed_ms)
        )
    });

    if let Some((seat, holder)) = view
        .holders
        .iter()
        .enumerate()
        .find(|(_, entry)| same_repo(&entry.entry.repo_root, repo_root))
    {
        let running = queue_cmd::format_running_time(holder);
        let neighbours: Vec<String> = view
            .holders
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != seat)
            .map(|(_, other)| queue_cmd::format_holder(other))
            .collect();
        let beside = if neighbours.is_empty() {
            String::new()
        } else {
            format!(", beside {}", neighbours.join(", "))
        };
        return Some(format!(
            "running {} on {} lane ({running}){beside}",
            holder.entry.target.as_str(),
            lane.as_str()
        ));
    }

    if let Some((index, waiter)) = view
        .waiting
        .iter()
        .enumerate()
        .find(|(_, entry)| same_repo(&entry.entry.repo_root, repo_root))
    {
        let waited = spoken_duration(waiter.elapsed_ms);
        let extras = queue_cmd::format_waiter_extras(waiter);
        let ahead = index + view.holders.len().max(usize::from(view.busy));
        let position = if ahead == 0 {
            "next in line".to_owned()
        } else {
            format!("{ahead} ahead")
        };
        let held_by = match (&claimed_by, holder_names(view)) {
            (Some(owner), _) => format!(", screen held by {owner}"),
            (None, Some(holders)) => format!(", held by {holders}"),
            (None, None) if view.busy => ", held by another phase run".to_owned(),
            (None, None) => String::new(),
        };
        return Some(format!(
            "waiting for {} on {} lane ({waited}{extras}; {position}{held_by})",
            waiter.entry.target.as_str(),
            lane.as_str()
        ));
    }

    if wants_screen && let Some(owner) = &claimed_by {
        return Some(format!(
            "screen held by {owner}; the next phase advance would wait"
        ));
    }

    if needed == Some(lane)
        && let Some(owner) = &claimed_by
    {
        return Some(format!("screen held by {owner}"));
    }

    if needed == Some(lane) && view.busy {
        let holder_text = holder_names(view).unwrap_or_else(|| "another phase run".to_owned());
        let waiters = if view.waiting.is_empty() {
            String::new()
        } else {
            format!(" ({} waiting)", view.waiting.len())
        };
        return Some(format!(
            "{} lane held by {holder_text}{waiters}",
            lane.as_str()
        ));
    }

    None
}

/// All known running commands of a lane, joined with `and`.
fn holder_names(view: &LaneView) -> Option<String> {
    let names: Vec<String> = view.holders.iter().map(queue_cmd::format_holder).collect();
    (!names.is_empty()).then(|| names.join(" and "))
}

/// [`same_repo`], or two worktrees of one repository, which share the phase
/// state and so the screen claim.
fn same_project(a: &Path, b: &Path) -> bool {
    let common_dir = |root: &Path| {
        Repo::discover(root)
            .ok()
            .map(|repo| repo.common_dir().to_path_buf())
    };
    same_repo(a, b) || common_dir(a).is_some_and(|dir| common_dir(b) == Some(dir))
}

fn same_repo(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(windows)]
    {
        normalize_windows_path(a) == normalize_windows_path(b)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn normalize_windows_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let stripped = text
        .strip_prefix(r"\\?\")
        .or_else(|| text.strip_prefix("//?/"))
        .unwrap_or(&text);
    stripped
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}
